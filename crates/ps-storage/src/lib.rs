//! `ps-storage`：配置与持久化。
//!
//! - `defaults`：内置默认值 + 读取 `default.properties`。
//! - `store`：用户目录下的 JSON 文件存取（原子写入）。
#![forbid(unsafe_code)]

pub mod defaults;
pub mod store;

pub use defaults::Defaults;
pub use store::JsonStore;
