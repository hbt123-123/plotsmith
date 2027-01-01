//! `ps-layout`：排版引擎。
//!
//! - [`text`]：文字/字库流式排版：折行、对齐、缩进、自动分页。
//! - [`grid`]：格子排版（每格一字 + 标点定位 + 行尾悬挂）。
//! - [`table`]：表格排版（DOCX/XLSX/TSV → 单元格文字 + 表格线）。
//! - [`template`]：誊写模板（多文本框 + 缩进 + 背景透明度，JSON 存取）。
//! - 图像（[`ps_raster`]）与矢量（[`ps_vector`]）经 [`LayoutService`] 统一分派。
#![forbid(unsafe_code)]

pub mod grid;
pub mod table;
pub mod template;
pub mod text;

use std::sync::Arc;

use ps_core::{
    Artwork, Error, LayoutEngine, LayoutParams, ProcessContext, Result, SourceInput, TextParams,
};
use ps_font::{FontLibrary, Gfont};

pub use grid::{layout_grid, layout_grid_artwork, layout_grid_with, GridLine};
pub use table::{layout_table, layout_table_with, looks_like_markdown_table, TableData};
pub use template::{
    layout_template, layout_template_with, CopyTemplate, Indent, IndentKind, TextItem,
};
pub use text::{
    is_fullwidth_punctuation, layout_text, layout_text_with, layout_text_with_policy, min_safe_gap,
    rows_for_page, FallbackPolicy, AUTO_GLYPH_GAP_RATIO, TAIL_FORBIDDEN,
};

/// 排版调度器：按 [`LayoutParams`] 变体选择对应引擎。
///
/// 字库以 `Arc` 共享：排版只读字库，避免每次排版深拷贝整份字库（可达数十 MB）。
#[derive(Debug, Default)]
pub struct LayoutService {
    pub fonts: Arc<FontLibrary>,
    /// 可选：指定优先使用的字库名（`title`/文件名/`name`）。
    pub font_name: Option<String>,
    /// 字库回退开关：开启后任意缺字按字库顺序回退；关闭时仅全角标点允许同码位回退。
    pub fallback: bool,
}

impl LayoutService {
    pub fn new(fonts: FontLibrary) -> Self {
        Self::from_arc(Arc::new(fonts))
    }

    /// 以共享字库构造（零拷贝）。
    pub fn from_arc(fonts: Arc<FontLibrary>) -> Self {
        Self {
            fonts,
            font_name: None,
            fallback: false,
        }
    }

    pub fn with_font_name(mut self, name: impl Into<String>) -> Self {
        self.font_name = Some(name.into());
        self
    }

    pub fn with_fallback(mut self, fallback: bool) -> Self {
        self.fallback = fallback;
        self
    }

    fn find_font_by_key(&self, key: &str) -> Option<&Gfont> {
        let fonts = &self.fonts.fonts;
        fonts
            .iter()
            .find(|f| f.title == key)
            .or_else(|| {
                fonts.iter().find(|f| {
                    f.path
                        .as_ref()
                        .and_then(|p| p.file_stem())
                        .and_then(|s| s.to_str())
                        .is_some_and(|stem| stem == key)
                })
            })
            .or_else(|| fonts.iter().find(|f| f.name == key))
            .or_else(|| {
                fonts.iter().find(|f| {
                    f.path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .is_some_and(|name| name == key || name == format!("{key}.gfont"))
                })
            })
    }

    /// 指定字库优先；未指定时按输入文本覆盖字数挑选最合适的可用字库（避免默认落到只有 4 字的小字库）。
    fn pick_font_for_text(&self, text: &str) -> Option<&Gfont> {
        if let Some(key) = self.font_name.as_deref() {
            if let Some(f) = self.find_font_by_key(key) {
                return Some(f);
            }
        }
        let chars: Vec<char> = {
            let mut v: Vec<char> = Vec::new();
            for c in text.chars() {
                if !c.is_whitespace() && !v.contains(&c) {
                    v.push(c);
                }
            }
            v
        };
        let mut best: Option<(&Gfont, usize)> = None;
        for font in &self.fonts.fonts {
            if font.font_size <= 0 {
                continue;
            }
            let score = chars
                .iter()
                .filter(|&&c| font.glyph_index(c).is_some())
                .count();
            if score > 0 && best.is_none_or(|(_, b)| score > b) {
                best = Some((font, score));
            }
        }
        best.map(|(f, _)| f)
            .or_else(|| {
                self.fonts
                    .fonts
                    .iter()
                    .find(|f| f.font_size > 0 && f.glyph_count() > 0)
            })
            .or_else(|| self.fonts.fonts.first())
    }

    /// 主字库在前、其余可用字库在后的回退候选列表。
    fn refs_with_primary<'a>(&'a self, primary: &'a Gfont) -> Vec<&'a Gfont> {
        let mut refs: Vec<&Gfont> = vec![primary];
        for f in &self.fonts.fonts {
            if !std::ptr::eq(f, primary) && f.font_size > 0 {
                refs.push(f);
            }
        }
        refs
    }

    fn policy(&self) -> FallbackPolicy {
        if self.fallback {
            FallbackPolicy::All
        } else {
            FallbackPolicy::PunctuationOnly
        }
    }

    fn layout_font_text(&self, text: &str, params: &TextParams) -> Result<Artwork> {
        if self.fonts.fonts.is_empty() {
            return Err(Error::InvalidData("未加载任何字库".into()));
        }
        // 先按指定字库（未指定则按覆盖率挑选）确定主字库，再按字库顺序回退
        let primary = self
            .pick_font_for_text(text)
            .ok_or_else(|| Error::InvalidData("未加载任何字库".into()))?;
        let refs = self.refs_with_primary(primary);
        layout_text_with_policy(text, params, &refs, FallbackPolicy::All)
    }

    fn text_of(input: &SourceInput) -> Result<String> {
        match input {
            SourceInput::Text(text) => Ok(text.clone()),
            SourceInput::File(path) => {
                let bytes = std::fs::read(path)?;
                String::from_utf8(bytes).map_err(|_| {
                    Error::InvalidData(format!("文件不是 UTF-8 文本: {}", path.display()))
                })
            }
            SourceInput::Bytes { data, .. } => Ok(String::from_utf8_lossy(data).into_owned()),
        }
    }

    /// 读取输入字节与文件名（用于图像/矢量/文档分派）。
    fn bytes_of(input: &SourceInput) -> Result<(Option<String>, Vec<u8>)> {
        match input {
            SourceInput::Text(text) => Ok((None, text.as_bytes().to_vec())),
            SourceInput::File(path) => {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                Ok((name, std::fs::read(path)?))
            }
            SourceInput::Bytes { name, data } => Ok((name.clone(), data.clone())),
        }
    }

    fn layout_table_input(
        &self,
        input: &SourceInput,
        params: &ps_core::TableParams,
    ) -> Result<Artwork> {
        if self.fonts.fonts.is_empty() {
            return Err(Error::InvalidData("未加载任何字库".into()));
        }
        let (name, bytes) = Self::bytes_of(input)?;
        let name_ref = name.as_deref().unwrap_or("");
        let ext = std::path::Path::new(name_ref)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        // 表格模式只接受文档或纯文本；图片/压缩包等二进制文件若回退为
        // UTF-8 lossy + 分隔文本会排出乱码表格，必须在入口拒绝。
        const TABLE_EXTS: &[&str] = &[
            "docx", "xlsx", "xlsm", "txt", "md", "markdown", "csv", "tsv", "tab",
        ];
        match ext.as_deref() {
            Some(e) if TABLE_EXTS.contains(&e) => {}
            Some(e) => {
                return Err(Error::UnsupportedFormat(format!(
                    ".{e} 不能用于表格模式（支持 docx/xlsx/xlsm/txt/md/csv/tsv）"
                )))
            }
            None => {
                // 无扩展名（如标准输入）仅接受 UTF-8 文本
                if std::str::from_utf8(&bytes).is_err() {
                    return Err(Error::UnsupportedFormat(
                        "表格模式输入不是 UTF-8 文本（支持 docx/xlsx/xlsm/txt/md/csv/tsv）".into(),
                    ));
                }
            }
        }
        let is_office = matches!(ext.as_deref(), Some("docx") | Some("xlsx") | Some("xlsm"));
        let mut data = TableData::default();
        match ps_doc::extract_bytes(name_ref, &bytes) {
            Ok(doc) => {
                if let Some(table) = doc.tables.first() {
                    let (grid, merges) = table.to_layout_grid(true);
                    data.rows = grid;
                    data.merges = merges;
                } else if let Some(sheet) = doc.sheets.first() {
                    let (grid, merges) = sheet.to_layout_grid(true);
                    data.rows = grid;
                    data.merges = merges;
                    if !sheet.col_widths.is_empty() {
                        // Excel 列宽（字符单位）→ 像素（chars×7+5）→ mm（96dpi）
                        data.col_widths = Some(
                            sheet
                                .col_widths
                                .iter()
                                .map(|&c| (c * 7.0 + 5.0) * 25.4 / 96.0)
                                .collect(),
                        );
                    }
                    if !sheet.row_heights.is_empty() {
                        // Excel 行高（磅 pt）→ mm
                        data.row_heights =
                            Some(sheet.row_heights.iter().map(|&h| h * 25.4 / 72.0).collect());
                    }
                }
                // DOCX 正文红字段落（排在表格前）
                if ext.as_deref() == Some("docx") {
                    data.paragraphs = doc
                        .red_paragraphs()
                        .into_iter()
                        .filter(|p| !p.trim().is_empty())
                        .collect();
                }
            }
            Err(e) => {
                // docx/xlsx 等二进制格式解析失败必须上报，
                // 不能静默回退把压缩字节当分隔文本排出乱码
                if is_office {
                    return Err(e);
                }
            }
        }
        if data.rows.is_empty() && data.paragraphs.is_empty() {
            if is_office {
                return Err(Error::InvalidData(
                    "文档中没有可绘制的红字表格或红字段落".into(),
                ));
            }
            let text = String::from_utf8_lossy(&bytes);
            data = TableData::from_delimited_with(&text, params.split_whitespace);
        }
        if data.is_blank() {
            return Err(Error::InvalidData(
                "没有可绘制内容：表格与段落均为空".into(),
            ));
        }
        let mut combined = String::new();
        for p in &data.paragraphs {
            combined.push_str(p);
        }
        for row in &data.rows {
            for cell in row {
                combined.push_str(cell);
            }
        }
        let primary = self
            .pick_font_for_text(&combined)
            .ok_or_else(|| Error::InvalidData("未加载任何字库".into()))?;
        let refs = self.refs_with_primary(primary);
        layout_table_with(&data, params, &refs, self.policy())
    }
}

impl LayoutEngine for LayoutService {
    fn name(&self) -> &'static str {
        "layout-service"
    }

    fn supports(&self, _params: &LayoutParams) -> bool {
        true
    }

    fn layout(
        &self,
        input: &SourceInput,
        params: &LayoutParams,
        _ctx: &ProcessContext<'_>,
    ) -> Result<Artwork> {
        match params {
            LayoutParams::Text(p) => {
                let text = Self::text_of(input)?;
                let primary = self
                    .pick_font_for_text(&text)
                    .ok_or_else(|| Error::InvalidData("未加载任何字库".into()))?;
                let refs = self.refs_with_primary(primary);
                layout_text_with_policy(&text, p, &refs, self.policy())
            }
            LayoutParams::FontText(p) => {
                let text = Self::text_of(input)?;
                self.layout_font_text(&text, p)
            }
            LayoutParams::Grid(p) => {
                let text = Self::text_of(input)?;
                let primary = self
                    .pick_font_for_text(&text)
                    .ok_or_else(|| Error::InvalidData("未加载任何字库".into()))?;
                let refs = self.refs_with_primary(primary);
                let (art, _) = layout_grid_with(&text, p, &refs, self.policy())?;
                Ok(art)
            }
            LayoutParams::Table(p) => self.layout_table_input(input, p),
            LayoutParams::Image(p) => {
                let (_, bytes) = Self::bytes_of(input)?;
                ps_raster::vectorize(&bytes, p)
            }
            LayoutParams::Vector(p) => match input {
                SourceInput::File(path) => ps_vector::import(path, p),
                SourceInput::Bytes { name, data } => {
                    ps_vector::import_bytes(name.as_deref().unwrap_or("input"), data, p)
                }
                SourceInput::Text(_) => Err(Error::InvalidData(
                    "矢量导入需要文件路径或带文件名的字节".into(),
                )),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps_core::{
        Align, AppSettings, EdgeParams, GridParams, ImageMode, ImageParams, LinesParams,
        MachineProfile, PageTemplate, TableParams,
    };
    use ps_font::{Gfont, Glyph};

    fn font() -> Gfont {
        let square = |c: char| {
            Glyph::from_raw(
                c,
                &[0.0f32, -10.0, 10.0, -10.0, 10.0, 0.0, 0.0, 0.0, 0.0, -10.0],
                &[0, 1, 1, 1, 1],
            )
        };
        Gfont::from_glyphs(
            "demo",
            "演示",
            100,
            vec![square('中'), square('文'), square('甲'), square('乙')],
        )
    }

    fn page() -> PageTemplate {
        PageTemplate {
            width: 100.0,
            height: 100.0,
            left: 5.0,
            right: 5.0,
            top: 5.0,
            bottom: 5.0,
            rotation: 0.0,
        }
    }

    fn text_params() -> TextParams {
        TextParams {
            page: page(),
            font_size: 100.0,
            line_height: 1.0,
            letter_spacing: 0.0,
            align: Align::Left,
            first_line_indent: 0.0,
            hanging_indent: 0.0,
        }
    }

    fn ctx() -> (AppSettings, MachineProfile) {
        (AppSettings::default(), MachineProfile::default())
    }

    #[test]
    fn service_dispatches_all_variants() {
        let service = LayoutService::new(FontLibrary::new(vec![font()]));
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };

        for p in [
            LayoutParams::Text(text_params()),
            LayoutParams::FontText(text_params()),
            LayoutParams::Grid(GridParams {
                page: page(),
                ..Default::default()
            }),
            LayoutParams::Table(TableParams {
                page: page(),
                ..Default::default()
            }),
            LayoutParams::Image(ImageParams {
                page: page(),
                mode: ImageMode::Edge(EdgeParams::default()),
                ..Default::default()
            }),
            LayoutParams::Vector(Default::default()),
        ] {
            assert!(service.supports(&p));
        }

        let art = service
            .layout(
                &SourceInput::Text("中文".into()),
                &LayoutParams::Text(text_params()),
                &ctx,
            )
            .unwrap();
        assert_eq!(art.stroke_count(), 2);

        let grid = service
            .layout(
                &SourceInput::Text("中文".into()),
                &LayoutParams::Grid(GridParams {
                    page: page(),
                    rows: 2,
                    cols: 2,
                    ..Default::default()
                }),
                &ctx,
            )
            .unwrap();
        assert_eq!(grid.stroke_count(), 2);

        let table = service
            .layout(
                &SourceInput::Text("中\t文\n甲\t乙".into()),
                &LayoutParams::Table(TableParams {
                    page: page(),
                    draw_grid: false,
                    ..Default::default()
                }),
                &ctx,
            )
            .unwrap();
        assert_eq!(table.stroke_count(), 4);
    }

    #[test]
    fn table_rejects_binary_file_types() {
        let service = LayoutService::new(FontLibrary::new(vec![font()]));
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        let err = service
            .layout(
                &SourceInput::Bytes {
                    name: Some("photo.png".into()),
                    data: vec![0x89, b'P', b'N', b'G', 0, 1, 2],
                },
                &LayoutParams::Table(TableParams {
                    page: page(),
                    draw_grid: false,
                    ..Default::default()
                }),
                &ctx,
            )
            .unwrap_err();
        assert!(err.to_string().contains("不支持"), "err={err}");
    }

    #[test]
    fn table_accepts_tsv_bytes() {
        let service = LayoutService::new(FontLibrary::new(vec![font()]));
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        let art = service
            .layout(
                &SourceInput::Bytes {
                    name: Some("data.tsv".into()),
                    data: "中\t文\n甲\t乙".as_bytes().to_vec(),
                },
                &LayoutParams::Table(TableParams {
                    page: page(),
                    draw_grid: false,
                    ..Default::default()
                }),
                &ctx,
            )
            .unwrap();
        assert_eq!(art.stroke_count(), 4);
    }

    #[test]
    fn image_and_vector_dispatch_from_bytes() {
        let service = LayoutService::new(FontLibrary::new(vec![font()]));
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        // 10x10 黑块 PNG
        let img = image::GrayImage::from_pixel(10, 10, image::Luma([0u8]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageLuma8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        let png = buf.into_inner();
        let art = service
            .layout(
                &SourceInput::Bytes {
                    name: Some("a.png".into()),
                    data: png,
                },
                &LayoutParams::Image(ImageParams {
                    page: page(),
                    mode: ImageMode::Lines(LinesParams::default()),
                    ..Default::default()
                }),
                &ctx,
            )
            .unwrap();
        assert!(art.stroke_count() > 0);

        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm"><path d="M0 0 L10 0 L10 10 L0 10 Z"/></svg>"#;
        let art2 = service
            .layout(
                &SourceInput::Bytes {
                    name: Some("a.svg".into()),
                    data: svg.to_vec(),
                },
                &LayoutParams::Vector(Default::default()),
                &ctx,
            )
            .unwrap();
        assert_eq!(art2.stroke_count(), 1);
    }

    #[test]
    fn resolve_font_prefers_title_over_shared_software_name() {
        let small = {
            let mut f = font();
            f.title = "小的".into();
            f.glyphs = vec![f.glyphs[0].clone()];
            f
        };
        let big = {
            let mut f = font();
            f.title = "大的".into();
            f
        };
        let mut service = LayoutService::new(FontLibrary::new(vec![small, big]));
        service.font_name = Some("大的".into());
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        let art = service
            .layout(
                &SourceInput::Text("文".into()),
                &LayoutParams::Text(text_params()),
                &ctx,
            )
            .unwrap();
        assert_eq!(art.stroke_count(), 1);
    }

    #[test]
    fn font_text_uses_selected_primary_before_other_fonts() {
        use ps_font::Glyph;
        let make = |title: &str, size: f32, extra: Vec<char>| {
            let mut glyphs = Vec::new();
            for c in std::iter::once('中').chain(extra) {
                let f = [0.0f32, -size, size, -size, size, 0.0, 0.0, 0.0, 0.0, -size];
                glyphs.push(Glyph::from_raw(c, &f, &[0, 1, 1, 1, 1]));
            }
            let mut f = Gfont::from_glyphs("demo", title, 100, glyphs);
            f.title = title.into();
            f
        };
        // 字库顺序把大字形库放前面；选中主字库为 small 时应优先用 small 的“中”
        let big = make("big", 20.0, vec!['甲']);
        let small = make("small", 10.0, vec![]);
        let mut service = LayoutService::new(FontLibrary::new(vec![big, small]));
        service.font_name = Some("small".into());
        service.fallback = true;
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        let art = service
            .layout(
                &SourceInput::Text("中甲".into()),
                &LayoutParams::FontText(text_params()),
                &ctx,
            )
            .unwrap();
        let first = &art.pages[0].strokes[0];
        let max_x = first
            .points
            .iter()
            .map(|p| p.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_x = first
            .points
            .iter()
            .map(|p| p.x)
            .fold(f64::INFINITY, f64::min);
        // small 字形宽 10 单位 * scale 0.1 = 1mm；big 为 2mm
        assert!((max_x - min_x - 1.0).abs() < 1e-6, "应优先使用主字库 small");
        assert_eq!(art.fallback_glyphs, vec!['甲']);
    }

    #[test]
    fn service_without_fonts_errors() {
        let service = LayoutService::default();
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        let err = service
            .layout(
                &SourceInput::Text("中".into()),
                &LayoutParams::Text(text_params()),
                &ctx,
            )
            .unwrap_err();
        assert!(err.to_string().contains("未加载"));
    }

    #[test]
    fn source_input_accepts_file() {
        let dir = std::env::temp_dir().join("ps_layout_test2");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("input.txt");
        std::fs::write(&path, "中文").unwrap();
        let service = LayoutService::new(FontLibrary::new(vec![font()]));
        let (settings, profile) = ctx();
        let ctx = ProcessContext {
            settings: &settings,
            profile: &profile,
        };
        let art = service
            .layout(
                &SourceInput::File(path),
                &LayoutParams::Text(text_params()),
                &ctx,
            )
            .unwrap();
        assert_eq!(art.stroke_count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
