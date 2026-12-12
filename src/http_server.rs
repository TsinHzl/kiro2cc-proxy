// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! HTTP 连接和请求的生命周期。最终快照之前必须释放所有请求及其响应流。

use std::{future::Future, net::SocketAddr, time::Duration};

use axum::{Router, extract::ConnectInfo, serve::Listener};
use hyper::{rt::Executor, service::service_fn};
use hyper_util::{rt::TokioIo, server::conn::auto::Builder};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    sync::watch,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tower_service::Service;

#[derive(Clone, Default)]
struct Connections {
    tasks: TaskTracker,
    cancel: CancellationToken,
}

// Hyper independently spawns HTTP/2 streams. Give them the same lifetime as HTTP/1
// connections so their handlers and bodies are dropped before the shutdown snapshot.
impl<F> Executor<F> for Connections
where
    F: Future<Output = ()> + Send + 'static,
{
    fn execute(&self, future: F) {
        let cancel = self.cancel.clone();
        self.tasks.spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {}
                _ = future => {}
            }
        });
    }
}

impl Connections {
    fn accept(
        &self,
        io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        peer: SocketAddr,
        app: Router,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let builder = Builder::new(self.clone());
        self.execute(async move {
            let service = service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
                request.extensions_mut().insert(ConnectInfo(peer));
                app.clone().call(request)
            });
            let conn = builder.serve_connection_with_upgrades(TokioIo::new(io), service);
            tokio::pin!(conn);
            let result = tokio::select! {
                result = &mut conn => result,
                _ = shutdown.changed() => {
                    conn.as_mut().graceful_shutdown();
                    conn.await
                }
            };
            if let Err(error) = result {
                tracing::trace!(%peer, %error, "HTTP 连接已关闭");
            }
        });
    }

    async fn drain(&self, timeout: Duration) {
        self.tasks.close();
        if tokio::time::timeout(timeout, self.tasks.wait())
            .await
            .is_err()
        {
            tracing::warn!(remaining = self.tasks.len(), "HTTP 排空超时，取消剩余请求");
            self.cancel.cancel();
            self.tasks.wait().await;
        }
    }
}

pub(crate) async fn serve(
    mut listener: TcpListener,
    app: Router,
    shutdown: watch::Sender<bool>,
    signal: impl Future<Output = ()>,
) {
    let connections = Connections::default();
    let app = app.with_state(());
    tokio::pin!(signal);
    loop {
        tokio::select! {
            biased;
            _ = &mut signal => break,
            (io, peer) = Listener::accept(&mut listener) => {
                connections.accept(io, peer, app.clone(), shutdown.subscribe());
            }
        }
    }
    shutdown.send_replace(true);
    drop(listener);
    connections.drain(Duration::from_secs(15)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use std::sync::Arc;
    use tokio::{io::AsyncWriteExt, sync::Notify};

    fn pending_request() -> (Router, Arc<Notify>, CancellationToken) {
        let entered = Arc::new(Notify::new());
        let released = CancellationToken::new();
        let app = Router::new().route(
            "/",
            get({
                let entered = entered.clone();
                let released = released.clone();
                move |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                    assert_eq!(peer.port(), 4321);
                    let _guard = released.drop_guard();
                    entered.notify_one();
                    std::future::pending::<()>().await;
                }
            }),
        );
        (app, entered, released)
    }

    #[tokio::test]
    async fn drain_timeout_drops_pending_request_before_returning() {
        let (app, entered, released) = pending_request();
        let (mut client, io) = tokio::io::duplex(2048);
        let (stop, rx) = watch::channel(false);
        let connections = Connections::default();
        connections.accept(io, "127.0.0.1:4321".parse().unwrap(), app, rx);
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: test\r\n\r\n")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        stop.send_replace(true);
        connections.drain(Duration::ZERO).await;
        assert!(released.is_cancelled());
    }

    #[tokio::test]
    async fn drain_timeout_drops_pending_http2_stream_before_returning() {
        use hyper::client::conn::http2;
        use hyper_util::rt::TokioExecutor;

        let (app, entered, released) = pending_request();
        let (client, io) = tokio::io::duplex(4096);
        let (stop, rx) = watch::channel(false);
        let connections = Connections::default();
        connections.accept(io, "127.0.0.1:4321".parse().unwrap(), app, rx);

        let (mut sender, driver) = http2::handshake(TokioExecutor::new(), TokioIo::new(client))
            .await
            .unwrap();
        let driver = tokio::spawn(driver);
        let request = hyper::Request::get("http://test/")
            .body(axum::body::Body::empty())
            .unwrap();
        // Keep the client stream alive until drain returns: only server cancellation
        // should release the guard held by the pending HTTP/2 stream handler.
        let response = sender.send_request(request);
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        assert!(!released.is_cancelled());
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(2), connections.drain(Duration::ZERO))
            .await
            .unwrap();
        assert!(released.is_cancelled());
        drop(response);
        drop(sender);
        driver.abort();
        let _ = driver.await;
    }
}
