//! `ps-gui` 可执行入口。

// Release 构建使用 Windows GUI 子系统：双击 plotsmith-gui.exe 不弹出黑色控制台窗口。
// 调试构建保留控制台，便于查看 panic 与日志输出。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = ps_gui::run() {
        // 无控制台时错误输出不可见：用系统对话框提示启动失败
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("PlotSmith 启动失败")
            .set_description(err.to_string())
            .show();
    }
}
