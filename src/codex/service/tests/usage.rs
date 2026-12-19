use super::*;
use crate::anthropic::middleware::AppState;
use crate::codex::handlers::{Caller, responses};
use crate::model::usage::UsageTracker;

#[tokio::test]
async fn codex_usage_keeps_final_account_after_failover_and_reload() {
    for stream in [false, true] {
        let hits = Arc::new(AtomicUsize::new(0));
        let svc = service(fake_upstream(hits.clone()).await, &["bad", "good"]);
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("api_key_usage.json");
        let tracker = Arc::new(UsageTracker::load(&path).unwrap());
        let caller = Caller {
            state: AppState::new().with_usage_tracker(tracker.clone()),
            svc: svc.clone(),
            api_key_id: 7,
            bound_codex_ids: vec![],
            client_ip: None,
            user_agent: None,
        };
        let body = json!({"model":"gpt-6.3-astra","input":"test","stream":stream});
        let response = responses(caller, &HeaderMap::new(), body.to_string().as_bytes()).await;
        assert_eq!(response.status(), StatusCode::OK);
        axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(svc.store.remove(2));
        tracker.flush().await.unwrap();
        drop(tracker);
        let tracker = UsageTracker::load(&path).unwrap();
        let labels = HashMap::from([(2, "Kiro #2".to_string())]);
        let date = &tracker.get_daily_summaries()[0].date;
        let key = tracker.get_records_paged(7, 1, 10, &labels);
        let range = tracker.get_records_paged_by_date_range(date, date, 1, 10, &labels);
        for page in [key, range] {
            assert_eq!(page.total, 1);
            assert_eq!(page.records[0].credential_id, None);
            assert_eq!(
                page.records[0].credential_label.as_deref(),
                Some("Codex #2 · 1@x.com")
            );
        }
        assert_eq!(tracker.get_summary_for_credential(2).total_requests, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
