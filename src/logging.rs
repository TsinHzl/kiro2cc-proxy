// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 全局日志过滤器 — 支持运行时热切换 DEBUG 级别

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::reload;

type FilterHandle = reload::Handle<EnvFilter, tracing_subscriber::Registry>;

/// 可重载过滤器句柄（install 后可用）
static HANDLE: OnceLock<FilterHandle> = OnceLock::new();
/// 当前 DEBUG 开关状态（GET 接口与状态查询用，避免从过滤器反解）
static DEBUG_ENABLED: AtomicBool = AtomicBool::new(false);

/// 本项目自身的 tracing target 前缀（Cargo crate 名，编译期确定为 `kiro2cc_proxy`）
const APP_TARGET: &str = env!("CARGO_CRATE_NAME");

/// 构建过滤器：优先 RUST_LOG，缺省 info；debug=true 时仅为本 crate 追加 `kiro2cc_proxy=debug`
///
/// 将开关作用域限定在 `kiro2cc_proxy` 而非全局裸 `debug`，避免开启 `debugLogs` 时
/// `h2` / `hyper_util` / `reqwest` / `rustls` 等第三方底层传输库输出大量帧级 DEBUG 日志
/// （包括连接关闭时的 `h2::proto::connection: Connection::poll; connection error error=GoAway(..., NO_ERROR)`）
/// 刷屏控制台、日志文件与 Admin 日志页。若确实需要排查第三方库，仍可通过 `RUST_LOG=h2=debug` 显式开启。
///
/// 同 target 指令是替换语义，故当 `RUST_LOG` 对本 crate 的有效级别已是 `trace`
///（显式 `kiro2cc_proxy=trace` 或无本 crate 覆盖时的裸 `trace`）时跳过追加，保证开关只升不降。
pub fn build_filter(debug: bool) -> EnvFilter {
    let rust_log = std::env::var("RUST_LOG").ok();
    build_filter_from(rust_log.as_deref(), debug)
}

/// `build_filter` 的纯函数核心（rust_log 为 RUST_LOG 原始值，None/空串等价于未设置）
fn build_filter_from(rust_log: Option<&str>, debug: bool) -> EnvFilter {
    // "" 与未设置在 parse_lossy 语义下等价：均回退 default directive（info）
    let mut filter = EnvFilter::builder()
        .with_default_directive(tracing_subscriber::filter::LevelFilter::INFO.into())
        .parse_lossy(rust_log.unwrap_or(""));
    if debug
        && !app_target_is_trace(rust_log)
        && let Ok(directive) = format!("{APP_TARGET}=debug").parse()
    {
        filter = filter.add_directive(directive);
    }
    filter
}

/// 判断 `RUST_LOG` 对本 crate（`APP_TARGET`）的有效级别是否已是 `trace`
///
/// 规则对齐 `EnvFilter` 优先级：
/// 1. 若存在精确匹配 `APP_TARGET=<level>` 的指令，取最后一条判定（target 指令优先于裸全局指令）；
/// 2. 否则回退看有效裸全局指令是否为 `trace`。
fn app_target_is_trace(rust_log: Option<&str>) -> bool {
    const LEVELS: [&str; 6] = ["trace", "debug", "info", "warn", "error", "off"];
    if let Some(level) = rust_log.and_then(|v| {
        v.split(',').map(str::trim).rfind(|part| {
            part.split_once('=').is_some_and(|(target, lvl)| {
                target.trim() == APP_TARGET
                    && LEVELS.iter().any(|l| lvl.trim().eq_ignore_ascii_case(l))
            })
        })
    }) {
        return level
            .split_once('=')
            .is_some_and(|(_, lvl)| lvl.trim().eq_ignore_ascii_case("trace"));
    }
    has_bare_trace_directive(rust_log)
}

/// RUST_LOG 的有效全局档是否已是 trace（无 target 的裸级别指令里，最后一条生效）
///
/// 同 target 的后一条指令替换前一条，所以 `trace,info` 的有效档是 info，
/// 不能因为字符串里出现过 trace 就跳过追加 debug。
fn has_bare_trace_directive(rust_log: Option<&str>) -> bool {
    const LEVELS: [&str; 6] = ["trace", "debug", "info", "warn", "error", "off"];
    rust_log
        .and_then(|v| {
            v.split(',')
                .map(str::trim)
                .rfind(|part| LEVELS.iter().any(|l| part.eq_ignore_ascii_case(l)))
        })
        .is_some_and(|part| part.eq_ignore_ascii_case("trace"))
}

/// 创建可重载过滤器并返回句柄（由 main 装配到 registry）
pub fn new_reload_layer(
    debug: bool,
) -> (
    reload::Layer<EnvFilter, tracing_subscriber::Registry>,
    FilterHandle,
) {
    DEBUG_ENABLED.store(debug, Ordering::Relaxed);
    reload::Layer::new(build_filter(debug))
}

/// 保存句柄（供运行时热切换）
pub fn install(handle: FilterHandle) {
    if HANDLE.set(handle).is_err() {
        tracing::warn!("全局日志过滤器句柄已安装，忽略重复安装");
    }
}

/// 热切换 DEBUG 级别；句柄未安装时返回错误（不得静默失败）
pub fn set_debug_enabled(enabled: bool) -> Result<(), String> {
    let Some(handle) = HANDLE.get() else {
        return Err("日志过滤器句柄尚未安装，无法热切换 DEBUG 级别".to_string());
    };
    let filter = build_filter(enabled);
    handle
        .modify(|current| *current = filter)
        .map_err(|e| format!("热切换日志级别失败: {}", e))?;
    DEBUG_ENABLED.store(enabled, Ordering::Relaxed);
    Ok(())
}

/// 当前 DEBUG 开关状态
pub fn debug_logs_enabled() -> bool {
    DEBUG_ENABLED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_filter_default_info_without_debug() {
        let filter = build_filter_from(None, false);
        let text = filter.to_string();
        assert!(text.contains("info"), "filter = {}", text);
    }

    #[test]
    fn test_build_filter_appends_crate_scoped_debug() {
        let filter = build_filter_from(None, true);
        let text = filter.to_string();
        assert!(
            text.contains(&format!("{APP_TARGET}=debug")),
            "filter = {}",
            text
        );
        // 全局默认档保持 info，避免 h2 / hyper_util / reqwest 底层帧级 DEBUG 刷屏
        assert!(
            text.split(',').any(|p| p.trim() == "info"),
            "filter = {}",
            text
        );
        assert!(
            !text.split(',').any(|p| p.trim() == "debug"),
            "filter = {}",
            text
        );
    }

    #[test]
    fn test_build_filter_keeps_bare_trace_when_debug() {
        // RUST_LOG=trace 时开启开关不得把本 crate 从 trace 降为 debug
        let text = build_filter_from(Some("trace"), true).to_string();
        assert!(text.contains("trace"), "filter = {}", text);
        assert!(!text.contains("debug"), "filter = {}", text);
    }

    #[test]
    fn test_build_filter_keeps_app_target_trace_when_debug() {
        // RUST_LOG=kiro2cc_proxy=trace 时开启开关不得降为 debug
        let text = build_filter_from(Some(&format!("{APP_TARGET}=trace")), true).to_string();
        assert!(
            text.contains(&format!("{APP_TARGET}=trace")),
            "filter = {}",
            text
        );
        assert!(
            !text.contains(&format!("{APP_TARGET}=debug")),
            "filter = {}",
            text
        );
    }

    #[test]
    fn test_build_filter_upgrades_app_target_when_trace_overridden_to_info() {
        // 显式 kiro2cc_proxy=trace,kiro2cc_proxy=info 有效级别是 info，开启开关应升级为 debug
        let rust_log = format!("{APP_TARGET}=trace,{APP_TARGET}=info");
        let text = build_filter_from(Some(&rust_log), true).to_string();
        assert!(
            text.contains(&format!("{APP_TARGET}=debug")),
            "filter = {}",
            text
        );
    }

    #[test]
    fn test_build_filter_appends_debug_with_target_directives() {
        // 子模块 target 定向指令与追加的 crate 级 debug 共存，互不替换
        let text = build_filter_from(Some("kiro2cc_proxy::kiro=trace"), true).to_string();
        assert!(
            text.contains(&format!("{APP_TARGET}=debug"))
                && text.contains("kiro2cc_proxy::kiro=trace"),
            "filter = {}",
            text
        );
    }

    #[test]
    fn test_build_filter_preserves_explicit_third_party_debug() {
        // 用户通过 RUST_LOG 显式指定的第三方 crate 指令仍保留
        let text = build_filter_from(Some("h2=debug"), true).to_string();
        assert!(
            text.contains("h2=debug") && text.contains(&format!("{APP_TARGET}=debug")),
            "filter = {}",
            text
        );
    }

    #[test]
    fn test_has_bare_trace_directive() {
        // 混合指令 / 大小写 / 首尾空白 → 命中；target 指令 / 前缀反例 / 空值 → 不命中
        assert!(has_bare_trace_directive(Some("trace,kiro=info")));
        assert!(has_bare_trace_directive(Some("TRACE")));
        assert!(has_bare_trace_directive(Some(" trace ")));
        assert!(!has_bare_trace_directive(Some("kiro=trace")));
        assert!(!has_bare_trace_directive(Some("trace_utils=info")));
        assert!(!has_bare_trace_directive(Some("")));
        assert!(!has_bare_trace_directive(None));
        // 同 target 后者覆盖前者：有效全局档以最后一条裸级别指令为准
        assert!(!has_bare_trace_directive(Some("trace,info")));
        assert!(!has_bare_trace_directive(Some("trace,off")));
        assert!(has_bare_trace_directive(Some("info,trace")));
        assert!(has_bare_trace_directive(Some("info,trace,kiro=debug")));
    }

    #[test]
    fn test_build_filter_appends_debug_when_trace_is_overridden() {
        // RUST_LOG=trace,info 的有效档是 info，开关开启后必须能输出 DEBUG
        let text = build_filter_from(Some("trace,info"), true).to_string();
        assert!(text.contains("debug"), "filter = {}", text);
    }

    #[test]
    fn test_set_debug_enabled_handle_lifecycle() {
        // 单测试内先验「句柄未安装报错」再 install 验成功路径：
        // cargo test 默认并行共享进程级 HANDLE（OnceLock），拆成两函数时
        // 成功路径先 install 会让错误路径的 is_none() 守卫恒 false 而空转
        if HANDLE.get().is_none() {
            assert!(set_debug_enabled(true).is_err());
        }
        let (_layer, handle) = new_reload_layer(false);
        install(handle);
        assert!(set_debug_enabled(true).is_ok());
        assert!(debug_logs_enabled());
        assert!(set_debug_enabled(false).is_ok());
        assert!(!debug_logs_enabled());
    }
}
