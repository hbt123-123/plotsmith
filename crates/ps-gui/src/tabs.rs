//! 十一个处理标签页的界面渲染（参数状态与作业构造已迁入 `ps-app::project`）。
//!
//! 本文件只保留 egui 控件绘制；数据模型 [`TabState`]（即 `ProjectTabState`）、
//! [`Tab`]（即 `TabId`）与 [`Job`] 均来自 `ps-app`。

use eframe::egui;
use ps_app::{IndentKind, TextItem};
use ps_core::{Align, PageTemplate};

pub use ps_app::{Job, ProjectTabState as TabState, TabId as Tab};

// ---------------------------------------------------------------------------
// 界面
// ---------------------------------------------------------------------------

fn align_ui(ui: &mut egui::Ui, align: &mut Align) {
    ui.horizontal(|ui| {
        ui.label("对齐");
        ui.selectable_value(align, Align::Left, "左");
        ui.selectable_value(align, Align::Center, "中");
        ui.selectable_value(align, Align::Right, "右");
        ui.selectable_value(align, Align::Disperse, "分散");
    });
}

/// 字间距滑块与说明：明确 0~最小安全字距区间按安全字距生效，避免误判为无效。
pub(crate) const SPACING_HINT: &str = "实际字距 = max(设定值, 最小安全字距)。默认页/95% 字号下最小安全字距约 1.26mm（约为字高的 13%）：设定 0~1.26mm 均按安全字距生效，需要更大字距请设 >1.26mm；负值不允许。";

fn spacing_ui(ui: &mut egui::Ui, value: &mut f32) {
    ui.add(egui::Slider::new(value, 0.0..=8.0).text("字间距 mm"))
        .on_hover_text(SPACING_HINT);
    ui.add(
        egui::Label::new(
            egui::RichText::new(
                "提示：默认页/95% 字号约 1.26mm 以下按最小安全字距生效；需更大字距请设 >1.26mm（负值不允许）",
            )
            .small()
            .color(crate::MUTED),
        )
        .wrap(),
    );
}

fn text_input(ui: &mut egui::Ui, text: &mut String) {
    ui.add(
        egui::TextEdit::multiline(text)
            .desired_rows(6)
            .desired_width(f32::INFINITY)
            .hint_text("输入要书写的文字"),
    );
}

/// 绘制当前标签页的参数控件；返回本次是否通过「加载」按钮替换了文件数据。
///
/// `font_names` 为已加载字库显示名列表，`global_font` 为当前全局字库名（用于「继承全局」提示）。
pub fn params_ui(
    tab: Tab,
    s: &mut TabState,
    ui: &mut egui::Ui,
    font_names: &[String],
    global_font: &str,
) -> bool {
    let mut file_loaded = false;
    match tab {
        Tab::Note | Tab::Font => {
            text_input(ui, &mut s.text);
            ui.add(egui::Slider::new(&mut s.font_size, 10.0..=150.0).text("字号 %"));
            ui.add(egui::Slider::new(&mut s.line_height, 0.2..=4.0).text("行高倍率"));
            spacing_ui(ui, &mut s.spacing);
            align_ui(ui, &mut s.align);
            ui.add(egui::Slider::new(&mut s.first_indent, 0.0..=40.0).text("首行缩进 mm"));
            ui.add(egui::Slider::new(&mut s.hang_indent, 0.0..=40.0).text("悬挂缩进 mm"));
        }
        Tab::Grid => {
            text_input(ui, &mut s.text);
            ui.horizontal(|ui| {
                ui.label("行×列");
                ui.add(
                    egui::DragValue::new(&mut s.grid_rows)
                        .speed(1.0)
                        .range(1.0..=100.0),
                );
                ui.label("×");
                ui.add(
                    egui::DragValue::new(&mut s.grid_cols)
                        .speed(1.0)
                        .range(1.0..=100.0),
                );
            });
            ui.add(egui::Slider::new(&mut s.grid_row_gap, 0.0..=20.0).text("行间隔 mm"));
            ui.add(egui::Slider::new(&mut s.grid_col_gap, 0.0..=20.0).text("列间隔 mm"));
            ui.add(egui::Slider::new(&mut s.grid_font_size, 20.0..=150.0).text("字号 %"));
        }
        Tab::Table => {
            file_loaded |= file_ui(
                Tab::Table,
                s,
                ui,
                "表格文档（docx / xlsx / xlsm / tsv / csv / md）",
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "仅抽取红字表格/红字段落（DOCX 精确 FF0000、XLSX 纯红）；Markdown 管道表格/CSV/TSV 按列解析，合并单元格自动识别。",
                    )
                    .small()
                    .weak(),
                )
                .wrap(),
            );
            ui.checkbox(&mut s.table_draw_grid, "绘制表格线");
            ui.add(egui::Slider::new(&mut s.table_cell_gap, 0.0..=10.0).text("单元格间距 mm"));
            ui.add(egui::Slider::new(&mut s.table_font_size, 20.0..=150.0).text("字号 %"));
            ui.add(egui::Slider::new(&mut s.table_line_height, 0.5..=3.0).text("行高倍率"));
            align_ui(ui, &mut s.table_align);
        }
        Tab::Template => template_ui(s, ui, font_names, global_font),
        Tab::Edge => {
            file_loaded |= file_ui(tab, s, ui, "图像文件（png/jpg/bmp/gif/tif/webp）");
            ui.add(egui::Slider::new(&mut s.edge.threshold, 0.0..=1.0).text("二值化阈值"));
            ui.add(egui::Slider::new(&mut s.edge.denoise, 0..=200).text("去杂点 px²"));
            ui.checkbox(&mut s.edge.thin, "先细化再描边");
            if s.edge.thin {
                ui.add(egui::Slider::new(&mut s.edge.thin_threshold, 0..=255).text("细化灰度阈值"));
            }
            ui.add(egui::Slider::new(&mut s.max_size, 256..=8000).text("最长边 px"));
        }
        Tab::Thinning => {
            file_loaded |= file_ui(tab, s, ui, "图像文件（png/jpg/bmp/gif/tif/webp）");
            ui.add(egui::Slider::new(&mut s.thinning.smooth, 0.0..=10.0).text("平滑次数"));
            ui.add(egui::Slider::new(&mut s.thinning.simplify, 0.0..=2.0).text("简化容差 px"));
            ui.add(egui::Slider::new(&mut s.thinning.gray_threshold, 0..=255).text("灰度阈值"));
            ui.add(egui::Slider::new(&mut s.max_size, 256..=8000).text("最长边 px"));
        }
        Tab::Squiggle => {
            file_loaded |= file_ui(tab, s, ui, "图像文件（png/jpg/bmp/gif/tif/webp）");
            ui.add(egui::Slider::new(&mut s.squiggle.lines_per_mm, 0.1..=10.0).text("每毫米行数"));
            ui.add(egui::Slider::new(&mut s.squiggle.strength, 0.0..=20.0).text("弯曲强度 px"));
            ui.add(egui::Slider::new(&mut s.squiggle.detail, 0.5..=8.0).text("水平细节 px"));
            ui.add(egui::Slider::new(&mut s.squiggle.smooth, 1.0..=300.0).text("亮度平滑 px"));
            ui.add(egui::Slider::new(&mut s.squiggle.brightness_min, 0..=255).text("亮度下限"));
            ui.add(egui::Slider::new(&mut s.squiggle.brightness_max, 0..=255).text("亮度上限"));
            ui.add(egui::Slider::new(&mut s.max_size, 256..=8000).text("最长边 px"));
        }
        Tab::Lines => {
            file_loaded |= file_ui(tab, s, ui, "图像文件（png/jpg/bmp/gif/tif/webp）");
            // 扫描行距 = PX_PER_MM / tool_size；tool_size 即每毫米扫描线数
            ui.add(egui::Slider::new(&mut s.lines.tool_size, 0.1..=10.0).text("每毫米行数"));
            ui.add(egui::Slider::new(&mut s.lines.gray_threshold, 0..=255).text("灰度阈值"));
            ui.horizontal(|ui| {
                ui.label("扫描方向");
                ui.selectable_value(
                    &mut s.lines.scan_mode,
                    ps_core::ScanMode::Horizontal,
                    "水平",
                );
                ui.selectable_value(&mut s.lines.scan_mode, ps_core::ScanMode::Vertical, "垂直");
                ui.selectable_value(&mut s.lines.scan_mode, ps_core::ScanMode::Contour, "轮廓");
            });
            ui.add(egui::Slider::new(&mut s.max_size, 256..=8000).text("最长边 px"));
        }
        Tab::Svg | Tab::Dxf => {
            let accept = if tab == Tab::Svg {
                "SVG 文件（.svg）"
            } else {
                "DXF 文件（.dxf）"
            };
            file_loaded |= file_ui(tab, s, ui, accept);
            ui.add(egui::Slider::new(&mut s.simplify, 0.0..=2.0).text("简化容差 mm"));
            // 曲线拟合（curve_fit）尚未在矢量引擎中实现：隐藏开关避免误导，
            // 参数字段保留，待引擎支持后再恢复控件。
        }
    }
    file_loaded
}

/// 文件输入控件；返回本次是否成功加载（替换）了文件数据。
///
/// 按当前内容类型校验扩展名；错误提示保存在 `file_error` 中跨帧显示。
fn file_ui(tab: Tab, s: &mut TabState, ui: &mut egui::Ui, accept: &str) -> bool {
    let mut loaded = false;
    ui.add(egui::Label::new(egui::RichText::new(accept).small().weak()).wrap());
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut s.file_path)
                .desired_width(200.0)
                .hint_text("文件路径"),
        );
        if ui.button("加载").clicked() {
            let path = s.file_path.trim().to_string();
            if path.is_empty() {
                s.file_error = Some("请先输入文件路径".into());
            } else {
                if s.load_file_for(tab, &path).is_ok() {
                    loaded = true;
                }
            }
        }
    });
    ui.add(egui::Label::new(egui::RichText::new("或将文件拖入窗口").small().weak()).wrap());
    if let Some(name) = &s.file_name {
        let size = s.file_data.as_ref().map(|d| d.len()).unwrap_or(0);
        ui.add(
            egui::Label::new(egui::RichText::new(format!("已加载：{name}（{size} 字节）")).small())
                .wrap(),
        );
    }
    if let Some(err) = &s.file_error {
        ui.add(egui::Label::new(egui::RichText::new(err).small().color(crate::DANGER)).wrap());
    }
    loaded
}

fn template_ui(s: &mut TabState, ui: &mut egui::Ui, font_names: &[String], global_font: &str) {
    ui.horizontal(|ui| {
        ui.label("纸张");
        if ui.button("A4").clicked() {
            set_page(&mut s.template.page, 210.0, 297.0);
        }
        if ui.button("A5").clicked() {
            set_page(&mut s.template.page, 148.0, 210.0);
        }
        if ui.button("16开").clicked() {
            set_page(&mut s.template.page, 184.0, 260.0);
        }
        if ui.button("32开").clicked() {
            set_page(&mut s.template.page, 130.0, 184.0);
        }
    });
    ui.checkbox(&mut s.template.vertical, "纵向");
    ui.add(egui::Slider::new(&mut s.template.background_alpha, 0.0..=1.0).text("背景透明度"));
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("文本框").strong());
        if ui.button("＋ 添加").clicked() {
            s.template.items.push(TextItem {
                y: 10.0 + s.template.items.len() as f64 * 45.0,
                ..Default::default()
            });
            s.tpl_sel = s.template.items.len() - 1;
        }
        if ui.button("－ 删除").clicked() && !s.template.items.is_empty() {
            let i = s.tpl_sel.min(s.template.items.len() - 1);
            s.template.items.remove(i);
            s.tpl_sel = s.tpl_sel.min(s.template.items.len().saturating_sub(1));
        }
    });
    if s.template.items.is_empty() {
        ui.label(egui::RichText::new("暂无文本框，点击「＋ 添加」").weak());
        return;
    }
    egui::ComboBox::from_id_salt("tpl_item")
        .selected_text(format!("文本框 {}", s.tpl_sel + 1))
        .show_ui(ui, |ui| {
            for i in 0..s.template.items.len() {
                let preview: String = s.template.items[i].text.chars().take(8).collect();
                ui.selectable_value(&mut s.tpl_sel, i, format!("#{} {preview}", i + 1));
            }
        });
    let sel = s.tpl_sel.min(s.template.items.len() - 1);
    let item = &mut s.template.items[sel];
    ui.add(
        egui::TextEdit::multiline(&mut item.text)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text("文本框内容"),
    );
    ui.horizontal(|ui| {
        ui.label("字体");
        let inherit_label = if global_font.is_empty() {
            "继承全局（未选择字库）".to_string()
        } else {
            format!("继承全局（{global_font}）")
        };
        let selected_text = item
            .font
            .clone()
            .filter(|f| !f.trim().is_empty())
            .unwrap_or_else(|| inherit_label.clone());
        egui::ComboBox::from_id_salt("tpl_item_font")
            .selected_text(selected_text)
            .width(190.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_value(&mut item.font, None, inherit_label)
                    .clicked()
                {
                    item.font = None;
                }
                for name in font_names {
                    ui.selectable_value(&mut item.font, Some(name.clone()), name);
                }
            })
            .response
            .on_hover_text(
                "为空时继承全局字库（项目保存的 selected_font），也可为此文本框单独指定字库",
            );
    });
    ui.horizontal(|ui| {
        ui.label("位置");
        ui.add(
            egui::DragValue::new(&mut item.x)
                .speed(1.0)
                .suffix(" mm")
                .prefix("x "),
        );
        ui.add(
            egui::DragValue::new(&mut item.y)
                .speed(1.0)
                .suffix(" mm")
                .prefix("y "),
        );
    });
    ui.horizontal(|ui| {
        ui.label("尺寸");
        ui.add(
            egui::DragValue::new(&mut item.w)
                .speed(1.0)
                .range(1.0..=1000.0)
                .suffix(" mm")
                .prefix("宽 "),
        );
        ui.add(
            egui::DragValue::new(&mut item.h)
                .speed(1.0)
                .range(1.0..=1000.0)
                .suffix(" mm")
                .prefix("高 "),
        );
    });
    ui.add(egui::Slider::new(&mut item.font_size, 10.0..=150.0).text("字号 %"));
    spacing_ui(ui, &mut item.letter_spacing);
    ui.add(egui::Slider::new(&mut item.line_height, 0.2..=4.0).text("行高"));
    align_ui(ui, &mut item.align);
    ui.horizontal(|ui| {
        ui.label("缩进");
        ui.selectable_value(&mut item.indent.kind, IndentKind::None, "无");
        ui.selectable_value(&mut item.indent.kind, IndentKind::FirstLine, "首行");
        ui.selectable_value(&mut item.indent.kind, IndentKind::Hanging, "悬挂");
    });
    if item.indent.kind != IndentKind::None {
        ui.add(egui::Slider::new(&mut item.indent.value, 0.0..=40.0).text("缩进量 mm"));
    }
    ui.horizontal(|ui| {
        ui.label("左右边距");
        ui.add(
            egui::DragValue::new(&mut item.indent.left)
                .speed(0.5)
                .suffix(" mm")
                .prefix("左 "),
        );
        ui.add(
            egui::DragValue::new(&mut item.indent.right)
                .speed(0.5)
                .suffix(" mm")
                .prefix("右 "),
        );
    });
}

fn set_page(p: &mut PageTemplate, w: f64, h: f64) {
    p.width = w;
    p.height = h;
}
