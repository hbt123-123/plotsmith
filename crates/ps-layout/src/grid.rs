//! 格子排版。
//!
//! 每格一字，格内按标点类别定位；行满自动换行、超页自动分页；
//! 行尾禁则标点悬挂到格外，行首「《（“」与下一字共挤末格。

use ps_core::{Artwork, Error, GridParams, Page, Point, Result, Size, Stroke};
use ps_font::metrics::place_glyph;
use ps_font::Gfont;

use crate::text::{is_fullwidth_punctuation, FallbackPolicy};

/// 行信息：全局行号、本格行消费字符数、起始字符下标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridLine {
    pub index: usize,
    pub count: usize,
    pub start: usize,
}

const PUNCT_D: &str = "。，、：,";
const PUNCT_E: &str = "？！》）";
const PUNCT_F: &str = "《（";
const PUNCT_G: &str = "“";
const PUNCT_H: &str = "”";
const TAIL: &str = "。，、：,？！》）》）”…";
const OPEN: &str = "《（“";

/// 格子排版：返回多页 [`Artwork`] 与每行信息。
pub fn layout_grid(
    text: &str,
    params: &GridParams,
    font: &Gfont,
) -> Result<(Artwork, Vec<GridLine>)> {
    layout_grid_with(text, params, &[font], FallbackPolicy::None)
}

/// 格子排版（多字库回退版）：主字库优先，其余字库按策略回退。
pub fn layout_grid_with(
    text: &str,
    params: &GridParams,
    fonts: &[&Gfont],
    policy: FallbackPolicy,
) -> Result<(Artwork, Vec<GridLine>)> {
    let template = &params.page;
    let content = template.content_size();
    let rows = params.rows.max(1) as usize;
    let cols = params.cols.max(1) as usize;
    if content.width <= 0.0 || content.height <= 0.0 {
        return Err(Error::InvalidData("页面内容区尺寸无效".into()));
    }
    if fonts.is_empty() {
        return Err(Error::InvalidData("未提供字库".into()));
    }
    if !fonts.iter().any(|f| f.font_size > 0) {
        return Err(Error::InvalidData("字库基准字号无效".into()));
    }
    let row_gap = f64::from(params.row_gap);
    let col_gap = f64::from(params.col_gap);
    let cell_w = (content.width - (cols as f64 - 1.0) * col_gap) / cols as f64;
    let cell_h = (content.height - (rows as f64 - 1.0) * row_gap) / rows as f64;
    if cell_w <= 0.0 || cell_h <= 0.0 {
        return Err(Error::InvalidData(
            "格子尺寸无效（行列数或间隔过大）".into(),
        ));
    }
    let font_pct = f64::from(params.font_size) / 100.0;

    // CRLF 文本中的 '\r' 不占格（否则每行行首多一个隐形格，后续字符全部错位）
    let chars: Vec<char> = text.chars().filter(|&c| c != '\r').collect();
    let mut pages: Vec<Page> = Vec::new();
    let mut lines: Vec<GridLine> = Vec::new();
    let mut missing: Vec<char> = Vec::new();
    let mut fallback: Vec<char> = Vec::new();
    let mut pos = 0usize;
    let mut page_idx = 0usize;

    while pos < chars.len() {
        let mut strokes: Vec<Stroke> = Vec::new();
        for r in 0..rows {
            let cy = template.top + r as f64 * (cell_h + row_gap) + cell_h / 2.0;
            let row_start = pos;
            let mut count = 0usize;
            let mut last_cx = template.left;
            let mut full = false;
            for c in 0..cols {
                if pos >= chars.len() {
                    break;
                }
                let cx = template.left + c as f64 * (cell_w + col_gap) + cell_w / 2.0;
                last_cx = cx;
                let ch = chars[pos];
                pos += 1;
                count += 1;
                if ch == '\n' {
                    break;
                }
                if c == cols - 1 && OPEN.contains(ch) && pos < chars.len() {
                    // 末格为开括号/引号：与下一字共挤一格
                    let next = chars[pos];
                    pos += 1;
                    count += 1;
                    place_or_record(
                        fonts,
                        policy,
                        cell_w,
                        cell_h,
                        font_pct,
                        next,
                        cx,
                        cy,
                        &mut strokes,
                        &mut missing,
                        &mut fallback,
                    );
                    place_or_record(
                        fonts,
                        policy,
                        cell_w,
                        cell_h,
                        font_pct,
                        ch,
                        cx - cell_w / 3.0,
                        cy,
                        &mut strokes,
                        &mut missing,
                        &mut fallback,
                    );
                } else {
                    place_or_record(
                        fonts,
                        policy,
                        cell_w,
                        cell_h,
                        font_pct,
                        ch,
                        cx,
                        cy,
                        &mut strokes,
                        &mut missing,
                        &mut fallback,
                    );
                }
                if c == cols - 1 {
                    full = true;
                }
            }
            lines.push(GridLine {
                index: r + page_idx * rows,
                count,
                start: row_start,
            });
            if pos >= chars.len() {
                break;
            }
            if full && pos < chars.len() {
                // 行尾禁则标点悬挂到末格右侧之外
                let next = chars[pos];
                if TAIL.contains(next) {
                    let mut fb = Vec::new();
                    place_or_record(
                        fonts,
                        policy,
                        cell_w,
                        cell_h,
                        font_pct,
                        next,
                        last_cx + cell_w,
                        cy,
                        &mut strokes,
                        &mut missing,
                        &mut fb,
                    );
                    for c in fb {
                        if !fallback.contains(&c) {
                            fallback.push(c);
                        }
                    }
                    pos += 1;
                }
                if pos < chars.len() && chars[pos] == '\n' {
                    pos += 1;
                }
            }
        }
        pages.push(Page {
            label: None,
            size: Size::new(template.width, template.height),
            strokes,
        });
        page_idx += 1;
    }

    if pages.is_empty() {
        pages.push(Page {
            label: None,
            size: Size::new(template.width, template.height),
            strokes: Vec::new(),
        });
    }
    Ok((
        Artwork {
            pages,
            missing_glyphs: missing,
            fallback_glyphs: fallback,
        },
        lines,
    ))
}

#[allow(clippy::too_many_arguments)]
fn place_or_record(
    fonts: &[&Gfont],
    policy: FallbackPolicy,
    cell_w: f64,
    cell_h: f64,
    font_pct: f64,
    ch: char,
    cx: f64,
    cy: f64,
    out: &mut Vec<Stroke>,
    missing: &mut Vec<char>,
    fallback: &mut Vec<char>,
) {
    if ch.is_whitespace() {
        return;
    }
    match place_char(fonts, policy, ch, cell_w, cell_h, font_pct, cx, cy, out) {
        Some(0) => {}
        Some(_) => {
            if !fallback.contains(&ch) {
                fallback.push(ch);
            }
        }
        None => {
            if !missing.contains(&ch) {
                missing.push(ch);
            }
            // 缺字占位框：格中心画闭合方框，标明此处缺少字形
            let half = (cell_w.min(cell_h) * font_pct.clamp(0.2, 1.5) * 0.25).max(0.2);
            out.push(Stroke::new(
                vec![
                    Point::new(cx - half, cy - half),
                    Point::new(cx + half, cy - half),
                    Point::new(cx + half, cy + half),
                    Point::new(cx - half, cy + half),
                ],
                true,
            ));
        }
    }
}

/// 按标点类别把单字放入格内；返回命中的字库下标。
#[allow(clippy::too_many_arguments)]
fn place_char(
    fonts: &[&Gfont],
    policy: FallbackPolicy,
    ch: char,
    cell_w: f64,
    cell_h: f64,
    font_pct: f64,
    cx: f64,
    cy: f64,
    out: &mut Vec<Stroke>,
) -> Option<usize> {
    for (fi, font) in fonts.iter().enumerate() {
        if fi > 0 {
            let allow = match policy {
                FallbackPolicy::All => true,
                FallbackPolicy::PunctuationOnly => is_fullwidth_punctuation(ch),
                FallbackPolicy::None => false,
            };
            if !allow {
                break;
            }
        }
        if font.font_size <= 0 {
            continue;
        }
        let base = cell_w.min(cell_h);
        let scale = base / f64::from(font.font_size) * font_pct;
        let Some(glyph) = font.glyph(ch) else {
            continue;
        };
        let placed = place_glyph(glyph, Point::ZERO, scale);
        let Some(bbox) = placed.bbox else { continue };
        let minx = bbox.min.x;
        let miny = bbox.min.y;
        let w = bbox.max.x - bbox.min.x;
        let h = bbox.max.y - bbox.min.y;
        // 归一化到原点后按类别平移（与原实现一致）。
        let (tx, ty) = if PUNCT_D.contains(ch) {
            (
                cx - (cell_w / 2.0 - w) / 2.0 - minx,
                cy + (cell_h / 2.0 - h) / 2.0,
            )
        } else if PUNCT_E.contains(ch) {
            (cx - (cell_w / 2.0 - w) / 2.0 - minx, cy - h / 2.0)
        } else if PUNCT_F.contains(ch) {
            (cx + (cell_w / 2.0 - w) / 2.0, cy - h / 2.0)
        } else if PUNCT_G.contains(ch) {
            (
                cx + (cell_w / 2.0 - w) / 2.0,
                cy - (cell_h / 2.0 - h) / 2.0 - h,
            )
        } else if PUNCT_H.contains(ch) {
            (
                cx - (cell_w / 2.0 - w) / 2.0 - minx,
                cy - (cell_h / 2.0 - h) / 2.0 - h,
            )
        } else {
            (cx - w / 2.0, cy + miny + cell_h / 4.0)
        };
        for line in &placed.outlines {
            if line.points.len() < 2 {
                continue;
            }
            let pts = line
                .points
                .iter()
                .map(|p| Point::new(p.x - minx + tx, p.y - miny + ty))
                .collect();
            out.push(Stroke::new(pts, line.closed));
        }
        return Some(fi);
    }
    None
}

/// 便捷入口：单字库格子排版（丢弃行信息）。
pub fn layout_grid_artwork(text: &str, params: &GridParams, font: &Gfont) -> Result<Artwork> {
    Ok(layout_grid(text, params, font)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps_core::PageTemplate;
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
            vec![sq('中'), sq('文'), sq('，'), sq('《'), sq('》')],
        )
    }

    fn params(rows: u32, cols: u32) -> GridParams {
        GridParams {
            page: PageTemplate {
                width: 100.0,
                height: 100.0,
                left: 0.0,
                right: 0.0,
                top: 0.0,
                bottom: 0.0,
                rotation: 0.0,
            },
            rows,
            cols,
            row_gap: 0.0,
            col_gap: 0.0,
            font_size: 100.0,
        }
    }

    #[test]
    fn one_char_per_cell() {
        let (art, lines) = layout_grid("中文", &params(2, 2), &font()).unwrap();
        assert_eq!(art.pages.len(), 1);
        assert_eq!(art.pages[0].strokes.len(), 2);
        assert_eq!(lines[0].count, 2);
    }

    #[test]
    fn missing_glyph_draws_placeholder_box() {
        let (art, _) = layout_grid("中Z", &params(1, 2), &font()).unwrap();
        // 中 + Z 的占位框
        assert_eq!(art.pages[0].strokes.len(), 2);
        assert!(art.pages[0]
            .strokes
            .iter()
            .any(|s| s.closed && s.points.len() == 4));
        assert_eq!(art.missing_glyphs, vec!['Z']);
    }

    #[test]
    fn newline_breaks_row() {
        let (art, lines) = layout_grid("中\n文", &params(2, 2), &font()).unwrap();
        assert_eq!(art.pages[0].strokes.len(), 2);
        // 行 0 消费「中」+「\n」共 2 字符（与原实现一致），行 1 消费「文」
        assert_eq!(lines[0].count, 2);
        assert_eq!(lines[1].count, 1);
    }

    #[test]
    fn overflow_paginates() {
        let (art, _) = layout_grid("中文中文中", &params(2, 2), &font()).unwrap();
        assert_eq!(art.pages.len(), 2);
    }

    #[test]
    fn tail_punct_hangs_outside() {
        // 2 列：中 文 ， → 「，」悬挂到第 2 列右侧
        let (art, _) = layout_grid("中文，", &params(1, 2), &font()).unwrap();
        assert_eq!(art.pages[0].strokes.len(), 3);
        let max_x = art.pages[0]
            .strokes
            .iter()
            .flat_map(|s| &s.points)
            .map(|p| p.x)
            .fold(0.0f64, f64::max);
        assert!(max_x > 100.0, "悬挂标点应超出内容区右边界");
    }
}
