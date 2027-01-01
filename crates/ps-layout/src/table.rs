//! 表格排版（ExcelTab / DOCX/XLSX 表格 → 页面）。
//!
//! 单元格内复用文字排版引擎；按行高累计自动分页；可选绘制表格线。
//! 支持合并单元格（同一合并区域只画外框、文字在区域内居中/对齐）、单元格内边距、
//! DOCX 正文红字段落（排在表格前）。

use ps_core::{
    Align, Artwork, Error, Page, PageTemplate, Point, Result, Size, Stroke, TableParams, TextParams,
};
use ps_font::Gfont;

use crate::text::{layout_text_with_policy, rows_for_page, FallbackPolicy};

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

/// 按「未转义的竖线」拆列：单元格内的 `\|` 表示字面竖线。
///
/// 行首/行尾的分隔竖线会产生空单元，这里一并去掉（GFM 的 `| a | b |` 与 `a | b` 等价）。
fn split_markdown_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            // 转义竖线：不能当作分隔符，还原为字面 `|`
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '|' => {
                cells.push(cur.trim().to_string());
                cur.clear();
            }
            other => cur.push(other),
        }
    }
    cells.push(cur.trim().to_string());
    if t.starts_with('|') && cells.len() > 1 && cells.first().is_some_and(|c| c.is_empty()) {
        cells.remove(0);
    }
    if t.ends_with('|') && cells.len() > 1 && cells.last().is_some_and(|c| c.is_empty()) {
        cells.pop();
    }
    cells
}

/// 是否为 Markdown 表格分隔行（如 `| --- | :---: |`，也接受紧凑写法 `|-|-|`）。
fn is_markdown_separator(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('-') {
        return false;
    }
    // 分隔行必须含竖线（GFM 管道表格的分隔行都带 `|`），避免把 `---` 水平线
    // 或纯文本下划线误判为分隔行，导致整个文件按 Markdown 表格拆列
    if !t.contains('|') {
        return false;
    }
    let cells = split_markdown_row(t);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let c = cell.trim();
            // GFM 只要求每个分隔单元至少一个 `-`（`:-:`、`--` 都合法）
            let core = c.trim_matches(':');
            !core.is_empty() && core.chars().all(|ch| ch == '-')
        })
}

/// 文本是否像 Markdown 管道表格：至少两行含竖线，且存在分隔行。
///
/// 供命令行按内容自动选择表格模式（`.md` 里没有表格时仍按文字排版）。
pub fn looks_like_markdown_table(text: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let pipe_rows = lines.iter().filter(|l| l.contains('|')).count();
    pipe_rows >= 2 && lines.iter().any(|l| is_markdown_separator(l))
}

/// 简单 CSV 行拆分：支持 `"..."` 包裹与 `""` 转义。
fn split_csv_row(line: &str) -> Vec<String> {
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                cells.push(cur.trim().to_string());
                cur.clear();
            }
            other => cur.push(other),
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

impl TableData {
    /// 从文本解析表格（自动识别 Markdown 管道表格、TSV、CSV；纯文本按每行一列）。
    ///
    /// - Markdown：`| a | b |` + `| --- | --- |`（或 `|-|-|`）分隔行，去掉分隔行与首尾竖线，
    ///   单元格内的 `\|` 视为字面竖线；混合文档只取含竖线的行，正文段落不参与拆列；
    /// - TSV：按制表符分列；
    /// - CSV：按逗号分列（支持双引号包裹与 `""` 转义）；
    /// - 其它文本：默认**每行一列**（保持 0.1.10 之前的既有行为），
    ///   需要按空白分列时用 [`Self::from_delimited_with`] 显式开启。
    pub fn from_delimited(text: &str) -> Self {
        Self::from_delimited_with(text, false)
    }

    /// 与 [`Self::from_delimited`] 相同，但可显式开启「纯文本按空白分列」。
    pub fn from_delimited_with(text: &str, split_whitespace: bool) -> Self {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let has_pipe = |l: &&str| l.contains('|');
        let markdown_sep = lines.iter().any(|l| is_markdown_separator(l));
        let all_pipe = !lines.is_empty() && lines.iter().all(has_pipe);
        let rows: Vec<Vec<String>> = if markdown_sep || all_pipe {
            // 只把含竖线的行当作表格行：Markdown 文档里表格之外的正文段落
            // 不应被塞成一列表格行（否则列宽按列数均分会把正文压成窄条）
            lines
                .iter()
                .filter(|l| has_pipe(l) && !is_markdown_separator(l))
                .map(|l| split_markdown_row(l))
                .collect()
        } else if lines.iter().any(|l| l.contains('\t')) {
            lines
                .iter()
                .map(|l| l.split('\t').map(|c| c.trim().to_string()).collect())
                .collect()
        } else if lines.iter().any(|l| l.contains(',')) {
            lines.iter().map(|l| split_csv_row(l)).collect()
        } else if split_whitespace {
            lines
                .iter()
                .map(|l| {
                    if l.split_whitespace().count() > 1 {
                        l.split_whitespace().map(str::to_string).collect()
                    } else {
                        vec![l.to_string()]
                    }
                })
                .collect()
        } else {
            lines.iter().map(|l| vec![l.to_string()]).collect()
        };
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
        // 段落按整页内容区排版：先算出实际占用高度，再决定是否需要换页。
        // 这样长段落不会被截断，中途开始时也不会按整页高度越过内容区。
        let sub = PageTemplate {
            width: content.width,
            height: content.height,
            left: 0.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
            rotation: 0.0,
        };
        let tp = TextParams {
            page: sub,
            font_size: params.font_size,
            line_height: f64::from(params.line_height).max(0.1) as f32,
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
        let rows = rows_for_page(&tp.page, &tp).max(1);
        let line_h = content.height / rows as f64;
        let para_pages = art.pages.len().max(1);
        let last_max_y = art
            .pages
            .last()
            .map(|p| {
                p.strokes
                    .iter()
                    .flat_map(|s| s.points.iter())
                    .map(|q| q.y)
                    .fold(0.0f64, f64::max)
            })
            .unwrap_or(0.0);
        let para_height =
            (para_pages - 1) as f64 * content.height + (last_max_y + line_h * 0.5).max(line_h);
        if page_has_content && y + para_height > bottom_limit {
            push_page(&mut pages, &mut strokes);
            y = template.top;
        }
        for (pi, p) in art.pages.iter().enumerate() {
            let mut sub_max_y: f64 = 0.0;
            for s in &p.strokes {
                for pt in &s.points {
                    sub_max_y = sub_max_y.max(pt.y);
                }
                let pts = s
                    .points
                    .iter()
                    .map(|pt| Point::new(pt.x + template.left, pt.y + y))
                    .collect();
                strokes.push(Stroke::new(pts, s.closed));
            }
            page_has_content = true;
            if pi + 1 < para_pages {
                // 段落跨页：换页继续，不能只保留第一页
                push_page(&mut pages, &mut strokes);
                y = template.top;
            } else {
                y += (sub_max_y + line_h * 0.5).max(line_h);
            }
        }
    }

    // 2) 表格主体
    for ri in 0..row_count {
        let h = row_h[ri];
        // 合并单元格必须整体放在同一页：按锚点行上最高的合并区判断分页，
        // 否则跨页时会画到内容区/纸面之外，且下一页的 covered 行不会续画。
        let mut row_need = h;
        for ci in 0..cols {
            if covered[ri][ci] {
                continue;
            }
            let (dr, _) = spans[ri][ci];
            if dr > 0 {
                row_need = row_need.max(row_h[ri..=ri + dr].iter().sum::<f64>());
            }
        }
        if page_has_content && y + row_need > bottom_limit {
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
                // 内容过宽时按字数估算缩小字号，避免自动换行后被单元高度裁掉。
                // 单字尺寸应取单元格内的实际排版行高，而不是整个内高：
                // 高窄合并单元格若把内高当字宽，会被误判为超宽并压到最小字号。
                let char_count = text.chars().filter(|c| !c.is_whitespace()).count().max(1) as f64;
                let mut cell_font_size = f64::from(params.font_size).max(1.0);
                let inner_rows = (inner_h / crate::text::NOMINAL_ROW_MM).floor().max(1.0);
                let inner_line_h = inner_h / inner_rows;
                let est_w = char_count * inner_line_h * (cell_font_size / 100.0) * 0.95;
                if est_w > inner_w {
                    cell_font_size =
                        (inner_w / (char_count * inner_line_h * 0.95) * 100.0).max(10.0);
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
            split_whitespace: false,
            font_size: 90.0,
            line_height: 1.0,
            align: Align::Left,
        }
    }

    #[test]
    fn looks_like_markdown_table_detects_only_real_tables() {
        assert!(looks_like_markdown_table(
            "前言\n\n| a | b |\n| --- | --- |\n| 1 | 2 |"
        ));
        assert!(!looks_like_markdown_table(
            "# 标题\n\n普通文字 a|b\n\n---\n"
        ));
        assert!(!looks_like_markdown_table("只有一行 | 竖线"));
    }

    #[test]
    fn markdown_table_parses_columns_and_skips_separator() {
        let md = "| 姓名 | 分数 |\n| --- | :---: |\n| 张三 | 95 |";
        let data = TableData::from_delimited(md);
        assert_eq!(
            data.rows,
            vec![
                vec!["姓名".to_string(), "分数".to_string()],
                vec!["张三".to_string(), "95".to_string()]
            ]
        );
    }

    #[test]
    fn dash_underline_does_not_force_markdown_mode() {
        // 纯文本中的 `---` 水平线/下划线不是 Markdown 表格分隔行，
        // 不应把整个文件拖入“按竖线拆列”模式（否则列全部丢失）
        let txt = "姓名 分数\n张三 95\n----\n备注 说明";
        let data = TableData::from_delimited(txt);
        // 默认不按空白分列：每行一列，与 0.1.10 之前的行为一致
        assert_eq!(
            data.rows,
            vec![
                vec!["姓名 分数".to_string()],
                vec!["张三 95".to_string()],
                vec!["----".to_string()],
                vec!["备注 说明".to_string()],
            ]
        );
        // 无竖线的分隔行 `--- ---` 同样不触发 Markdown 模式
        let txt2 = "a b\n--- ---\n1 2";
        let data2 = TableData::from_delimited(txt2);
        assert_eq!(data2.cols(), 1);
        assert_eq!(data2.rows[1], vec!["--- ---".to_string()]);
    }

    #[test]
    fn whitespace_split_is_opt_in() {
        let txt = "姓名 分数\n张三 95";
        // 默认保持既有行为：整行一列
        let def = TableData::from_delimited(txt);
        assert_eq!(def.cols(), 1);
        assert_eq!(def.rows[0], vec!["姓名 分数".to_string()]);
        // 显式开启后才按空白分列
        let split = TableData::from_delimited_with(txt, true);
        assert_eq!(split.rows[0], vec!["姓名".to_string(), "分数".to_string()]);
        assert_eq!(split.rows[1], vec!["张三".to_string(), "95".to_string()]);
    }

    #[test]
    fn markdown_escaped_pipe_stays_in_cell() {
        let md = "| 表达式 | 说明 |\n| --- | --- |\n| a \\| b | 按位或 |";
        let data = TableData::from_delimited(md);
        assert_eq!(data.cols(), 2);
        assert_eq!(
            data.rows[1],
            vec!["a | b".to_string(), "按位或".to_string()]
        );
    }

    #[test]
    fn markdown_compact_separator_is_skipped() {
        // 紧凑写法 `|-|-|`、`|:-|--:|` 都是合法 GFM 分隔行，不能当数据行画出
        let md = "| 姓名 | 分数 |\n|-|-|\n| 张三 | 95 |";
        let data = TableData::from_delimited(md);
        assert_eq!(
            data.rows,
            vec![
                vec!["姓名".to_string(), "分数".to_string()],
                vec!["张三".to_string(), "95".to_string()]
            ]
        );
        let md2 = "| a | b |\n|:-|--:|\n| 1 | 2 |";
        let data2 = TableData::from_delimited(md2);
        assert_eq!(data2.rows.len(), 2);
        assert_eq!(data2.rows[1], vec!["1".to_string(), "2".to_string()]);
    }

    #[test]
    fn markdown_mixed_document_keeps_only_table_rows() {
        // 表格之外的正文段落不应变成单列的行/挤占列宽
        let md = "下面是一张表：\n\n| 姓名 | 分数 |\n| --- | --- |\n| 张三 | 95 |\n\n以上。";
        let data = TableData::from_delimited(md);
        assert_eq!(
            data.rows,
            vec![
                vec!["姓名".to_string(), "分数".to_string()],
                vec!["张三".to_string(), "95".to_string()]
            ]
        );
    }

    #[test]
    fn csv_quotes_and_commas() {
        let csv = "姓名,备注\n张三,\"甲,乙\"";
        let data = TableData::from_delimited(csv);
        assert_eq!(data.rows[1], vec!["张三".to_string(), "甲,乙".to_string()]);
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

    #[test]
    fn long_paragraph_wraps_all_lines_instead_of_truncating() {
        let mut p = params();
        p.page.width = 4.0;
        p.page.height = 10.0;
        p.draw_grid = false;
        let data = TableData {
            paragraphs: vec!["甲乙甲乙甲乙甲乙".into()],
            ..Default::default()
        };
        let art = layout_table(&data, &p, &font()).unwrap();
        assert!(art.pages.len() >= 2, "长段落应跨页排下");
        assert_eq!(art.stroke_count(), 8, "8 个字必须全部排下，不能只画首行");
    }

    #[test]
    fn vertical_merge_is_moved_to_next_page_when_crossing_bottom() {
        let mut p = params();
        p.page.width = 40.0;
        p.page.height = 25.0; // 内容区 25mm，仅容 2 个 10mm 行
        let data = TableData {
            rows: vec![vec!["".into()]; 4],
            row_heights: Some(vec![10.0; 4]),
            merges: vec![(2, 0, 3, 0)],
            ..Default::default()
        };
        let art = layout_table(&data, &p, &font()).unwrap();
        assert_eq!(art.pages.len(), 2, "合并区整体应移到下一页");
        let page2 = &art.pages[1];
        assert_eq!(page2.strokes.len(), 1, "第 2 页应只有合并区外框");
        let ys: Vec<f64> = page2.strokes[0].points.iter().map(|q| q.y).collect();
        let (min_y, max_y) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        assert!(max_y <= 25.0 + 1e-6, "合并区不得越出内容区: {max_y}");
        assert!((max_y - min_y - 20.0).abs() < 0.01, "合并区高度应为 2 行");
    }

    #[test]
    fn tall_narrow_merged_cell_keeps_readable_font_size() {
        let mut p = params();
        p.page.width = 40.0;
        p.page.height = 80.0;
        let data = TableData {
            rows: vec![vec!["甲乙".into()], vec!["".into()]],
            col_widths: Some(vec![12.0]),
            row_heights: Some(vec![30.0, 30.0]),
            merges: vec![(0, 0, 1, 0)],
            ..Default::default()
        };
        let art = layout_table(&data, &p, &font()).unwrap();
        let page = &art.pages[0];
        let glyphs: Vec<&Stroke> = page
            .strokes
            .iter()
            .filter(|s| {
                let max_x = s
                    .points
                    .iter()
                    .map(|q| q.x)
                    .fold(f64::NEG_INFINITY, f64::max);
                let min_x = s.points.iter().map(|q| q.x).fold(f64::INFINITY, f64::min);
                max_x - min_x < 10.0
            })
            .collect();
        assert_eq!(glyphs.len(), 2, "应排出 2 个字");
        for g in glyphs {
            let max_x = g
                .points
                .iter()
                .map(|q| q.x)
                .fold(f64::NEG_INFINITY, f64::max);
            let min_x = g.points.iter().map(|q| q.x).fold(f64::INFINITY, f64::min);
            assert!(
                max_x - min_x > 0.3,
                "高窄合并单元格不应把字号压到最小: 字宽 {}",
                max_x - min_x
            );
        }
    }
}
