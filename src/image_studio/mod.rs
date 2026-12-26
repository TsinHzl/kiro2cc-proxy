// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 管理端「生图」工作台：参数与上游请求构造、模板/历史存储、异步任务编排与管理端接口。

pub(crate) mod handler;
pub(crate) mod model;
pub(crate) mod service;
mod store;

pub(crate) use service::ImageStudioService;
