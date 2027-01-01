//! 誊写模板（ExcelTab / `copy_templete.json`）：页面 + 若干文本框 + 背景图透明度。
//!
//! 每个文本框在自身矩形内复用文字排版引擎，支持左/中/右/分散对齐与首行/悬挂缩进。
//! 模板可序列化为 JSON（键名 `speType/speValue/leftValue/rightValue`）。

use std::path::Path;

use ps_core::{Align, Artwork, Error, Page, PageTemplate, Point, Result, Size, Stroke, TextParams};
use ps_font::{FontLibrary, Gfont};
use serde::{Deserialize, Serialize};

use crate::text::{layout_text_with_policy, FallbackPolicy};

/// 缩进类型（0 无 / 1 首行缩进 / 2 悬挂）。
///
/// `copy_templete.json` 的 `speType` 是整数，
/// 因此序列化为整数 0/1/2；读取时同时兼容旧版字符串变体名。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IndentKind {
    #[default]
    None,
    FirstLine,
    Hanging,
}

impl Serialize for IndentKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let v = match self {
            Self::None => 0i64,
            Self::FirstLine => 1,
            Self::Hanging => 2,
        };
        serializer.serialize_i64(v)
    }
}

impl<'de> Deserialize<'de> for IndentKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Int(i64),
            Str(String),
        }
        match Repr::deserialize(deserializer)? {
            Repr::Int(0) => Ok(Self::None),
            Repr::Int(1) => Ok(Self::FirstLine),
            Repr::Int(2) => Ok(Self::Hanging),
            Repr::Int(n) => Err(serde::de::Error::custom(format!("未知的 speType: {n}"))),
            Repr::Str(s) => match s.as_str() {
                "None" => Ok(Self::None),
                "FirstLine" => Ok(Self::FirstLine),
                "Hanging" => Ok(Self::Hanging),
                other => Err(serde::de::Error::custom(format!("未知的缩进类型: {other}"))),
            },
        }
    }
}

/// 段落缩进与左右边距（mm）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Indent {
    #[serde(rename = "speType")]
    pub kind: IndentKind,
    #[serde(rename = "speValue")]
    pub value: f64,
    #[serde(rename = "leftValue")]
    pub left: f64,
    #[serde(rename = "rightValue")]
    pub right: f64,
}

/// 一个文本框。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextItem {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub text: String,
    #[serde(rename = "textSize")]
    pub font_size: f32,
    #[serde(rename = "lineHeight")]
    pub line_height: f32,
    #[serde(rename = "charSpace")]
    pub letter_spacing: f32,
    #[serde(rename = "lineAlign")]
    pub align: Align,
    pub indent: Indent,
    /// 指定字库（title/文件名/name）；空则用默认。
    pub font: Option<String>,
}

impl Default for TextItem {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 40.0,
            text: String::new(),
            font_size: 95.0,
            line_height: 1.0,
            letter_spacing: 0.0,
            align: Align::Left,
            indent: Indent::default(),
            font: None,
        }
    }
}

/// 誊写模板。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CopyTemplate {
    pub page: PageTemplate,
    /// 纵向（true）/横向（false）。
    pub vertical: bool,
    #[serde(rename = "imageAlpha")]
    pub background_alpha: f32,
    /// 背景图路径（仅预览用，不参与几何）。
    pub background: Option<String>,
    pub items: Vec<TextItem>,
}

impl Default for CopyTemplate {
    fn default() -> Self {
        Self {
            page: PageTemplate::default(),
            vertical: true,
            background_alpha: 1.0,
            background: None,
            items: Vec::new(),
        }
    }
}

/// 模板文本相对文本框左/右边界的默认安全内边距（mm），避免贴页边字形被裁切。
pub const TEMPLATE_EDGE_INSET: f64 = 0.5;

impl CopyTemplate {
    /// 读取并校验模板 JSON：要求顶层为对象且包含 `items` 数组，每个条目需有 `text` 字段。
    ///
    /// 解析/结构错误一律用 [`Error::InvalidData`]（用户写错了 JSON），不用「存储错误」，
    /// 避免把语法问题误报成磁盘故障。
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| Error::InvalidData(format!("模板 JSON 语法错误: {e}")))?;
        let Some(obj) = value.as_object() else {
            return Err(Error::InvalidData("模板 JSON 顶层必须是对象".into()));
        };
        let Some(items) = obj.get("items") else {
            return Err(Error::InvalidData(
                "模板 JSON 缺少 items 字段（文本框数组）".into(),
            ));
        };
        let Some(items) = items.as_array() else {
            return Err(Error::InvalidData("模板 JSON 的 items 必须是数组".into()));
        };
        for (i, item) in items.iter().enumerate() {
            let Some(item_obj) = item.as_object() else {
                return Err(Error::InvalidData(format!(
                    "模板 JSON 的 items[{i}] 必须是对象"
                )));
            };
            if !item_obj.get("text").is_some_and(|v| v.is_string()) {
                return Err(Error::InvalidData(format!(
                    "模板 JSON 的 items[{i}] 缺少 text 字符串字段"
                )));
            }
        }
        serde_json::from_value(value)
            .map_err(|e| Error::InvalidData(format!("模板 JSON 字段类型错误: {e}")))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| Error::Storage(e.to_string()))?;
        std::fs::write(path, json)?;
        Ok(())
    }

    /// 实际页面尺寸（横向时交换宽高）。
    pub fn effective_page(&self) -> PageTemplate {
        let mut p = self.page.clone();
        if !self.vertical {
            std::mem::swap(&mut p.width, &mut p.height);
        }
        p
    }
}

/// 模板排版：每个文本框取其矩形内第一页（超出部分裁剪）。
///
/// `default_font` 为 `font: null`（继承全局）文本框的默认字库；缺字仅记录在
/// [`Artwork::missing_glyphs`] 中，不静默吞掉。
pub fn layout_template(
    tpl: &CopyTemplate,
    fonts: &FontLibrary,
    default_font: Option<&Gfont>,
) -> Result<Artwork> {
    layout_template_inner(tpl, fonts, default_font, false)
}

/// 模板排版（按全局字库键与回退开关解析字体）。
///
/// - 文本框 `font` 为空 / null 时继承 `default_font_name` 指定的全局字库；
/// - `fallback = true` 时缺字按字库顺序回退，否则仅全角标点允许同码位回退。
pub fn layout_template_with(
    tpl: &CopyTemplate,
    fonts: &FontLibrary,
    default_font_name: Option<&str>,
    fallback: bool,
) -> Result<Artwork> {
    let default_font = default_font_name.and_then(|key| find_font(fonts, key));
    let default_font = default_font.or_else(|| {
        // 未指定全局字库：按模板文本覆盖率挑选最合适的字库，避免落到只有 4 字的小字库
        let mut chars: Vec<char> = Vec::new();
        for item in &tpl.items {
            for c in item.text.chars() {
                if !c.is_whitespace() && !chars.contains(&c) {
                    chars.push(c);
                }
            }
        }
        fonts
            .fonts
            .iter()
            .filter(|f| f.font_size > 0)
            .max_by_key(|f| {
                chars
                    .iter()
                    .filter(|&&c| f.glyph_index(c).is_some())
                    .count()
            })
            .filter(|f| f.glyph_count() > 0)
    });
    layout_template_inner(tpl, fonts, default_font, fallback)
}

fn find_font<'a>(fonts: &'a FontLibrary, key: &str) -> Option<&'a Gfont> {
    fonts
        .find(key)
        .or_else(|| fonts.find_by_file_name(key))
        .or_else(|| fonts.fonts.iter().find(|f| f.name == key))
}

fn layout_template_inner(
    tpl: &CopyTemplate,
    fonts: &FontLibrary,
    default_font: Option<&Gfont>,
    fallback: bool,
) -> Result<Artwork> {
    let page = tpl.effective_page();
    let mut strokes: Vec<Stroke> = Vec::new();
    let mut missing_glyphs: Vec<char> = Vec::new();
    let mut fallback_glyphs: Vec<char> = Vec::new();
    let has_text = tpl
        .items
        .iter()
        .any(|it| !it.text.trim().is_empty() && it.w > 0.0 && it.h > 0.0);
    if has_text && fonts.fonts.is_empty() {
        return Err(Error::InvalidData("未加载任何字库".into()));
    }
    for item in &tpl.items {
        if item.text.is_empty() || item.w <= 0.0 || item.h <= 0.0 {
            continue;
        }
        let Some(primary) = resolve_item_font(item, fonts, default_font) else {
            continue;
        };
        // 主字库优先，其余字库作为回退候选（按策略决定是否启用）
        let mut refs: Vec<&Gfont> = vec![primary];
        for f in &fonts.fonts {
            if !std::ptr::eq(f, primary) && f.font_size > 0 {
                refs.push(f);
            }
        }
        let policy = if fallback {
            FallbackPolicy::All
        } else {
            FallbackPolicy::PunctuationOnly
        };
        let (first, hang) = match item.indent.kind {
            IndentKind::FirstLine => (item.indent.value, 0.0),
            IndentKind::Hanging => (0.0, item.indent.value),
            IndentKind::None => (0.0, 0.0),
        };
        // 文本框 x=0 时字形贴页边会被裁切：默认向框内缩进 0.5mm 安全边距
        let sub = PageTemplate {
            width: item.w,
            height: item.h,
            left: item.indent.left.max(0.0) + TEMPLATE_EDGE_INSET,
            right: item.indent.right.max(0.0) + TEMPLATE_EDGE_INSET,
            top: 0.0,
            bottom: 0.0,
            rotation: 0.0,
        };
        let tp = TextParams {
            page: sub,
            font_size: item.font_size,
            line_height: item.line_height,
            letter_spacing: item.letter_spacing,
            align: item.align,
            first_line_indent: first as f32,
            hanging_indent: hang as f32,
        };
        let art = layout_text_with_policy(&item.text, &tp, &refs, policy)?;
        for &c in &art.missing_glyphs {
            if !missing_glyphs.contains(&c) {
                missing_glyphs.push(c);
            }
        }
        for &c in &art.fallback_glyphs {
            if !fallback_glyphs.contains(&c) {
                fallback_glyphs.push(c);
            }
        }
        if let Some(p) = art.pages.first() {
            for s in &p.strokes {
                let pts = s
                    .points
                    .iter()
                    .map(|pt| Point::new(pt.x + item.x, pt.y + item.y))
                    .collect();
                strokes.push(Stroke::new(pts, s.closed));
            }
        }
    }
    Ok(Artwork {
        pages: vec![Page {
            label: None,
            size: Size::new(page.width, page.height),
            strokes,
        }],
        missing_glyphs,
        fallback_glyphs,
    })
}

fn resolve_item_font<'a>(
    item: &TextItem,
    fonts: &'a FontLibrary,
    default: Option<&'a Gfont>,
) -> Option<&'a Gfont> {
    if let Some(key) = item.font.as_deref().filter(|s| !s.is_empty()) {
        if let Some(f) = find_font(fonts, key) {
            return Some(f);
        }
    }
    default.or_else(|| {
        fonts
            .fonts
            .iter()
            .find(|f| f.font_size > 0 && f.glyph_count() > 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps_font::Glyph;

    fn font() -> Gfont {
        let sq = |c: char| {
            Glyph::from_raw(
                c,
                &[0.0f32, -10.0, 10.0, -10.0, 10.0, 0.0, 0.0, 0.0, 0.0, -10.0],
                &[0, 1, 1, 1, 1],
            )
        };
        Gfont::from_glyphs("demo", "演示", 100, vec![sq('中'), sq('文')])
    }

    #[test]
    fn template_places_items() {
        let tpl = CopyTemplate {
            items: vec![TextItem {
                x: 10.0,
                y: 20.0,
                w: 80.0,
                h: 30.0,
                text: "中文".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let fonts = FontLibrary::new(vec![font()]);
        let art = layout_template(&tpl, &fonts, None).unwrap();
        assert_eq!(art.pages[0].strokes.len(), 2);
        let min_x = art.pages[0]
            .strokes
            .iter()
            .flat_map(|s| &s.points)
            .map(|p| p.x)
            .fold(f64::INFINITY, f64::min);
        assert!(min_x >= 10.0);
    }

    #[test]
    fn json_roundtrip_keeps_java_keys() {
        let tpl = CopyTemplate {
            items: vec![TextItem {
                text: "中文".into(),
                indent: Indent {
                    kind: IndentKind::FirstLine,
                    value: 8.0,
                    left: 2.0,
                    right: 2.0,
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&tpl).unwrap();
        assert!(json.contains("speType"));
        assert!(json.contains("speValue"));
        assert!(json.contains("leftValue"));
        // speType 必须输出为整数（解析端按整数读取）
        assert!(json.contains("\"speType\":1"), "json={json}");
        let back: CopyTemplate = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tpl);
    }

    #[test]
    fn legacy_integer_spe_type_is_accepted() {
        // copy_templete.json：speType 为整数 0/1/2
        let json = r#"{"items":[{"text":"中文","indent":{"speType":2,"speValue":6.0,"leftValue":1.0,"rightValue":1.0}}]}"#;
        let tpl: CopyTemplate = serde_json::from_str(json).unwrap();
        assert_eq!(tpl.items[0].indent.kind, IndentKind::Hanging);
        assert_eq!(tpl.items[0].indent.value, 6.0);
        let json0 = r#"{"items":[{"indent":{"speType":0}}]}"#;
        let tpl0: CopyTemplate = serde_json::from_str(json0).unwrap();
        assert_eq!(tpl0.items[0].indent.kind, IndentKind::None);
        // 非法值报错而不是静默吞掉
        let bad = r#"{"items":[{"indent":{"speType":9}}]}"#;
        assert!(serde_json::from_str::<CopyTemplate>(bad).is_err());
    }

    #[test]
    fn horizontal_swaps_page() {
        let tpl = CopyTemplate {
            vertical: false,
            ..Default::default()
        };
        let p = tpl.effective_page();
        assert!(p.width > p.height);
    }
}
