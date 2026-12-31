//! 各功能页面：一级导航下每个页面一个独立视图。
//!
//! 页面只负责把 `ps-app` 暴露的状态画出来并收集用户操作，排版、规划、渲染与设备
//! 收发都由 `ps-app` 的后台 worker / 设备任务完成。

mod canvas_page;
mod compose;
mod machine;
mod settings;

use eframe::egui;

use crate::tabs::Tab;

/// 排版页的内容类型分组（页面内的二级导航）。
pub(crate) const TAB_GROUPS: [(&str, &[Tab]); 3] = [
    (
        "文字与表格",
        &[Tab::Note, Tab::Font, Tab::Template, Tab::Grid, Tab::Table],
    ),
    (
        "图像矢量化",
        &[Tab::Squiggle, Tab::Thinning, Tab::Edge, Tab::Lines],
    ),
    ("矢量与图纸", &[Tab::Svg, Tab::Dxf]),
];

/// 该内容类型是否依赖字库（决定是否显示「字库」卡片）。
pub(crate) fn tab_uses_font(tab: Tab) -> bool {
    matches!(
        tab,
        Tab::Note | Tab::Font | Tab::Template | Tab::Grid | Tab::Table
    )
}

/// 统一样式的信息卡片：标题 + 内容，返回内容的返回值。
pub(crate) fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.label(egui::RichText::new(title).strong().size(14.0));
            ui.add_space(4.0);
            add(ui)
        })
        .inner
}
