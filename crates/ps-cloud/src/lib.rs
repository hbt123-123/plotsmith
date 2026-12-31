//! `ps-cloud`：可选云端能力占位（云端字体、对象存储凭证），feature = `cloud`，默认关闭。
//!
//! 默认不启用，不持久化明文凭证；实现前需完成合规评估（见架构文档）。
#![forbid(unsafe_code)]

/// 云端客户端（feature = `cloud` 时实现）。
#[derive(Debug, Clone, Default)]
pub struct CloudClient {
    /// 服务地址，如 `https://kvenjoy.com`。
    pub host: Option<String>,
}
