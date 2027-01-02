//! 「预览画布」页：整页矢量画布、翻页与显示开关、作业模拟回放、PNG 导出。
//!
//! 画布本身在 [`crate::canvas`]，本页只组装 [`canvas::CanvasParams`] 并把交互结果
//! 回写到界面状态。

use eframe::egui;

use crate::canvas;
use crate::nav::Page;
use crate::pages::card;
use crate::{format_clock, format_duration, PlotSmithApp, ACCENT, MUTED};

impl PlotSmithApp {
    /// 预览页：工具条 + 画布 + 底部（模拟回放 / PNG 导出）。
    pub(crate) fn canvas_page(&mut self, ui: &mut egui::Ui) {
        self.canvas_toolbar(ui);
        // 底部面板高度预算：默认约 30%、上限 55%，保证画布始终占主导（不被底部挤压）；
        // 快捷键提示行固定在面板底部，不放进滚动区，短窗口也不会被下沿裁掉一半。
        let avail = ui.available_height();
        let bottom_default = (avail * 0.30).clamp(132.0, 200.0);
        let bottom_max = (avail * 0.55).max(bottom_default + 24.0);
        let hint = self.simulation.is_some().then_some(
            "画布：滚轮以光标为中心缩放 · 中键或空格+拖拽平移 · 点击选中笔画 · Enter 播放/暂停回放",
        );
        egui::TopBottomPanel::bottom("canvas_bottom")
            .resizable(true)
            .min_height(110.0)
            .max_height(bottom_max)
            .default_height(bottom_default)
            .show_inside(ui, |ui| {
                let hint_h = if hint.is_some() { 20.0 } else { 0.0 };
                let list_h = (ui.available_height() - hint_h).max(60.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), list_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add_space(4.0);
                                self.sim_card(ui);
                                ui.add_space(6.0);
                                self.png_export_card(ui);
                                ui.add_space(4.0);
                            });
                    },
                );
                if let Some(hint) = hint {
                    // 单行 + 省略号：不换行、不溢出；完整说明放在悬浮提示里
                    let text = egui::RichText::new(format!("ℹ {hint}"))
                        .small()
                        .color(ACCENT);
                    ui.add(egui::Label::new(text).truncate())
                        .on_hover_text(hint);
                }
            });
        self.canvas_body(ui);
    }

    /// 画布工具条：翻页、显示开关、流程跳转与刷新。
    fn canvas_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("预览画布").strong().size(17.0));
            if self.preview_pending {
                ui.spinner();
                ui.label(egui::RichText::new("处理中…").small().weak());
            }
            ui.separator();
            if self.page_count > 1 {
                if ui
                    .add_enabled(self.preview_page > 0, egui::Button::new("◀ 上一页"))
                    .clicked()
                {
                    self.preview_page -= 1;
                    self.canvas.selected_stroke = None;
                    self.canvas.hover_stroke = None;
                }
                ui.label(format!(
                    "第 {} / {} 页",
                    self.preview_page + 1,
                    self.page_count
                ));
                if ui
                    .add_enabled(
                        self.preview_page + 1 < self.page_count,
                        egui::Button::new("下一页 ▶"),
                    )
                    .clicked()
                {
                    self.preview_page += 1;
                    self.canvas.selected_stroke = None;
                    self.canvas.hover_stroke = None;
                }
                ui.separator();
            }
            if ui.button("适应页面").clicked() {
                self.canvas.request_fit();
            }
            if ui
                .button("1:1")
                .on_hover_text("按 96 dpi 实际尺寸显示（1 mm ≈ 3.78 px）")
                .clicked()
            {
                self.canvas.request_one_to_one();
            }
            ui.checkbox(&mut self.canvas.show_grid, "网格");
            ui.checkbox(&mut self.canvas.show_travel, "空移")
                .on_hover_text("以淡虚线显示抬笔空移路径");
            ui.checkbox(&mut self.canvas.show_arrows, "方向")
                .on_hover_text("每笔起点画小箭头表示行走方向");
            ui.checkbox(&mut self.canvas.show_limits, "工作区")
                .on_hover_text("显示机器工作区域；越界笔画标红");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("去发送 →")
                    .on_hover_text("打开「机器 / 发送」页：预检、下发与命令日志")
                    .clicked()
                {
                    self.page = Page::Machine;
                }
                if ui.button("← 排版").clicked() {
                    self.page = Page::Compose;
                }
                if ui.button("刷新预览").clicked() {
                    self.refresh_preview();
                }
            });
        });
        ui.add_space(2.0);
        ui.separator();
    }

    /// 画布主体（占满剩余空间）。
    fn canvas_body(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let height = (ui.available_height() - 6.0).max(120.0);
        let mut toggle_play = false;
        egui::Frame::canvas(ui.style())
            .fill(crate::CANVAS)
            .corner_radius(8u8)
            .inner_margin(4.0)
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if let Some(art) = self.artwork.clone() {
                            let page_index =
                                self.preview_page.min(art.pages.len().saturating_sub(1));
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
                                simulation: self.simulation.as_ref(),
                                sim_cursor: self.sim_cursor,
                                sim_mode: self.sim_mode,
                            };
                            let out = self.canvas.show(ui, &params);
                            toggle_play = out.toggle_play;
                        } else {
                            ui.centered_and_justified(|ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        egui::RichText::new(
                                            "暂无预览：回到「排版」页调整参数后点击「应用并预览」",
                                        )
                                        .color(MUTED),
                                    );
                                    if ui.button("← 前往排版").clicked() {
                                        self.page = Page::Compose;
                                    }
                                });
                            });
                        }
                    },
                );
            });
        if toggle_play {
            self.toggle_sim_play();
        }
    }

    /// 作业模拟卡片：播放/暂停、速度、进度与统计。
    fn sim_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "作业模拟", |ui| {
            ui.horizontal_wrapped(|ui| {
                let has_sim = self.simulation.is_some();
                let playing = self.sim_play;
                if ui
                    .add_enabled(
                        has_sim,
                        egui::Button::new(if playing { "⏸ 暂停" } else { "▶ 播放" }),
                    )
                    .clicked()
                {
                    self.toggle_sim_play();
                }
                if ui
                    .add_enabled(has_sim, egui::Button::new("⏮ 重置"))
                    .clicked()
                {
                    self.sim_cursor = 0.0;
                    self.sim_play = false;
                }
                ui.separator();
                ui.label(egui::RichText::new("速度").small().weak());
                for (speed, label) in [(1.0_f32, "1×"), (4.0, "4×"), (16.0, "16×"), (64.0, "最大")]
                {
                    ui.selectable_value(&mut self.sim_speed, speed, label);
                }
                ui.separator();
                ui.checkbox(&mut self.sim_mode, "模拟叠层")
                    .on_hover_text("在画布上叠加：已完成实线、当前笔尖、未绘制淡灰");
            });
            let sim_info = self.simulation.as_ref().map(|s| (s.total_secs, s.stats));
            let Some((total_secs, stats)) = sim_info else {
                ui.label(
                    egui::RichText::new("暂无作业：生成预览后显示回放时间线与按页统计")
                        .small()
                        .weak(),
                );
                return;
            };
            let total = total_secs.max(0.000_001);
            ui.horizontal(|ui| {
                let mut cursor = self.sim_cursor;
                let resp = ui.add(egui::Slider::new(&mut cursor, 0.0..=total).show_value(false));
                if resp.changed() {
                    self.sim_cursor = cursor;
                    self.sim_play = false;
                }
                ui.label(
                    egui::RichText::new(format!(
                        "{} / {}",
                        format_clock(self.sim_cursor),
                        format_clock(total_secs)
                    ))
                    .monospace()
                    .small(),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} 笔画 · 绘制 {:.1} mm · 空移 {:.1} mm · 预计 {}",
                        stats.strokes,
                        stats.draw_mm,
                        stats.travel_mm,
                        format_duration(stats.estimated_secs)
                    ))
                    .small(),
                );
            });
            self.ensure_page_stats();
            if let Some((_, stats)) = &self.page_stats {
                let parts: Vec<String> = stats
                    .iter()
                    .enumerate()
                    .map(|(idx, (strokes, mm))| {
                        format!("第 {} 页：{} 笔画 / {:.1} mm", idx + 1, strokes, mm)
                    })
                    .collect();
                ui.label(egui::RichText::new(parts.join("　·　")).small().weak());
            }
        });
    }

    /// PNG 导出卡片：输出路径 + 导出按钮。
    fn png_export_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "导出 PNG", |ui| {
            ui.horizontal(|ui| {
                ui.label("输出路径");
                ui.add(
                    egui::TextEdit::singleline(&mut self.png_path)
                        .desired_width(260.0)
                        .hint_text("preview.png"),
                );
                if ui
                    .add_enabled(self.png_export_id.is_none(), egui::Button::new("导出 PNG"))
                    .clicked()
                {
                    self.request_export_png();
                }
                if self.png_export_id.is_some() {
                    ui.spinner();
                }
                ui.label(
                    egui::RichText::new("后台渲染当前预览页，不依赖画布缩放。")
                        .small()
                        .color(MUTED),
                );
            });
            let resolved = self.resolved_png_path();
            ui.label(
                egui::RichText::new(format!("将保存到：{}", resolved.display()))
                    .small()
                    .color(MUTED),
            );
        });
    }
}
