//! `ps-core`：全工作区共享的领域模型、设置类型、处理参数与错误定义。
//!
//! 本 crate 不依赖任何内部 crate；只被依赖，不被反向引用。
#![forbid(unsafe_code)]

pub mod artwork;
pub mod config;
pub mod error;
pub mod process;

pub use artwork::{Artwork, Page, Point, Polyline, Size, Stroke};
pub use config::{
    Align, AppSettings, CoordTransform, DrawQuality, Firmware, MachineLimits, MachineProfile,
    Origin, PenMode,
};
pub use error::{Error, Result};
pub use process::{
    EdgeParams, GridParams, ImageMode, ImageParams, LayoutEngine, LayoutParams, LinesParams,
    PageTemplate, ProcessContext, ScanMode, SourceInput, SquiggleParams, TableParams, TextParams,
    ThinningParams, VectorParams,
};

/// 产品名。
pub const APP_NAME: &str = "PlotSmith";

/// 当前版本：优先取构建时注入的 `PLOTSMITH_BUILD_VERSION`，否则用 Cargo 版本。
///
/// 自动构建会注入基于提交序号的三段式版本号（如 `0.1.42`），
/// 这样每次发布都能和更新清单（`update.json`）中的版本一一对应。
pub fn version() -> &'static str {
    option_env!("PLOTSMITH_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}
