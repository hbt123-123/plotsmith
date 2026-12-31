//! 一级导航：页面定义，以及顶栏、左侧导航栏与底部状态栏的绘制。
//!
//! 界面按「排版 → 预览画布 → 机器 / 发送」三段主流程组织，每个环节一个独立页面，
//! 另有「设置」页承载字库、更新与关于。排版页内部再用二级列表选择具体内容类型，
//! 从而把原来挤在同一屏的十组参数、画布与机器面板拆到各自视图。

use eframe::egui;
use ps_app::SessionState;

use crate::{PlotSmithApp, ACCENT, MUTED, OK, TEXT, WARN};

/// 一级页面（左侧导航栏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// 排版：内容类型 + 参数 + 缩略预览。
    Compose,
    /// 预览画布：整页矢量画布、模拟回放与 PNG 导出。
    Canvas,
    /// 机器与发送：连接、点动、机器档案、预检、下发与日志。
    Machine,
    /// 设置：字库、软件更新与关于。
    Settings,
}

impl Page {
    /// 页面标题。
    pub fn title(self) -> &'static str {
        match self {
            Page::Compose => "排版",
            Page::Canvas => "预览画布",
            Page::Machine => "机器 / 发送",
            Page::Settings => "设置",
        }
    }

    /// 步骤序号（设置页不属于主流程，返回 `None`）。
    pub fn step(self) -> Option<&'static str> {
        match self {
            Page::Compose => Some("1"),
            Page::Canvas => Some("2"),
            Page::Machine => Some("3"),
            Page::Settings => None,
        }
    }

    /// 导航项前的标记：主流程用步骤序号，其他用图标。
    fn marker(self) -> &'static str {
        self.step().unwrap_or("⚙")
    }
}

/// 导航项：整行按钮，选中态用强调色描边 + 半透明填充。
fn nav_item(ui: &mut egui::Ui, selected: bool, marker: &str, title: &str) -> egui::Response {
    let text = egui::RichText::new(format!("{marker}  {title}")).size(13.5);
    let text = if selected {
        text.strong().color(egui::Color32::WHITE)
    } else {
        text.color(TEXT)
    };
    let fill = if selected {
        egui::Color32::from_rgb(52, 68, 156)
    } else {
        egui::Color32::TRANSPARENT
    };
    let stroke = if selected {
        egui::Stroke::new(1.0_f32, ACCENT)
    } else {
        egui::Stroke::NONE
    };
    ui.add_sized(
        [ui.available_width(), 30.0],
        egui::Button::new(text).fill(fill).stroke(stroke),
    )
}

/// 导航项下方的次要说明（当前内容类型 / 页数 / 连接状态）。
fn nav_caption(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).small().color(MUTED).size(11.0));
    ui.add_space(2.0);
}

impl PlotSmithApp {
    /// 顶栏：品牌、项目名与项目文件动作，右侧显示当前页面面包屑。
    pub(crate) fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("✍ PlotSmith")
                    .size(18.0)
                    .strong()
                    .color(ACCENT),
            );
            ui.separator();
            let project_label = format!(
                "{}{}",
                self.project_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("未命名"),
                if self.dirty { " *" } else { "" }
            );
            ui.label(
                egui::RichText::new(project_label)
                    .strong()
                    .color(if self.dirty { WARN } else { TEXT }),
            )
            .on_hover_text("项目名称（* 表示有未保存的修改）；Ctrl+S 保存");
            self.project_toolbar_ui(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let breadcrumb = match self.page.step() {
                    Some(step) => format!("{step} · {} / {}", self.page.title(), self.tab.label()),
                    None => self.page.title().to_string(),
                };
                ui.label(egui::RichText::new(breadcrumb).small().color(MUTED));
            });
        });
        ui.add_space(3.0);
    }

    /// 左侧一级导航：主流程三步 + 设置。
    pub(crate) fn nav_rail(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label(egui::RichText::new("工作流程").small().color(MUTED));
        ui.add_space(4.0);

        let compose_caption = format!("内容类型：{}", self.tab.label());
        let canvas_caption = if self.artwork.is_some() {
            format!(
                "{} 页 · {} 笔画",
                self.page_count,
                self.artwork_stroke_count()
            )
        } else {
            "暂无预览".to_string()
        };
        let machine_caption = if self.connected {
            match &self.device_banner {
                Some(banner) => format!("已连接 {banner}"),
                None => "已连接".to_string(),
            }
        } else {
            "未连接设备".to_string()
        };

        for (page, caption) in [
            (Page::Compose, compose_caption),
            (Page::Canvas, canvas_caption),
            (Page::Machine, machine_caption),
        ] {
            let selected = self.page == page;
            if nav_item(ui, selected, page.marker(), page.title()).clicked() {
                self.page = page;
            }
            nav_caption(ui, &caption);
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        ui.label(egui::RichText::new("其他").small().color(MUTED));
        ui.add_space(4.0);
        let selected = self.page == Page::Settings;
        if nav_item(
            ui,
            selected,
            Page::Settings.marker(),
            Page::Settings.title(),
        )
        .clicked()
        {
            self.page = Page::Settings;
        }
        nav_caption(ui, "字库 / 更新 / 关于");

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!("v{}", ps_core::version()))
                    .small()
                    .color(MUTED),
            );
        });
    }

    /// 底部状态栏：连接状态、最新状态、笔画信息与页数。
    pub(crate) fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            let dot = if self.connected { OK } else { MUTED };
            ui.label(egui::RichText::new("●").color(dot));
            ui.label(egui::RichText::new(&self.status).small());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.app.state == SessionState::Sending || self.preview_pending {
                    ui.spinner();
                }
                ui.label(
                    egui::RichText::new(format!("{:?}", self.app.state))
                        .small()
                        .weak(),
                );
                ui.label(
                    egui::RichText::new(format!("{} 页", self.page_count))
                        .small()
                        .weak(),
                );
                if let Some(info) = self.stroke_info() {
                    ui.label(egui::RichText::new(info).small().color(ACCENT));
                }
            });
        });
        ui.add_space(3.0);
    }

    /// 当前预览作品的笔画总数（无预览为 0）。
    fn artwork_stroke_count(&self) -> usize {
        self.artwork.as_ref().map_or(0, |art| art.stroke_count())
    }

    /// 项目文件动作：新建 / 打开 / 保存 / 另存为 / 最近打开。
    fn project_toolbar_ui(&mut self, ui: &mut egui::Ui) {
        if ui.button("新建").clicked() {
            self.request_new();
        }
        if ui.button("打开…").clicked() {
            self.request_open_dialog();
        }
        if ui.button("保存").clicked() {
            self.request_save(false, None);
        }
        if ui.button("另存为…").clicked() {
            self.request_save(true, None);
        }
        let recent = self.recent.clone();
        let mut chosen: Option<std::path::PathBuf> = None;
        let mut clear_recent = false;
        egui::ComboBox::from_id_salt("recent_projects")
            .selected_text("最近打开")
            .width(88.0)
            .show_ui(ui, |ui| {
                ui.set_min_width(420.0);
                if recent.is_empty() {
                    ui.label(egui::RichText::new("（暂无最近项目）").weak());
                }
                for path in &recent {
                    let label = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| path.display().to_string());
                    let item = ui
                        .selectable_label(
                            false,
                            format!("{label}  —  {}", path.parent().unwrap_or(path).display()),
                        )
                        .on_hover_text(path.display().to_string());
                    if item.clicked() {
                        chosen = Some(path.clone());
                    }
                }
                if !recent.is_empty() {
                    ui.separator();
                    if ui.button("清除最近记录").clicked() {
                        clear_recent = true;
                    }
                }
            });
        if clear_recent {
            self.project_service.clear_recent();
            self.recent.clear();
            self.status = "已清除最近打开记录".into();
        }
        if let Some(path) = chosen {
            self.request_open_recent(path);
        }
    }
}
