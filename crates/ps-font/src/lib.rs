//! `ps-font`：`.gfont` 字库与字形轮廓。
//!
//! `.gfont` 为 zip 容器，条目名是字形码位，内容是字形数据。
//! 具体字节布局见 `gfont` 模块；本文件仅给出对外模型。
#![forbid(unsafe_code)]

pub mod gfont;
pub mod metrics;

pub use gfont::{FontLibrary, Gfont, Glyph, GlyphSetKind};
