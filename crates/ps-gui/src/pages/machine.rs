//! 「机器 / 发送」页：连接、点动、机器档案、作业预检、下发与命令日志。
//!
//! 所有设备操作都通过 `ps-app` 的设备任务执行（`PlotSmithApp::spawn_device_command`），
//! 本页只负责参数收集、按钮可用性与进度展示。

use eframe::egui;
use ps_app::{DeviceCommand, SessionState};

use crate::nav::Page;
use crate::pages::card;
use crate::{
    firmware_choices, firmware_label, format_duration, pen_mode_label, PlotSmithApp, COMMON_BAUDS,
    DANGER, MUTED, OK, WARN,
};
use ps_core::PenMode;
use std::sync::atomic::Ordering;

impl PlotSmithApp {
    /// 机器页：连接与点动并排，下方为机器档案、预检、下发与日志。
    pub(crate) fn machine_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("机器 / 发送").strong().size(17.0));
            match (&self.device_banner, self.connected) {
                (Some(banner), true) => {
                    ui.label(
                        egui::RichText::new(format!("● 已连接 {banner}"))
                            .small()
                            .color(OK),
                    );
                }
                (_, true) => {
                    ui.label(egui::RichText::new("● 已连接").small().color(OK));
                }
                _ => {
                    ui.label(egui::RichText::new("● 未连接").small().color(MUTED));
                }
            }
            if let Some(activity) = self.device_activity {
                ui.spinner();
                ui.label(egui::RichText::new(activity).small().weak());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("← 预览画布").clicked() {
                    self.page = Page::Canvas;
                }
                if ui.button("← 排版").clicked() {
                    self.page = Page::Compose;
                }
            });
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(8.0);
                let spacing = ui.spacing().item_spacing.x;
                let col_w = ((ui.available_width() - spacing) * 0.5).max(180.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        self.connection_card(ui);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        self.jog_card(ui);
                    });
                });
                ui.add_space(8.0);
                self.profile_card(ui);
                ui.add_space(8.0);
                self.preflight_card(ui);
                ui.add_space(8.0);
                self.send_card(ui);
                ui.add_space(8.0);
                self.gcode_export_card(ui);
                ui.add_space(8.0);
                self.log_card(ui);
                ui.add_space(8.0);
            });
    }

    /// 连接卡片：连接方式、串口参数、连接 / 断开。
    fn connection_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "设备连接", |ui| {
            ui.horizontal(|ui| {
                ui.label("连接方式");
                ui.selectable_value(
                    &mut self.connect_mode,
                    crate::ConnectMode::Simulator,
                    "仿真器",
                );
                ui.selectable_value(
                    &mut self.connect_mode,
                    crate::ConnectMode::Serial,
                    "串口设备",
                );
            });
            match self.connect_mode {
                crate::ConnectMode::Simulator => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("固件");
                        for (fw, label) in firmware_choices() {
                            let selected = self.firmware == fw;
                            let resp = ui.add(egui::SelectableLabel::new(
                                selected,
                                egui::RichText::new(label),
                            ));
                            if resp.clicked() && self.firmware != fw {
                                // 连接中切换固件：先断开当前会话，避免标题/状态栏仍显示
                                // 旧固件已连接、下发继续使用旧方言
                                if self.connected {
                                    if self.device_busy() {
                                        self.status =
                                            "设备任务执行中，暂不能切换固件；请稍后再试".into();
                                    } else {
                                        self.disconnect();
                                        self.firmware = fw;
                                        self.status = format!("固件已切换为 {label}，连接已断开");
                                        self.push_log(format!(
                                            "[设备] 仿真器固件切换为 {label}，已断开旧连接"
                                        ));
                                    }
                                } else {
                                    self.firmware = fw;
                                }
                            }
                        }
                    });
                    ui.label(
                        egui::RichText::new("仿真器不占用硬件，用于演练连接、下发与回放流程。")
                            .small()
                            .weak(),
                    );
                }
                crate::ConnectMode::Serial => {
                    if self.connected {
                        ui.horizontal(|ui| {
                            ui.label("串口");
                            ui.label(egui::RichText::new(self.serial_port.as_str()).monospace());
                            ui.label(egui::RichText::new(format!("@ {}", self.serial_baud)).weak());
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label("串口");
                            egui::ComboBox::from_id_salt("serial_port_combo")
                                .selected_text(if self.serial_port.is_empty() {
                                    "（无可用串口）".to_string()
                                } else {
                                    self.serial_port.clone()
                                })
                                .width(130.0)
                                .show_ui(ui, |ui| {
                                    for port in &self.serial_ports {
                                        ui.selectable_value(
                                            &mut self.serial_port,
                                            port.clone(),
                                            port,
                                        );
                                    }
                                });
                            if ui.small_button("刷新").clicked() {
                                self.refresh_serial_ports();
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("波特率");
                            egui::ComboBox::from_id_salt("serial_baud_combo")
                                .selected_text(self.serial_baud.to_string())
                                .width(96.0)
                                .show_ui(ui, |ui| {
                                    let mut bauds = COMMON_BAUDS.to_vec();
                                    if !bauds.contains(&self.serial_baud) {
                                        bauds.push(self.serial_baud);
                                    }
                                    for baud in bauds {
                                        ui.selectable_value(
                                            &mut self.serial_baud,
                                            baud,
                                            baud.to_string(),
                                        );
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            ui.label("固件");
                            egui::ComboBox::from_id_salt("serial_fw_combo")
                                .selected_text(match self.serial_firmware {
                                    None => "自动识别",
                                    Some(fw) => firmware_label(fw),
                                })
                                .width(110.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.serial_firmware,
                                        None,
                                        "自动识别",
                                    );
                                    for (fw, label) in firmware_choices() {
                                        ui.selectable_value(
                                            &mut self.serial_firmware,
                                            Some(fw),
                                            label,
                                        );
                                    }
                                });
                        });
                        if let Some(err) = &self.serial_port_error {
                            ui.label(
                                egui::RichText::new(format!("串口枚举：{err}"))
                                    .small()
                                    .color(DANGER),
                            );
                        }
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let busy = self.device_busy();
                if !self.connected {
                    let connecting = busy && self.device_activity == Some("连接中");
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(if connecting { "连接中…" } else { "连接" }),
                        )
                        .clicked()
                    {
                        self.request_connect();
                    }
                    if busy {
                        ui.spinner();
                        if let Some(activity) = self.device_activity {
                            ui.label(egui::RichText::new(activity).small().weak());
                        }
                    }
                } else if ui.add_enabled(!busy, egui::Button::new("断开")).clicked() {
                    self.disconnect();
                }
            });
        });
    }

    /// 点动卡片：步长、X±/Y±、回零与写入机器设置。
    fn jog_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "点动与手动命令", |ui| {
            ui.horizontal(|ui| {
                ui.label("点动步长 mm");
                ui.add(
                    egui::DragValue::new(&mut self.jog_step)
                        .speed(0.1)
                        .range(0.1..=50.0),
                );
                ui.label(
                    egui::RichText::new(if self.connected {
                        ""
                    } else {
                        "（连接后可点动）"
                    })
                    .small()
                    .weak(),
                );
            });
            // 后台任务持有会话期间禁用一切手动设备操作
            let idle_connected = self.connected && !self.device_busy();
            let feed = self.app.workspace.settings.jog_speed;
            let d = self.jog_step;
            ui.horizontal(|ui| {
                for (label, dx, dy) in [
                    ("X−", -d, 0.0),
                    ("X+", d, 0.0),
                    ("Y−", 0.0, -d),
                    ("Y+", 0.0, d),
                ] {
                    if ui
                        .add_enabled(idle_connected, egui::Button::new(label))
                        .clicked()
                    {
                        self.spawn_device_command(DeviceCommand::Jog { dx, dy, feed });
                    }
                }
                if ui
                    .add_enabled(idle_connected, egui::Button::new("回零"))
                    .clicked()
                {
                    self.spawn_device_command(DeviceCommand::Home);
                }
            });
            ui.add_space(4.0);
            if ui
                .add_enabled(
                    idle_connected,
                    egui::Button::new("写入机器设置").min_size(egui::vec2(120.0, 26.0)),
                )
                .on_hover_text("把当前机器档案（笔控、限位等）写入设备")
                .clicked()
            {
                self.spawn_device_command(DeviceCommand::ApplySettings);
            }
            ui.label(
                egui::RichText::new("点动速度取自工作区设置；连接或下发期间按钮不可用。")
                    .small()
                    .weak(),
            );
        });
    }

    /// 机器档案卡片：笔控模式、激光功率与安全限位。
    fn profile_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "机器档案与安全限位", |ui| {
            self.machine_profile_ui(ui)
        });
    }

    /// 下发卡片：预检状态、下发 / 取消与进度。
    fn send_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "下发作业", |ui| {
            let busy = self.device_busy();
            let sending = self.app.state == SessionState::Sending;
            ui.horizontal_wrapped(|ui| {
                if busy && sending {
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("取消作业").color(DANGER),
                        ))
                        .clicked()
                    {
                        if let Some(flag) = &self.device_cancel {
                            flag.store(true, Ordering::SeqCst);
                        }
                    }
                } else {
                    let blocking_msg = self
                        .validation
                        .as_ref()
                        .and_then(|v| v.is_blocking().then(|| v.blocking_summary()));
                    let blocking = blocking_msg.is_some();
                    let send = ui.add_enabled(
                        self.connected && !busy && !blocking,
                        egui::Button::new(egui::RichText::new("下发作业").strong())
                            .min_size(egui::vec2(110.0, 28.0)),
                    );
                    let send = match &blocking_msg {
                        Some(msg) => send.on_disabled_hover_text(format!("预检未通过：{msg}")),
                        None => send.on_disabled_hover_text("连接设备并生成预览后下发作业"),
                    };
                    if send.clicked() {
                        self.request_send_job();
                    }
                }
                if let Some(activity) = self.device_activity {
                    ui.spinner();
                    ui.label(egui::RichText::new(activity).small().weak());
                }
            });
            if let Some((sent, total)) = self.send_progress {
                let frac = if total > 0 {
                    (sent as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ui.add(
                    egui::ProgressBar::new(frac)
                        .text(format!("已下发 {sent} / {total} 行"))
                        .animate(sending),
                );
            } else {
                ui.label(
                    egui::RichText::new(match (&self.validation, self.connected) {
                        (Some(v), _) if v.is_blocking() => "预检存在阻塞错误，修正后才能下发",
                        (_, false) => "未连接设备：可先用仿真器演练",
                        _ => "预检通过后即可下发；告警会先弹确认框",
                    })
                    .small()
                    .weak(),
                );
            }
        });
    }

    /// G-code 导出卡片：输出路径与导出按钮。
    fn gcode_export_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "导出 G-code", |ui| {
            ui.horizontal(|ui| {
                ui.label("输出路径");
                ui.add(
                    egui::TextEdit::singleline(&mut self.gcode_path)
                        .desired_width(220.0)
                        .hint_text("output.gcode"),
                );
                if ui
                    .add_enabled(
                        self.gcode_export_id.is_none(),
                        egui::Button::new("导出 G-code"),
                    )
                    .clicked()
                {
                    self.request_export_gcode();
                }
                if self.gcode_export_id.is_some() {
                    ui.spinner();
                }
            });
            let resolved = self.resolved_gcode_path();
            ui.label(
                egui::RichText::new(format!("将保存到：{}", resolved.display()))
                    .small()
                    .color(MUTED),
            );
            ui.label(
                egui::RichText::new(
                    "按当前固件方言生成程序并写入文件；多页作业自动插入换页注释，导出结果同时用于下发。",
                )
                .small()
                .weak(),
            );
        });
    }

    /// 命令日志卡片（固定宽度、可选中复制、可导出 .log）。
    fn log_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "命令日志", |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("设备收发与错误记录（最多保留 400 行）")
                        .small()
                        .weak(),
                );
                if ui.small_button("复制全部").clicked() {
                    let text = self.log.join("\n");
                    ui.ctx().copy_text(text);
                    self.status = format!("已复制 {} 行日志到剪贴板", self.log.len());
                }
                if ui.small_button("导出日志").clicked() {
                    let dir = self.default_export_dir();
                    let path = log_file_path(&dir, &log_stamp());
                    let res = std::fs::create_dir_all(&dir)
                        .and_then(|()| std::fs::write(&path, self.log.join("\n")));
                    match res {
                        Ok(()) => {
                            self.status = format!("日志已导出：{}", path.display());
                            self.push_log(format!("[信息] 日志已导出 {}", path.display()));
                        }
                        Err(e) => self.status = format!("导出日志失败：{e}"),
                    }
                }
                if ui.small_button("清空").clicked() {
                    self.log.clear();
                }
            });
            let log_width = ui.available_width();
            egui::Frame::canvas(ui.style())
                .fill(crate::CANVAS)
                .show(ui, |ui| {
                    ui.set_width(log_width);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .min_scrolled_height(120.0)
                        .auto_shrink([false, false])
                        .id_salt("log")
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.log {
                                let color = if line.starts_with(">>>") {
                                    crate::ACCENT
                                } else if line.starts_with("<<<") {
                                    OK
                                } else if line.starts_with("[错误]")
                                    || line.starts_with("[连接失败]")
                                {
                                    DANGER
                                } else {
                                    MUTED
                                };
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(line)
                                            .monospace()
                                            .size(11.0)
                                            .color(color),
                                    )
                                    .selectable(true),
                                );
                            }
                        });
                });
        });
    }

    /// 作业预检卡片：统计 + 阻塞错误 / 告警列表。
    fn preflight_card(&self, ui: &mut egui::Ui) {
        card(ui, "作业预检", |ui| match &self.validation {
            None => {
                ui.label(
                    egui::RichText::new("暂无作业：在「排版」页预览后自动预检")
                        .small()
                        .weak(),
                );
            }
            Some(v) => {
                let stats = v.stats;
                ui.horizontal_wrapped(|ui| {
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
                    if v.is_blocking() {
                        ui.label(egui::RichText::new("存在阻塞错误").small().color(DANGER));
                    } else if v.warnings().next().is_some() {
                        ui.label(egui::RichText::new("有告警").small().color(WARN));
                    } else {
                        ui.label(egui::RichText::new("通过").small().color(OK));
                    }
                });
                for issue in v.blocking() {
                    ui.label(
                        egui::RichText::new(format!("✖ {}", issue.message))
                            .small()
                            .color(DANGER),
                    );
                }
                for issue in v.warnings() {
                    ui.label(
                        egui::RichText::new(format!("⚠ {}", issue.message))
                            .small()
                            .color(WARN),
                    );
                }
            }
        });
    }

    /// 机器档案：笔控模式、激光功率与安全限位（工作区域/速度/功率上限）。
    fn machine_profile_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("笔控");
            let profile = &mut self.app.workspace.profile;
            egui::ComboBox::from_id_salt("pen_mode_combo")
                .selected_text(pen_mode_label(profile.pen_mode))
                .width(120.0)
                .show_ui(ui, |ui| {
                    for mode in [
                        PenMode::Servo,
                        PenMode::ServoBachin,
                        PenMode::Stepper,
                        PenMode::Extruder,
                        PenMode::Laser,
                        PenMode::Fan,
                    ] {
                        ui.selectable_value(&mut profile.pen_mode, mode, pen_mode_label(mode));
                    }
                });
            ui.label("激光功率 S");
            ui.add(
                egui::DragValue::new(&mut profile.laser_power)
                    .speed(10.0)
                    .range(0..=100_000),
            );
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("安全限位（0 = 未配置/不限制；工作宽高用于越界拦截）")
                .small()
                .weak(),
        );
        let limits = &mut self.app.workspace.profile.limits;
        egui::Grid::new("machine_limits_grid")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label("工作宽 mm");
                ui.add(
                    egui::DragValue::new(&mut limits.width)
                        .speed(1.0)
                        .range(0.0..=5000.0),
                );
                ui.end_row();
                ui.label("工作高 mm");
                ui.add(
                    egui::DragValue::new(&mut limits.height)
                        .speed(1.0)
                        .range(0.0..=5000.0),
                );
                ui.end_row();
                ui.label("最大走线速度");
                ui.add(
                    egui::DragValue::new(&mut limits.max_feed_rate)
                        .speed(10.0)
                        .range(0..=100_000),
                );
                ui.end_row();
                ui.label("最大点动速度");
                ui.add(
                    egui::DragValue::new(&mut limits.max_jog_speed)
                        .speed(10.0)
                        .range(0..=100_000),
                );
                ui.end_row();
                ui.label("激光最大功率");
                ui.add(
                    egui::DragValue::new(&mut limits.max_laser_power)
                        .speed(10.0)
                        .range(0..=100_000),
                );
                ui.end_row();
            });
        if !limits.has_area() {
            ui.label(
                egui::RichText::new("未配置工作区域：越界检查仅告警，不会拦截下发")
                    .small()
                    .color(WARN),
            );
        }
    }
}

/// 日志文件名时间戳：Unix 纪元秒 + 毫秒（不依赖本地时区库）。
fn log_stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}-{:03}", now.as_secs(), now.subsec_millis())
}

/// 生成不覆盖已有文件的日志路径（同毫秒内连续导出时追加序号）。
fn log_file_path(dir: &std::path::Path, stamp: &str) -> std::path::PathBuf {
    let mut candidate = dir.join(format!("plotsmith-log-{stamp}.log"));
    let mut seq = 1;
    while candidate.exists() {
        candidate = dir.join(format!("plotsmith-log-{stamp}-{seq}.log"));
        seq += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_file_path_avoids_overwriting_same_stamp() {
        let dir = std::env::temp_dir().join(format!("plotsmith-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stamp = "1700000000-123";
        let first = log_file_path(&dir, stamp);
        std::fs::write(&first, b"first").unwrap();
        let second = log_file_path(&dir, stamp);
        assert_ne!(first, second);
        assert!(second.to_string_lossy().ends_with("-1.log"), "{second:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
