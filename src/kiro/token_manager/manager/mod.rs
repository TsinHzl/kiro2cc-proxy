//! MultiTokenManager 子模块组织：core（核心）、model_support（按模型路由）、admin_ops（管理操作）、reports（状态上报）、reserve（保留额度保护）、stats（统计持久化）。
mod admin_ops;
mod core;
mod keep_alive;
mod model_support;
mod reports;
mod reserve;
mod stats;

pub use keep_alive::{keep_alive_hours, set_keep_alive_hours};
#[cfg(test)]
pub(crate) use reserve::{effective_reserve_floor, test_hooks as reserve_test_hooks};
