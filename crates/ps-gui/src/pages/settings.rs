//! 「设置」页：字库目录、软件更新与关于。
//!
//! 内容类型相关参数在「排版」页，输出路径跟随各导出卡片，避免多处重复编辑。

use eframe::egui;

use crate::pages::card;
use crate::{PlotSmithApp, DANGER, MUTED, WARN};

impl PlotSmithApp {
    /// 设置页。
    pub(crate) fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label(egui::RichText::new("设置").strong().size(17.0));
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.font_settings_card(ui);
                ui.add_space(8.0);
                self.update_settings_card(ui);
                ui.add_space(8.0);
                self.about_card(ui);
                ui.add_space(8.0);
            });
    }

    /// 字库卡片：当前目录、已加载数量、目录选择与回退开关。
    fn font_settings_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "字库", |ui| {
            let loading = self.font_scan_rx.is_some();
            ui.horizontal(|ui| {
                ui.label("字库目录");
                match &self.font_dir {
                    Some(dir) => {
                        ui.label(
                            egui::RichText::new(dir.display().to_string())
                                .monospace()
                                .small(),
                        );
                    }
                    None => {
                        ui.label(egui::RichText::new("（未指定，使用默认查找顺序）").weak());
                    }
                }
                if ui
                    .add_enabled(!loading, egui::Button::new("选择目录…"))
                    .clicked()
                {
                    self.pick_font_dir();
                }
                if loading {
                    ui.spinner();
                    ui.label(egui::RichText::new("正在加载字库…").small().weak());
                }
            });
            ui.label(
                egui::RichText::new(format!(
                    "已加载 {} 个字库。查找顺序：环境变量 PLOTSMITH_FONT_DIR → 已记住的路径 → 程序/工作目录下的 gcodeFonts。",
                    self.app.fonts.fonts.len()
                ))
                .small()
                .color(MUTED),
            );
            if !loading && self.app.fonts.fonts.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "当前没有可用字库：文字类排版会失败，请选择包含 .gfont 的目录",
                    )
                    .small()
                    .color(DANGER),
                );
            }
            ui.checkbox(&mut self.font_fallback, "字库回退（逐字找可用字库）")
                .on_hover_text("当前字库缺字时，逐字在其他已加载字库中查找");
            ui.label(
                egui::RichText::new("字库不随软件分发，请从合法授权来源获取。")
                    .small()
                    .color(WARN),
            );
        });
    }

    /// 软件更新卡片：当前版本、更新源、内联状态与安装入口（不弹模态窗口）。
    fn update_settings_card(&mut self, ui: &mut egui::Ui) {
        let endpoint = ps_update::Updater::new().endpoint().to_string();
        let mut check = false;
        let mut install = false;
        let mut restart = false;
        card(ui, "软件更新", |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("当前版本 {}", ps_core::version()));
                if self.update.busy.is_some() {
                    ui.spinner();
                    ui.label(
                        egui::RichText::new(self.update.busy.unwrap_or("处理中…"))
                            .small()
                            .color(MUTED),
                    );
                } else if self.update.installed {
                    if ui.button("立即重启").clicked() {
                        restart = true;
                    }
                } else if self.update.manifest.is_some() {
                    if ui.button("下载并安装").clicked() {
                        install = true;
                    }
                    if ui.button("重新检查").clicked() {
                        check = true;
                    }
                } else if ui.button("检查更新").clicked() {
                    check = true;
                }
            });
            ui.label(
                egui::RichText::new(format!("更新源：{endpoint}"))
                    .small()
                    .color(MUTED),
            );
            if !self.update.message.is_empty() {
                ui.label(
                    egui::RichText::new(&self.update.message)
                        .small()
                        .color(if self.update.error { DANGER } else { MUTED }),
                );
            }
            if let Some(manifest) = &self.update.manifest {
                if !manifest.notes.trim().is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(manifest.notes.trim())
                                    .small()
                                    .color(crate::TEXT),
                            );
                        });
                }
            }
        });
        if check {
            self.check_update();
        }
        if install {
            self.install_update();
        }
        if restart {
            match ps_update::restart_current() {
                Ok(()) => {
                    self.status = "正在重启以应用更新…".into();
                    // 新进程已启动，必须结束当前进程，避免旧窗口残留/多实例
                    self.allow_close = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(err) => {
                    self.update.error = true;
                    self.update.message = format!("重启失败：{err}");
                }
            }
        }
    }

    /// 关于卡片：版本、快捷键与授权提示。
    fn about_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "关于", |ui| {
            ui.label(format!(
                "PlotSmith {} · 笔式绘图机 / 写字机控制台",
                ps_core::version()
            ));
            ui.label(
                egui::RichText::new(
                    "工作流程：排版 → 预览画布 → 机器 / 发送。项目以 .psm 保存，含内嵌输入文件。",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(egui::RichText::new("快捷键").small().strong());
            for (keys, text) in [
                ("Ctrl+N", "新建项目"),
                ("Ctrl+O", "打开项目"),
                ("Ctrl+S", "保存项目"),
                ("Ctrl+Shift+S", "另存为"),
            ] {
                ui.label(
                    egui::RichText::new(format!("{keys}　{text}"))
                        .small()
                        .color(MUTED),
                );
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("软件与字库为专有授权，未经许可不得分发。")
                    .small()
                    .color(WARN),
            );
        });
    }
}
