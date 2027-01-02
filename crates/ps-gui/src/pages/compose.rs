//! 「排版」页：内容类型列表（二级导航）+ 参数表单 + 缩略预览。
//!
//! 参数控件来自 [`crate::tabs::params_ui`]（纯 egui 绘制），数据模型在 `ps-app`；
//! 本页只负责组织版面与触发「应用并预览」。

use eframe::egui;

use crate::canvas;
use crate::nav::Page;
use crate::pages::{card, tab_uses_font, TAB_GROUPS};
use crate::tabs::{self, Tab};
use crate::{PlotSmithApp, ACCENT, DANGER, MUTED, WARN};

impl PlotSmithApp {
    /// 排版页：左=内容类型，右=缩略预览，中=参数表单。
    ///
    /// 右栏限制在可用宽度的约 32% 内（默认约 27%，可拖拽），左栏 132~200pt 可拖拽，
    /// 保证 1280 逻辑宽度（2560×1600@200%）下中栏仍有足够空间显示标题与页面设置。
    pub(crate) fn compose_page(&mut self, ui: &mut egui::Ui) {
        let avail_w = ui.available_width();
        let max_right = (avail_w * 0.32).clamp(240.0, 420.0);
        let default_right = (avail_w * 0.27).clamp(240.0, 330.0).min(max_right);
        egui::SidePanel::right("compose_preview")
            .resizable(true)
            .default_width(default_right)
            .width_range(240.0..=max_right)
            .show_inside(ui, |ui| self.compose_preview_panel(ui));
        egui::SidePanel::left("compose_types")
            .resizable(true)
            .default_width(156.0)
            .width_range(132.0..=200.0)
            .show_inside(ui, |ui| self.compose_type_list(ui));
        self.compose_form(ui);
    }

    /// 二级导航：按类别列出十一个内容类型。
    fn compose_type_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label(egui::RichText::new("内容类型").strong().size(14.0));
        ui.add_space(4.0);
        let has_fonts = !self.app.fonts.fonts.is_empty();
        let loading_fonts = self.font_scan_rx.is_some();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (group, tabs) in TAB_GROUPS {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(group).small().color(MUTED));
                    for &tab in tabs {
                        let selected = self.tab == tab;
                        let available = !tab_uses_font(tab) || has_fonts || loading_fonts;
                        let text = egui::RichText::new(if available {
                            tab.label().to_string()
                        } else {
                            format!("{}（需字库）", tab.label())
                        })
                        .size(13.0);
                        let text = if selected {
                            text.strong().color(egui::Color32::WHITE)
                        } else if available {
                            text.color(crate::TEXT)
                        } else {
                            text.color(MUTED)
                        };
                        let resp = ui
                            .add_enabled_ui(available, |ui| {
                                ui.add_sized(
                                    [ui.available_width(), 26.0],
                                    egui::Button::new(text)
                                        .fill(if selected {
                                            egui::Color32::from_rgb(52, 68, 156)
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        })
                                        .stroke(if selected {
                                            egui::Stroke::new(1.0_f32, ACCENT)
                                        } else {
                                            egui::Stroke::NONE
                                        }),
                                )
                            })
                            .inner;
                        let resp = if available {
                            resp.on_hover_text(tab.hint())
                        } else {
                            resp.on_disabled_hover_text(
                                "需要先在「字库」卡片或设置页加载 .gfont 字库",
                            )
                        };
                        if resp.clicked() && !selected {
                            self.switch_tab(tab);
                        }
                    }
                }
            });
    }

    /// 切换内容类型：清掉不适用于新类型的已加载文件与错误提示，再重新提交预览。
    fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        if tab.needs_file() {
            let stale = match self.tabs.file_name.as_deref() {
                Some(name) => !tab.accepts_file_name(name),
                None => self.tabs.file_data.is_some(),
            };
            if stale {
                self.tabs.clear_file();
            }
        }
        self.tabs.file_error = None;
        self.last_file_sig = None;
        self.page = Page::Compose;
        self.refresh_preview();
    }

    /// 参数表单：输入与参数、字库（按需）、页面设置，顶部为操作行。
    fn compose_form(&mut self, ui: &mut egui::Ui) {
        let tab = self.tab;
        ui.add_space(6.0);
        // 先放右侧按钮，再把剩余宽度全部交给标题/说明（说明过长时省略并悬浮显示全文）
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.preview_pending {
                    ui.spinner();
                }
                let preview_clicked = ui
                    .button("预览画布 →")
                    .on_hover_text("打开预览画布页：缩放、模拟回放与 PNG 导出")
                    .clicked();
                let apply_clicked = ui
                    .add_sized(
                        [104.0, 28.0],
                        egui::Button::new(egui::RichText::new("应用并预览").strong()),
                    )
                    .clicked();
                let hint = tab.hint();
                let remain = ui.available_width().max(0.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(remain, 28.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_max_width(remain);
                        ui.add(
                            egui::Label::new(egui::RichText::new(tab.label()).strong().size(17.0))
                                .truncate(),
                        );
                        ui.add(
                            egui::Label::new(egui::RichText::new(hint).small().color(MUTED))
                                .truncate(),
                        )
                        .on_hover_text(hint);
                    },
                );
                if preview_clicked {
                    self.page = Page::Canvas;
                }
                if apply_clicked {
                    self.refresh_preview();
                }
            });
        });
        ui.separator();

        let mut file_loaded = false;
        let font_names: Vec<String> = self
            .app
            .fonts
            .fonts
            .iter()
            .map(|f| {
                if f.title.is_empty() {
                    f.name.clone()
                } else {
                    f.title.clone()
                }
            })
            .collect();
        let global_font = self
            .app
            .fonts
            .fonts
            .get(self.selected_font)
            .map(|f| f.title.clone())
            .unwrap_or_default();
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("compose_form_scroll")
            .auto_shrink([false, false]);
        // 页面切换进入排版页时滚动复位到顶部（跨页返回不保留旧滚动位置）
        if std::mem::take(&mut self.compose_scroll_reset) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            card(ui, "输入与参数", |ui| {
                file_loaded = tabs::params_ui(tab, &mut self.tabs, ui, &font_names, &global_font);
            });
            if tab_uses_font(tab) {
                ui.add_space(8.0);
                self.font_card(ui);
            }
            ui.add_space(8.0);
            self.page_setup_card(ui);
            ui.add_space(8.0);
        });
        if file_loaded {
            // 同名同内容长度也可能被替换：强制重算指纹并刷新预览
            self.refresh_asset_fp();
            self.refresh_preview();
        }
    }

    /// 字库卡片：当前字库、字库目录、回退开关。
    fn font_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "字库", |ui| {
            self.select_font_from_combo(ui);
            ui.horizontal(|ui| {
                let loading = self.font_scan_rx.is_some();
                if ui
                    .add_enabled(!loading, egui::Button::new("字库目录…").small())
                    .on_hover_text(
                        "选择包含 .gfont 文件的 gcodeFonts 目录（会记住路径，下次启动自动加载）",
                    )
                    .clicked()
                {
                    self.pick_font_dir();
                }
                if loading {
                    ui.spinner();
                    ui.label(egui::RichText::new("正在加载字库…").small().weak());
                } else if let Some(dir) = &self.font_dir {
                    ui.label(
                        egui::RichText::new(
                            dir.file_name().and_then(|s| s.to_str()).unwrap_or("字库"),
                        )
                        .small()
                        .weak(),
                    )
                    .on_hover_text(dir.display().to_string());
                }
            });
            if self.font_scan_rx.is_none() && self.app.fonts.fonts.is_empty() {
                ui.label(
                    egui::RichText::new("未加载字库：文字类排版需要 .gfont 字库文件")
                        .small()
                        .color(WARN),
                );
                if ui.button("选择 gcodeFonts 目录…").clicked() {
                    self.pick_font_dir();
                }
            }
            ui.checkbox(&mut self.font_fallback, "字库回退（逐字找可用字库）")
                .on_hover_text("当前字库缺字时，逐字在其他已加载字库中查找");
        });
    }

    /// 页面设置卡片：纸张尺寸与四边边距。
    fn page_setup_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "页面设置", |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.horizontal_wrapped(|ui| {
                ui.label("页面 mm");
                ui.add(
                    egui::DragValue::new(&mut self.tabs.page_w)
                        .speed(1.0)
                        .range(20.0..=1000.0),
                );
                ui.label("×");
                ui.add(
                    egui::DragValue::new(&mut self.tabs.page_h)
                        .speed(1.0)
                        .range(20.0..=1000.0),
                );
                for (label, w, h) in [
                    ("A4", 209.0_f32, 296.0_f32),
                    ("A5", 148.0, 210.0),
                    ("16开", 184.0, 260.0),
                    ("32开", 130.0, 184.0),
                ] {
                    if ui.small_button(label).clicked() {
                        self.tabs.page_w = w;
                        self.tabs.page_h = h;
                    }
                }
            });
            egui::Grid::new("page_margins_grid")
                .num_columns(4)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.label("左边距");
                    ui.add_sized(
                        [80.0, 20.0],
                        egui::DragValue::new(&mut self.tabs.margin_left)
                            .range(0.0..=60.0)
                            .suffix(" mm"),
                    );
                    ui.label("右边距");
                    ui.add_sized(
                        [80.0, 20.0],
                        egui::DragValue::new(&mut self.tabs.margin_right)
                            .range(0.0..=60.0)
                            .suffix(" mm"),
                    );
                    ui.end_row();
                    ui.label("上边距");
                    ui.add_sized(
                        [80.0, 20.0],
                        egui::DragValue::new(&mut self.tabs.margin_top)
                            .range(0.0..=60.0)
                            .suffix(" mm"),
                    );
                    ui.label("下边距");
                    ui.add_sized(
                        [80.0, 20.0],
                        egui::DragValue::new(&mut self.tabs.margin_bottom)
                            .range(0.0..=60.0)
                            .suffix(" mm"),
                    );
                    ui.end_row();
                });
            ui.add(
                egui::Label::new(
                    egui::RichText::new("边距单位 mm，随项目保存；画布以虚线显示边距范围。")
                        .small()
                        .weak(),
                )
                .wrap(),
            );
        });
    }

    /// 右侧缩略预览：当前页矢量画布 + 翻页与统计。
    fn compose_preview_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("缩略预览").strong().size(14.0));
            if self.preview_pending {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("适应")
                    .on_hover_text("缩略图适应面板")
                    .clicked()
                {
                    self.mini_canvas.request_fit();
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            if self.page_count > 1 {
                if ui
                    .add_enabled(self.preview_page > 0, egui::Button::new("◀").small())
                    .clicked()
                {
                    self.preview_page -= 1;
                    self.mini_canvas.request_fit();
                }
                if ui
                    .add_enabled(
                        self.preview_page + 1 < self.page_count,
                        egui::Button::new("▶").small(),
                    )
                    .clicked()
                {
                    self.preview_page += 1;
                    self.mini_canvas.request_fit();
                }
                ui.label(
                    egui::RichText::new(format!(
                        "第 {} / {} 页",
                        self.preview_page + 1,
                        self.page_count
                    ))
                    .small(),
                );
            }
            if let Some(art) = &self.artwork {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("{} 笔画", art.stroke_count()))
                            .small()
                            .weak(),
                    )
                    .truncate(),
                );
            }
        });
        if let Some(art) = &self.artwork {
            if !art.missing_glyphs.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "缺字 {} 个：{}（占位框标出）",
                            art.missing_glyphs.len(),
                            art.missing_summary()
                        ))
                        .small()
                        .color(DANGER),
                    )
                    .wrap(),
                )
                .on_hover_text("缺字位置已用占位框标出；可勾选「字库回退」或更换字库补全");
            }
            if !art.fallback_glyphs.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "已从其他字库回退 {} 字：{}",
                            art.fallback_glyphs.len(),
                            art.fallback_summary()
                        ))
                        .small()
                        .color(WARN),
                    )
                    .wrap(),
                );
            }
        }
        ui.separator();

        let Some(art) = self.artwork.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("暂无预览：\n调整参数后点击「应用并预览」").color(MUTED),
                );
            });
            return;
        };
        let page_index = self.preview_page.min(art.pages.len().saturating_sub(1));
        let margins = [
            self.tabs.margin_left,
            self.tabs.margin_right,
            self.tabs.margin_top,
            self.tabs.margin_bottom,
        ];
        let params = canvas::CanvasParams {
            artwork: &art,
            artwork_gen: self.artwork_gen,
            page_index,
            margins,
            profile: &self.app.workspace.profile,
            simulation: None,
            sim_cursor: 0.0,
            sim_mode: false,
        };
        self.mini_canvas.show(ui, &params);
    }

    /// 字库下拉：显示字库名与字形数。
    fn select_font_from_combo(&mut self, ui: &mut egui::Ui) {
        let selected = self
            .app
            .fonts
            .fonts
            .get(self.selected_font)
            .map(|f| format!("{}（{} 字）", f.title, f.glyph_count()))
            .unwrap_or_else(|| "（未加载字库）".to_string());
        ui.horizontal(|ui| {
            ui.label("字库");
            egui::ComboBox::from_id_salt("font_select")
                .selected_text(selected)
                .width(220.0)
                .show_ui(ui, |ui| {
                    let fonts = &self.app.fonts.fonts;
                    for (i, font) in fonts.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.selected_font,
                            i,
                            format!("{}（{} 字）", font.title, font.glyph_count()),
                        );
                    }
                });
        });
        if self.font_scan_rx.is_none() && self.app.fonts.fonts.is_empty() {
            ui.label(
                egui::RichText::new("字库为空，无法排版文字")
                    .small()
                    .color(DANGER),
            );
        }
    }
}
