//! 表格排版（ExcelTab / DOCX/XLSX 表格 → 页面）。
//!
//! 单元格内复用文字排版引擎；按行高累计自动分页；可选绘制表格线。
//! 支持合并单元格（同一合并区域只画外框、文字在区域内居中/对齐）、单元格内边距、
//! DOCX 正文红字段落（排在表格前）。

use ps_core::{
    Align, Artwork, Error, Page, PageTemplate, Point, Result, Size, Stroke, TableParams, TextParams,
};
use ps_font::Gfont;

use crate::text::{layout_text_with_policy, FallbackPolicy};

/// 表格数据：文本网格 + 可选列宽/行高（mm）+ 合并区域 + 正文段落。
#[derive(Debug, Clone, Default)]
pub struct TableData {
    pub rows: Vec<Vec<String>>,
    pub col_widths: Option<Vec<f64>>,
    pub row_heights: Option<Vec<f64>>,
    /// 合并区域 `(r0, c0, r1, c1)`，0 起、闭区间。
    pub merges: Vec<(usize, usize, usize, usize)>,
    /// 表格前的段落文本（DOCX 正文红字段落）。
    pub paragraphs: Vec<String>,
}

impl TableData {
    /// 从 TSV/CSV 文本解析（优先制表符，其次逗号）。
    pub fn from_delimited(text: &str) -> Self {
        let delim = if text.contains('\t') { '\t' } else { ',' };
        let rows = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split(delim).map(|c| c.trim().to_string()).collect())
            .collect();
        Self {
            rows,
            col_widths: None,
            row_heights: None,
            merges: Vec::new(),
            paragraphs: Vec::new(),
        }
    }

    pub fn cols(&self) -> usize {
        self.rows.iter().map(|r| r.len()).max().unwrap_or(0)
    }

    fn max_col(&self) -> usize {
        let mut cols = self.cols();
        for &(_, _, _, c1) in &self.merges {
            cols = cols.max(c1 + 1);
        }
        cols
    }

    fn max_row(&self) -> usize {
        let mut rows = self.rows.len();
        for &(_, _, r1, _) in &self.merges {
            rows = rows.max(r1 + 1);
        }
        rows
    }

    /// 是否没有任何可绘制内容。
    pub fn is_blank(&self) -> bool {
        self.rows
            .iter()
            .all(|r| r.iter().all(|c| c.trim().is_empty()))
            && self.paragraphs.iter().all(|p| p.trim().is_empty())
    }
}

/// 表格排版为多页 [`Artwork`]。
pub fn layout_table(data: &TableData, params: &TableParams, font: &Gfont) -> Result<Artwork> {
    layout_table_with(data, params, &[font], FallbackPolicy::None)
}

/// 表格排版（多字库回退版）。
pub fn layout_table_with(
    data: &TableData,
    params: &TableParams,
    fonts: &[&Gfont],
    policy: FallbackPolicy,
) -> Result<Artwork> {
    let template = &params.page;
    let content = template.content_size();
    let cols = data.max_col().max(1);
    let row_count = data.max_row();
    if content.width <= 0.0 || content.height <= 0.0 {
        return Err(Error::InvalidData("页面内容区尺寸无效".into()));
    }
    if fonts.is_empty() {
        return Err(Error::InvalidData("未加载任何字库".into()));
    }
    if row_count == 0 && data.paragraphs.is_empty() {
        return Ok(Artwork {
            pages: vec![Page {
                label: None,
                size: Size::new(template.width, template.height),
                strokes: Vec::new(),
            }],
            ..Default::default()
        });
    }
    let gap = f64::from(params.cell_gap).max(0.0);
    let col_w: Vec<f64> = match &data.col_widths {
        Some(w) if w.len() >= cols => w[..cols].to_vec(),
        _ => vec![(content.width - (cols as f64 - 1.0) * gap).max(1.0) / cols as f64; cols],
    };
    let nominal_row = 10.0 * f64::from(params.line_height).max(0.1);
    let row_h: Vec<f64> = match &data.row_heights {
        Some(h) if h.len() >= row_count && row_count > 0 => h[..row_count].to_vec(),
        _ => vec![nominal_row; row_count],
    };

    // 归一化合并区域：过滤越界/单格区域，并标记被覆盖的非锚点单元
    let mut covered = vec![vec![false; cols]; row_count];
    let mut spans = vec![vec![(0usize, 0usize); cols]; row_count]; // (rowspan-1, colspan-1)
    for &(r0, c0, r1, c1) in &data.merges {
        if r0 >= row_count || c0 >= cols {
            continue;
        }
        let r1 = r1.min(row_count - 1);
        let c1 = c1.min(cols - 1);
        if r1 <= r0 && c1 <= c0 {
            continue;
        }
        spans[r0][c0] = (r1 - r0, c1 - c0);
        for (r, row) in covered.iter_mut().enumerate().take(r1 + 1).skip(r0) {
            for (c, flag) in row.iter_mut().enumerate().take(c1 + 1).skip(c0) {
                if r != r0 || c != c0 {
                    *flag = true;
                }
            }
        }
    }
    let col_x = |c: usize| -> f64 {
        let mut x = template.left;
        for w in &col_w[..c.min(cols)] {
            x += w + gap;
        }
        x
    };

    let mut pages: Vec<Page> = Vec::new();
    let mut strokes: Vec<Stroke> = Vec::new();
    let mut missing_glyphs: Vec<char> = Vec::new();
    let mut fallback_glyphs: Vec<char> = Vec::new();
    let mut y = template.top;
    let mut page_has_content = false;
    let bottom_limit = template.top + content.height + 1e-6;

    let push_page = |pages: &mut Vec<Page>, strokes: &mut Vec<Stroke>| {
        pages.push(Page {
            label: None,
            size: Size::new(template.width, template.height),
            strokes: std::mem::take(strokes),
        });
    };

    // 1) 表格前段落（DOCX 正文红字段落）
    for para in &data.paragraphs {
        if para.trim().is_empty() {
            continue;
        }
        if page_has_content && y + nominal_row > bottom_limit {
            push_page(&mut pages, &mut strokes);
            y = template.top;
        }
        let sub = PageTemplate {
            width: content.width,
            height: nominal_row,
            left: 0.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
            rotation: 0.0,
        };
        let tp = TextParams {
            page: sub,
            font_size: params.font_size,
            line_height: 1.0,
            letter_spacing: 0.0,
            align: params.align,
            first_line_indent: 0.0,
            hanging_indent: 0.0,
        };
        let art = layout_text_with_policy(para, &tp, fonts, policy)?;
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
                    .map(|pt| Point::new(pt.x + template.left, pt.y + y))
                    .collect();
                strokes.push(Stroke::new(pts, s.closed));
            }
        }
        y += nominal_row;
        page_has_content = true;
    }

    // 2) 表格主体
    for ri in 0..row_count {
        let h = row_h[ri];
        if page_has_content && y + h > bottom_limit {
            push_page(&mut pages, &mut strokes);
            y = template.top;
        }
        for ci in 0..cols {
            if covered[ri][ci] {
                continue;
            }
            let (dr, dc) = spans[ri][ci];
            let cell_w: f64 = col_w[ci..=ci + dc].iter().sum::<f64>() + gap * dc as f64;
            let cell_h: f64 = row_h[ri..=ri + dr].iter().sum::<f64>();
            let x = col_x(ci);
            let text = data
                .rows
                .get(ri)
                .and_then(|r| r.get(ci))
                .map(String::as_str)
                .unwrap_or("");
            if !text.trim().is_empty() {
                // 单元内安全边距：约 15% 短边，限制在 0.6–1.5mm 之间
                let pad = (cell_w.min(cell_h) * 0.15).clamp(0.6, 1.5);
                let inner_w = (cell_w - 2.0 * pad).max(0.5);
                let inner_h = (cell_h - 2.0 * pad).max(0.5);
                // 内容过宽时按字数估算缩小字号，避免自动换行后被单元高度裁掉
                let char_count = text.chars().filter(|c| !c.is_whitespace()).count().max(1) as f64;
                let mut cell_font_size = f64::from(params.font_size).max(1.0);
                let est_w = char_count * inner_h * (cell_font_size / 100.0) * 0.95;
                if est_w > inner_w {
                    cell_font_size = (inner_w / (char_count * inner_h * 0.95) * 100.0).max(10.0);
                }
                let merged = dr > 0 || dc > 0;
                let sub = PageTemplate {
                    width: cell_w,
                    height: cell_h,
                    left: pad,
                    right: pad,
                    top: pad,
                    bottom: pad,
                    rotation: 0.0,
                };
                let tp = TextParams {
                    page: sub,
                    font_size: cell_font_size as f32,
                    line_height: 1.0,
                    letter_spacing: 0.0,
                    // 合并区域默认居中，其余沿用表格对齐设置
                    align: if merged { Align::Center } else { params.align },
                    first_line_indent: 0.0,
                    hanging_indent: 0.0,
                };
                let art = layout_text_with_policy(text, &tp, fonts, policy)?;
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
                if let Some(cell_page) = art.pages.first() {
                    for s in &cell_page.strokes {
                        let pts = s
                            .points
                            .iter()
                            .map(|p| Point::new(p.x + x, p.y + y))
                            .collect();
                        strokes.push(Stroke::new(pts, s.closed));
                    }
                }
            }
            if params.draw_grid {
                strokes.push(rect(x, y, cell_w, cell_h));
            }
        }
        y += h;
        page_has_content = true;
    }
    if !strokes.is_empty() || pages.is_empty() {
        pages.push(Page {
            label: None,
            size: Size::new(template.width, template.height),
            strokes,
        });
    }
    Ok(Artwork {
        pages,
        missing_glyphs,
        fallback_glyphs,
    })
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Stroke {
    Stroke::new(
        vec![
            Point::new(x, y),
            Point::new(x + w, y),
            Point::new(x + w, y + h),
            Point::new(x, y + h),
        ],
        true,
    )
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
        Gfont::from_glyphs(
            "demo",
            "演示",
            100,
            vec![sq('中'), sq('文'), sq('甲'), sq('乙')],
        )
    }

    fn params() -> TableParams {
        TableParams {
            page: PageTemplate {
                width: 100.0,
                height: 100.0,
                left: 0.0,
                right: 0.0,
                top: 0.0,
                bottom: 0.0,
                rotation: 0.0,
            },
            cell_gap: 0.0,
            draw_grid: true,
            background_alpha: 1.0,
            font_size: 90.0,
            line_height: 1.0,
            align: Align::Left,
        }
    }

    #[test]
    fn tsv_parse_and_layout_with_grid() {
        let data = TableData::from_delimited("中\t文\n甲\t乙");
        assert_eq!(data.cols(), 2);
        let art = layout_table(&data, &params(), &font()).unwrap();
        assert_eq!(art.pages.len(), 1);
        // 4 个字 + 4 条表格线
        assert_eq!(art.pages[0].strokes.len(), 8);
        assert!(art.pages[0].strokes.iter().any(|s| s.closed));
    }

    #[test]
    fn no_grid_only_text() {
        let mut p = params();
        p.draw_grid = false;
        let data = TableData::from_delimited("中\t文");
        let art = layout_table(&data, &p, &font()).unwrap();
        assert_eq!(art.pages[0].strokes.len(), 2);
    }

    #[test]
    fn rows_paginate_by_height() {
        let mut p = params();
        p.page.height = 25.0; // 仅容 2 行（10mm）
        let data = TableData::from_delimited("中\n文\n甲\n乙");
        let art = layout_table(&data, &p, &font()).unwrap();
        assert!(art.pages.len() >= 2);
    }

    #[test]
    fn merged_cell_draws_single_outer_grid_and_centers_text() {
        let mut p = params();
        p.page.width = 60.0;
        let data = TableData {
            rows: vec![
                vec!["甲".into(), "乙".into(), "文".into()],
                vec!["".into(), "中".into(), "".into()],
            ],
            merges: vec![(1, 1, 1, 2)],
            ..Default::default()
        };
        let art = layout_table(&data, &p, &font()).unwrap();
        let page = &art.pages[0];
        let bbox = |s: &Stroke| {
            let min_x = s.points.iter().map(|q| q.x).fold(f64::INFINITY, f64::min);
            let max_x = s
                .points
                .iter()
                .map(|q| q.x)
                .fold(f64::NEG_INFINITY, f64::max);
            (min_x, max_x)
        };
        // 2 行 × 3 列合并 1 处（20+20mm 区域）→ 5 条格线（宽 ≥20mm 的闭合框）
        let grids = page
            .strokes
            .iter()
            .filter(|s| s.closed && (bbox(s).1 - bbox(s).0) >= 19.0)
            .count();
        assert_eq!(grids, 5, "合并单元格内部不应再画竖线");
        // 合并区域 x∈[20,60]、中心 40mm；找到第二行唯一字符“中”的笔画
        let merged_text = page
            .strokes
            .iter()
            .filter(|s| (bbox(s).1 - bbox(s).0) < 15.0)
            .find(|s| s.points.iter().all(|q| q.y >= 10.0))
            .expect("合并单元文字");
        let (min_x, max_x) = bbox(merged_text);
        let cx = (min_x + max_x) / 2.0;
        assert!((cx - 40.0).abs() < 6.0, "合并文字应大致居中: cx={cx}");
    }

    #[test]
    fn cell_padding_keeps_text_inside_border() {
        let mut p = params();
        p.page.width = 40.0;
        p.page.height = 20.0;
        let data = TableData {
            rows: vec![vec!["甲乙".into()]],
            row_heights: Some(vec![10.0]),
            col_widths: Some(vec![40.0]),
            ..Default::default()
        };
        let art = layout_table(&data, &p, &font()).unwrap();
        let page = &art.pages[0];
        let text_min_x = page
            .strokes
            .iter()
            .filter(|s| !s.closed)
            .flat_map(|s| &s.points)
            .map(|p| p.x)
            .fold(f64::INFINITY, f64::min);
        assert!(text_min_x > 0.6, "文字应与左边框保持内边距: {text_min_x}");
    }

    #[test]
    fn docx_paragraphs_are_laid_out_before_table() {
        let data = TableData {
            rows: vec![vec!["中".into()]],
            paragraphs: vec!["甲".into(), "乙".into()],
            ..Default::default()
        };
        let art = layout_table(&data, &params(), &font()).unwrap();
        // 2 段 + 1 单元文字 + 1 条格线
        assert_eq!(art.stroke_count(), 4);
    }
}
