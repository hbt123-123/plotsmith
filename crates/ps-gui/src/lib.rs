//! `ps-gui`：基于 eframe/egui 的桌面界面。
//!
//! 界面按「排版 → 预览画布 → 机器 / 发送」三段主流程拆成独立页面，另有「设置」页：
//!
//! - 左侧导航栏切换页面（步骤 1/2/3 + 设置），顶栏只保留项目文件动作与当前页面面包屑；
//! - 「排版」页：内容类型二级列表（文字与表格 / 图像矢量化 / 矢量与图纸）+ 参数卡片 + 缩略预览；
//! - 「预览画布」页：整页矢量画布、翻页与显示开关、作业模拟回放、PNG 导出；
//! - 「机器 / 发送」页：连接、点动、机器档案与安全限位、作业预检、下发与命令日志；
//! - 「设置」页：字库目录、软件更新与关于。
//!
//! 本 crate 只做界面：排版、渲染、导出、串口连接等耗时操作全部交给 `ps-app` 的
//! 后台 worker / 设备任务执行，UI 线程只负责提交任务、取回结果和刷新状态。
#![forbid(unsafe_code)]

mod canvas;
mod nav;
mod pages;
mod tabs;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use nav::Page;
use ps_app::{
    list_serial_ports, AppService, ConnectRequest, ConnectTarget, Defaults, DeviceCommand,
    DeviceOutcome, DeviceResult, DeviceSession, JobOutcome, JobValidation, MachineEvent,
    PreviewWorker, ProcessJob, Project, ProjectService, SessionState, Simulation, TabId, Toolpath,
    WorkerOutcome, Workspace, PROJECT_EXTENSION, PROJECT_VERSION,
};
use ps_core::{CoordTransform, Firmware, PenMode};
use ps_update::{InstallOutcome, UpdateManifest};
use tabs::{Job, Tab, TabState};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(124, 140, 248);
const PANEL: egui::Color32 = egui::Color32::from_rgb(24, 27, 34);
const CANVAS: egui::Color32 = egui::Color32::from_rgb(16, 18, 23);
const TEXT: egui::Color32 = egui::Color32::from_rgb(226, 230, 240);
const MUTED: egui::Color32 = egui::Color32::from_rgb(150, 158, 178);
const BORDER: egui::Color32 = egui::Color32::from_rgb(58, 64, 80);
const DANGER: egui::Color32 = egui::Color32::from_rgb(255, 120, 120);
const OK: egui::Color32 = egui::Color32::from_rgb(94, 211, 160);

/// 后台设备任务的返回值：会话（若仍持有）与结局。
type DeviceTask = (Option<DeviceSession>, Result<DeviceOutcome, String>);

/// 机器面板的连接方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectMode {
    Simulator,
    Serial,
}

/// 更新检查/安装的后台结果。
enum UpdateEvent {
    Checked(std::result::Result<Option<UpdateManifest>, String>),
    Installed(std::result::Result<InstallOutcome, String>),
}

/// 自动更新界面状态。
#[derive(Default)]
struct UpdateUi {
    /// 后台任务接收端；`None` 表示空闲。
    rx: Option<std::sync::mpsc::Receiver<UpdateEvent>>,
    /// 正在执行的动作（用于禁用按钮并显示转圈）。
    busy: Option<&'static str>,
    /// 检查到的可用更新。
    manifest: Option<UpdateManifest>,
    /// 状态与结果文本。
    message: String,
    /// 结果是否为错误（用于着色）。
    error: bool,
    /// 是否已安装完成（此时提示重启）。
    installed: bool,
}

/// 有未保存修改时，等待用户选择「保存 / 不保存 / 取消」前想执行的动作。
#[derive(Debug, Clone)]
enum PendingAction {
    New,
    Open(PathBuf),
    OpenDialog,
    Close,
}

impl PendingAction {
    fn description(&self) -> &'static str {
        match self {
            PendingAction::New => "新建项目",
            PendingAction::Open(_) | PendingAction::OpenDialog => "打开其他项目",
            PendingAction::Close => "关闭窗口",
        }
    }
}

/// 待确认覆盖的导出目标。
#[derive(Debug, Clone)]
enum PendingExport {
    Gcode(PathBuf),
    Png(PathBuf),
}

/// 后台项目文件任务（打开 / 保存 / 自动保存 / 启动检查自动保存）的结果。
enum ProjectIoOutcome {
    Opened {
        path: PathBuf,
        result: ps_core::Result<Project>,
        recent: Vec<PathBuf>,
    },
    Saved {
        path: PathBuf,
        result: ps_core::Result<()>,
        /// 提交保存时的轻量快照：保存成功即以此作为新的“已保存基准”。
        snapshot: LightSnapshot,
        /// 保存成功后要继续执行的动作（如关闭窗口前保存）。
        after: Option<PendingAction>,
        recent: Option<Vec<PathBuf>>,
    },
    Autosaved {
        result: ps_core::Result<()>,
    },
    RecoveryChecked {
        result: ps_core::Result<Option<Project>>,
    },
}

/// 后台字库扫描结果。
enum FontScanOutcome {
    /// 启动探测：按候选顺序找到的首个非空字库目录（路径 + 字库集合 + 跳过/失败提示）。
    Startup(Option<(PathBuf, ps_app::FontLibrary)>, Vec<String>),
    /// 用户选择的字库目录扫描结果。
    Picked {
        dir: PathBuf,
        result: std::result::Result<ps_app::FontLibrary, String>,
        notes: Vec<String>,
    },
}

/// 用于 dirty 判定与保存基准的轻量项目快照（不含资产字节，仅含指纹）。
#[derive(Debug, Clone, PartialEq)]
struct LightSnapshot {
    /// 剥离了 `tabs.file_data` 与资产清单的项目副本。
    project: Project,
    /// 当前内嵌资产指纹：`(字节长度, SHA-256)`；无资产为 `None`。
    asset: Option<(usize, String)>,
}

/// 自动保存触发间隔（秒）与改动静默后写入阈值（秒）。
const AUTOSAVE_PERIOD: Duration = Duration::from_secs(60);
const AUTOSAVE_QUIET: Duration = Duration::from_secs(5);

/// 串口常用波特率。
const COMMON_BAUDS: [u32; 5] = [115_200, 250_000, 9_600, 57_600, 230_400];

const WARN: egui::Color32 = egui::Color32::from_rgb(240, 190, 90);

fn firmware_label(fw: Firmware) -> &'static str {
    match fw {
        Firmware::Grbl => "Grbl",
        Firmware::Marlin => "Marlin",
        Firmware::Ebb => "EBB",
        Firmware::Kat => "KAT",
    }
}

fn firmware_choices() -> [(Firmware, &'static str); 4] {
    [
        (Firmware::Grbl, "Grbl"),
        (Firmware::Marlin, "Marlin"),
        (Firmware::Ebb, "EBB"),
        (Firmware::Kat, "KAT"),
    ]
}

fn pen_mode_label(mode: PenMode) -> &'static str {
    match mode {
        PenMode::Servo => "舵机",
        PenMode::ServoBachin => "舵机(霸琴)",
        PenMode::Stepper => "步进(Z 轴)",
        PenMode::Extruder => "挤出机",
        PenMode::Laser => "激光",
        PenMode::Fan => "风扇",
    }
}

fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0 秒".into();
    }
    let total = secs.round() as u64;
    if total >= 60 {
        format!("{} 分 {:02} 秒", total / 60, total % 60)
    } else {
        format!("{secs:.1} 秒")
    }
}

/// 回放时钟：`MM:SS.s`（超过 1 小时显示 `H:MM:SS.s`）。
fn format_clock(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "00:00.0".into();
    }
    let total_tenths = (secs * 10.0).round() as u64;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let s = total_secs % 60;
    let m = (total_secs / 60) % 60;
    let h = total_secs / 3600;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{tenths}")
    } else {
        format!("{m:02}:{s:02}.{tenths}")
    }
}

/// 笔画长度（mm，闭合笔画计入闭合边）。
fn stroke_length(stroke: &ps_core::Stroke) -> f64 {
    let mut len = stroke.length();
    if stroke.closed && stroke.points.len() > 2 {
        if let Some(last) = stroke.points.last() {
            len += last.distance(stroke.points[0]);
        }
    }
    len
}

/// 传输层 I/O 失败（通常意味着串口被拔出或设备掉线）。
fn is_io_failure(message: &str) -> bool {
    message.contains("传输错误")
}

/// 构造 wgpu 配置：优先硬件适配器；无 GPU 时允许选择软件渲染适配器（Windows WARP / llvmpipe）。
fn wgpu_configuration() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
    use eframe::wgpu;
    let mut cfg = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(mut create) = cfg.wgpu_setup.clone() {
        create.instance_descriptor.backends = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
        create.native_adapter_selector = Some(std::sync::Arc::new(|adapters, surface| {
            let compatible = |a: &wgpu::Adapter| surface.is_none_or(|s| a.is_surface_supported(s));
            let mut hardware = None;
            let mut software = None;
            for adapter in adapters {
                if !compatible(adapter) {
                    continue;
                }
                let info = adapter.get_info();
                if info.device_type == wgpu::DeviceType::Cpu {
                    if software.is_none() {
                        software = Some(adapter.clone());
                    }
                } else {
                    hardware = Some(adapter.clone());
                    break;
                }
            }
            hardware.or(software).ok_or_else(|| {
                if adapters.is_empty() {
                    "未发现可用的图形适配器（包括 WARP/llvmpipe 软件适配器）".to_string()
                } else {
                    let list = adapters
                        .iter()
                        .map(|a| {
                            let i = a.get_info();
                            format!("{} ({:?}/{:?})", i.name, i.device_type, i.backend)
                        })
                        .collect::<Vec<_>>()
                        .join("；");
                    format!("没有与窗口兼容的图形适配器：{list}")
                }
            })
        }));
        cfg.wgpu_setup = WgpuSetup::CreateNew(create);
    }
    cfg
}

fn native_options(renderer: eframe::Renderer) -> eframe::NativeOptions {
    eframe::NativeOptions {
        renderer,
        wgpu_options: wgpu_configuration(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([1024.0, 640.0])
            // 启动即最大化：高 DPI/远程桌面下自动按显示器工作区收缩，避免窗口超出屏幕
            .with_maximized(true)
            .with_title("PlotSmith · 书写工作台"),
        ..Default::default()
    }
}

/// 若程序目录自带 Mesa 软件渲染 DLL，自动启用 llvmpipe（无需手工设置环境变量）。
fn prepare_software_gl() {
    #[cfg(target_os = "windows")]
    {
        if std::env::var_os("GALLIUM_DRIVER").is_some() {
            return;
        }
        let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        else {
            return;
        };
        if dir.join("opengl32.dll").is_file() && dir.join("libgallium_wgl.dll").is_file() {
            std::env::set_var("GALLIUM_DRIVER", "llvmpipe");
            std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        }
    }
}

fn launch(renderer: eframe::Renderer) -> Result<(), eframe::Error> {
    eframe::run_native(
        "PlotSmith",
        native_options(renderer),
        Box::new(|cc| Ok(Box::new(PlotSmithApp::new(cc)))),
    )
}

/// 启动桌面应用：优先 OpenGL（glow），失败时自动尝试 wgpu（硬件或 WARP/软件适配器）。
///
/// 可用环境变量 `PLOTSMITH_RENDERER=glow|wgpu` 强制指定渲染后端。
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    prepare_software_gl();
    let forced = std::env::var("PLOTSMITH_RENDERER")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut glow_msg: Option<String> = None;
    if forced != "wgpu" {
        match launch(eframe::Renderer::Glow) {
            Ok(()) => return Ok(()),
            Err(err) => {
                let msg = err.to_string();
                if forced == "glow" {
                    return Err(Box::new(std::io::Error::other(format!(
                        "图形界面启动失败（OpenGL）：{msg}"
                    ))));
                }
                glow_msg = Some(msg);
            }
        }
    }
    match launch(eframe::Renderer::Wgpu) {
        Ok(()) => Ok(()),
        Err(wgpu_err) => {
            let mut detail = String::new();
            if let Some(glow) = glow_msg {
                detail.push_str(&format!("OpenGL：{glow}\n"));
            }
            detail.push_str(&format!("wgpu：{wgpu_err}"));
            Err(Box::new(std::io::Error::other(format!(
                "图形渲染初始化失败：OpenGL 2.0+ 与 wgpu（含 Direct3D/WARP 软件渲染）均不可用。\n{detail}\n\n可尝试：\n1) 更新显卡驱动；\n2) 将 Mesa3D llvmpipe 的 opengl32.dll、libgallium_wgl.dll、dxil.dll 放到程序目录（启动时自动启用 llvmpipe，无需手工设置环境变量）；\n3) 改用命令行 plotsmith 完成排版、预览与导出（无需图形界面）。"
            ))))
        }
    }
}

/// 深色靛蓝主题。
fn apply_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = Some(TEXT);
    v.panel_fill = PANEL;
    v.window_fill = egui::Color32::from_rgb(30, 34, 42);
    v.extreme_bg_color = CANVAS;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(200, 208, 255));
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = egui::Color32::from_rgb(240, 190, 90);
    v.error_fg_color = DANGER;

    let widget_bg = egui::Color32::from_rgb(38, 42, 52);
    let widget_hover = egui::Color32::from_rgb(52, 58, 72);
    let widget_active = egui::Color32::from_rgb(64, 72, 92);
    for wv in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        wv.corner_radius = 6u8.into();
        wv.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
        wv.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
        wv.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(30, 34, 42);
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, MUTED);
    v.widgets.inactive.weak_bg_fill = widget_bg;
    v.widgets.inactive.bg_fill = widget_bg;
    v.widgets.hovered.weak_bg_fill = widget_hover;
    v.widgets.hovered.bg_fill = widget_hover;
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.weak_bg_fill = widget_active;
    v.widgets.active.bg_fill = widget_active;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    v.widgets.open.weak_bg_fill = widget_bg;
    v.widgets.open.bg_fill = widget_bg;

    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    ctx.set_style(style);
}

/// 尝试加载系统中文字体作为 egui 回退字体。
fn install_cjk_font(ctx: &egui::Context) {
    let candidates = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "cjk".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("cjk".to_owned());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
}

struct PlotSmithApp {
    app: AppService,
    rt: tokio::runtime::Runtime,
    rx: Option<tokio::sync::mpsc::UnboundedReceiver<MachineEvent>>,
    connected: bool,
    /// 后台设备任务（连接 / 断开 / 点动 / 回零 / 下发作业）；同一时刻只允许一个。
    device_rx: Option<tokio::sync::oneshot::Receiver<DeviceTask>>,
    /// 当前设备任务的取消标志（下发作业时可点「取消作业」置位）。
    device_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// G-code 生成完成后是否自动下发（「下发作业」时尚未生成动作序列）。
    pending_send: bool,
    /// 下发进度 `(已发送行, 总行数)`；空闲为 `None`。
    send_progress: Option<(usize, usize)>,
    /// 等待导出后自动下发的请求是否已确认过预检告警。
    pending_send_ack: bool,
    /// 连接方式与串口参数。
    connect_mode: ConnectMode,
    serial_ports: Vec<String>,
    serial_port: String,
    serial_port_error: Option<String>,
    /// 后台串口枚举任务（避免在 UI 线程做系统串口 I/O）。
    serial_ports_rx:
        Option<tokio::sync::oneshot::Receiver<std::result::Result<Vec<String>, String>>>,
    serial_baud: u32,
    serial_firmware: Option<Firmware>,
    /// 当前后台设备任务的中文描述（连接中 / 断开中 / 下发中…），空闲为 None。
    device_activity: Option<&'static str>,
    /// 设备命令成功后的中文摘要（如“写入机器设置”）。
    device_done_note: Option<String>,
    /// 等待用户确认覆盖的导出目标。
    pending_export: Option<PendingExport>,
    /// 已连接设备的固件横幅（固件 + 版本）。
    device_banner: Option<String>,
    /// 当前作业的安全预检结果（缓存，随工作区/结果变化刷新）。
    validation: Option<JobValidation>,
    validation_dirty: bool,
    validation_workspace: Workspace,
    /// 预检缓存：无 toolpath 时复用按 artwork 规划的动作序列，避免拖动限位时每帧重规划。
    validation_plan: Option<Toolpath>,
    validation_plan_key: Option<(u64, u32, CoordTransform)>,
    /// 是否正在显示「预检警告」确认框。
    confirm_send: bool,

    /// 自动更新（检查 / 下载安装）。
    update: UpdateUi,

    /// 后台排版 / 渲染 / 导出 worker。
    worker: PreviewWorker,
    /// 最近一次提交的预览编号，用于丢弃过期结果。
    preview_gen: u64,
    preview_pending: bool,
    /// 最近一次预览结果（共享给翻页渲染与 PNG 导出）。
    artwork: Option<Arc<ps_core::Artwork>>,
    /// `artwork` 对应的预览编号；0 表示当前没有有效结果。
    artwork_gen: u64,
    /// 在途 G-code / PNG 导出请求编号；`None` 表示当前没有对应导出。
    gcode_export_id: Option<u64>,
    png_export_id: Option<u64>,

    tab: Tab,
    tabs: TabState,
    /// 当前一级页面（左侧导航栏）。
    page: Page,
    /// 上一帧的页面；用于检测页面切换（滚动复位等）。
    last_page: Page,
    /// 进入排版页的下一帧把中栏滚动复位到顶部（跨工作流程返回时不保留旧滚动位置）。
    compose_scroll_reset: bool,
    selected_font: usize,
    font_fallback: bool,
    /// 当前已加载的字库目录（对话框默认目录，P5）。
    font_dir: Option<PathBuf>,
    /// 字库引导弹窗是否打开（启动时未找到可用字库）。
    font_guide_open: bool,
    /// 字库引导弹窗中的错误提示（目录不存在 / 无 .gfont / 扫描失败）。
    font_guide_error: Option<String>,
    /// 在途字库扫描/加载任务（启动探测或用户选择目录，在后台线程执行）。
    font_scan_rx: Option<tokio::sync::oneshot::Receiver<FontScanOutcome>>,

    firmware: Firmware,
    jog_step: f64,
    gcode_path: String,
    png_path: String,

    // ---- P4：矢量画布与作业模拟 ----
    /// 矢量画布状态（缩放/平移/拾取/显示开关）。
    canvas: canvas::CanvasState,
    /// 「排版」页缩略预览的画布状态（与主画布独立的视图变换）。
    mini_canvas: canvas::CanvasState,
    /// 当前作业的模拟时间线（随预检刷新重建）。
    simulation: Option<Simulation>,
    /// 时间线签名（段数 + 总时长位模式），变化时重置回放。
    sim_sig: Option<(usize, u64)>,
    /// 回放进度（秒）。
    sim_cursor: f64,
    sim_play: bool,
    sim_speed: f32,
    /// 画布是否叠加模拟层（已完成实线 / 当前笔尖 / 未绘制淡灰）。
    sim_mode: bool,

    preview_page: usize,
    page_count: usize,
    last_file_sig: Option<usize>,
    status: String,
    log: Vec<String>,

    // ---- 项目文件（.psm）与自动保存 ----
    project_service: ProjectService,
    project_path: Option<PathBuf>,
    /// 最近一次保存/打开/新建时的轻量快照（不含文件字节），用于判断 dirty。
    saved_light: Option<LightSnapshot>,
    /// 上一帧观察到的轻量快照，用于记录最后一次改动时刻（自动保存静默阈值）。
    last_light: LightSnapshot,
    /// 当前 `tabs.file_data` 的指纹缓存：`(长度, SHA-256)`，避免每帧重复哈希大文件。
    asset_fp: Option<(usize, String)>,
    /// 按页统计缓存：`(artwork_gen, 每页(笔画数, 总长 mm))`。
    page_stats: Option<(u64, Vec<(usize, f64)>)>,
    /// 后台项目文件任务（同一时刻只允许一个，避免并发读写）。
    project_io_rx: Option<tokio::sync::oneshot::Receiver<ProjectIoOutcome>>,
    /// 项目 I/O 忙碌时排队的保存请求（路径, 保存成功后的动作）。
    queued_save: Option<(PathBuf, Option<PendingAction>)>,
    /// 正在后台检查启动时的自动保存文件。
    recovery_pending: bool,
    /// 窗口正在销毁：自动保存任务完成后若已置位则删除自动保存文件。
    exiting: Arc<AtomicBool>,
    dirty: bool,
    last_change: Instant,
    last_autosave: Instant,
    recent: Vec<PathBuf>,
    /// 启动时发现的自动保存，等待用户选择「恢复 / 丢弃」。
    recovery: Option<Project>,
    /// 有未保存修改时等待确认的动作（新建/打开/关闭窗口）。
    confirm_action: Option<PendingAction>,
    /// 用户已确认关闭窗口，允许本次 close_requested 直接生效。
    allow_close: bool,
    last_title: String,
}

impl PlotSmithApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_theme(&cc.egui_ctx);
        install_cjk_font(&cc.egui_ctx);
        // 可选界面缩放（远程桌面/小屏调试用）：PLOTSMITH_UI_ZOOM=0.8 等
        if let Ok(raw) = std::env::var("PLOTSMITH_UI_ZOOM") {
            if let Ok(zoom) = raw.trim().parse::<f32>() {
                if (0.25..=3.0).contains(&zoom) {
                    cc.egui_ctx.set_zoom_factor(zoom);
                }
            }
        }

        let mut defaults = Defaults::builtin();
        for candidate in [
            "runtime/default.properties",
            "../runtime/default.properties",
            "default.properties",
        ] {
            if std::path::Path::new(candidate).is_file() {
                if let Ok(d) = Defaults::load(std::path::Path::new(candidate)) {
                    defaults = d;
                    break;
                }
            }
        }
        let app = AppService::with_defaults(&defaults);
        let project_service = ProjectService::new(ProjectService::default_data_dir());
        // 字库目录探测顺序：PLOTSMITH_FONT_DIR → 已记住的路径 → 程序/工作目录候选
        let mut font_candidates: Vec<PathBuf> = Vec::new();
        if let Ok(dir) = std::env::var("PLOTSMITH_FONT_DIR") {
            let dir = dir.trim();
            if !dir.is_empty() {
                font_candidates.push(PathBuf::from(dir));
            }
        }
        if let Some(saved) = project_service.load_font_dir() {
            font_candidates.push(saved);
        }
        for dir in [
            "gcodeFonts",
            "../gcodeFonts",
            "runtime/gcodeFonts",
            "../runtime/gcodeFonts",
        ] {
            font_candidates.push(PathBuf::from(dir));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                font_candidates.push(dir.join("gcodeFonts"));
                font_candidates.push(dir.join("../runtime/gcodeFonts"));
            }
        }
        let firmware = app.workspace.profile.firmware;
        let status = format!("就绪：正在加载字库…（固件 {}）", firmware.as_str());

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("创建 tokio 运行时失败");
        let worker = PreviewWorker::new(rt.handle().clone());
        // 字库扫描与解析可能很耗时（真实字库数百 MB），放到后台线程避免阻塞 UI
        let (font_tx, font_rx) = tokio::sync::oneshot::channel();
        rt.spawn_blocking(move || {
            let mut notes = Vec::new();
            let found = font_candidates.into_iter().find_map(|path| {
                if !path.is_dir() {
                    return None;
                }
                match ps_app::scan_font_dir_reporting(&path) {
                    Ok((library, skipped)) if !library.is_empty() => {
                        notes.extend(skipped);
                        Some((path, library))
                    }
                    _ => None,
                }
            });
            let _ = font_tx.send(FontScanOutcome::Startup(found, notes));
        });
        let initial_workspace = app.workspace.clone();
        let (ports_tx, ports_rx) = tokio::sync::oneshot::channel();
        rt.spawn_blocking(move || {
            let _ = ports_tx.send(list_serial_ports().map_err(|e| e.to_string()));
        });
        let serial_port = app
            .workspace
            .profile
            .port
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_default();
        let serial_baud = app.workspace.profile.baud;
        let now = Instant::now();
        let empty_light = LightSnapshot {
            project: Project::default(),
            asset: None,
        };

        let mut me = Self {
            app,
            rt,
            rx: None,
            connected: false,
            device_rx: None,
            device_cancel: None,
            pending_send: false,
            send_progress: None,
            pending_send_ack: false,
            connect_mode: ConnectMode::Simulator,
            serial_ports: Vec::new(),
            serial_port,
            serial_port_error: None,
            serial_ports_rx: Some(ports_rx),
            serial_baud,
            serial_firmware: None,
            device_activity: None,
            device_done_note: None,
            pending_export: None,
            device_banner: None,
            validation: None,
            validation_dirty: true,
            validation_workspace: initial_workspace,
            validation_plan: None,
            validation_plan_key: None,
            confirm_send: false,
            update: UpdateUi::default(),
            worker,
            preview_gen: 0,
            preview_pending: false,
            artwork: None,
            artwork_gen: 0,
            gcode_export_id: None,
            png_export_id: None,
            tab: Tab::Note,
            tabs: TabState::default(),
            page: Page::Compose,
            last_page: Page::Compose,
            compose_scroll_reset: false,
            selected_font: 0,
            font_fallback: false,
            font_dir: None,
            font_guide_open: false,
            font_guide_error: None,
            font_scan_rx: Some(font_rx),
            firmware,
            jog_step: 1.0,
            gcode_path: "output.gcode".to_string(),
            png_path: "preview.png".to_string(),
            canvas: canvas::CanvasState::default(),
            mini_canvas: canvas::CanvasState::default(),
            simulation: None,
            sim_sig: None,
            sim_cursor: 0.0,
            sim_play: false,
            sim_speed: 1.0,
            sim_mode: false,
            preview_page: 0,
            page_count: 0,
            last_file_sig: None,
            status,
            log: Vec::new(),
            project_service,
            project_path: None,
            saved_light: None,
            last_light: empty_light,
            asset_fp: None,
            page_stats: None,
            project_io_rx: None,
            queued_save: None,
            recovery_pending: false,
            exiting: Arc::new(AtomicBool::new(false)),
            dirty: false,
            last_change: now,
            last_autosave: now,
            recent: Vec::new(),
            recovery: None,
            confirm_action: None,
            allow_close: false,
            last_title: String::new(),
        };
        // 首次预览等启动字库扫描完成后再提交（见 poll_font_scan），避免无字库时误报失败
        me.last_file_sig = me.tabs.file_data.as_ref().map(|d| d.len());
        me.recent = me.project_service.recent();
        // 启动恢复：在后台读取上次未正常退出留下的自动保存，成功后弹窗让用户选择
        me.start_recovery_check();
        let light = me.snapshot_light();
        me.saved_light = Some(light.clone());
        me.last_light = light;
        me
    }

    fn select_font(&mut self) {
        if let Some(font) = self.app.fonts.fonts.get(self.selected_font) {
            self.app.font_name = Some(if font.title.is_empty() {
                font.name.clone()
            } else {
                font.title.clone()
            });
        }
    }

    /// 选中默认字库：优先含「中/文」的字库，否则首个字库；无字库时清空字体名。
    fn select_default_font(&mut self) {
        if let Some((i, font)) = self
            .app
            .fonts
            .fonts
            .iter()
            .enumerate()
            .find(|(_, f)| f.has_char('中') && f.has_char('文'))
            .or_else(|| self.app.fonts.fonts.iter().enumerate().next())
        {
            self.selected_font = i;
            self.app.font_name = Some(if font.title.is_empty() {
                font.name.clone()
            } else {
                font.title.clone()
            });
        } else {
            self.selected_font = 0;
            self.app.font_name = None;
        }
    }

    /// 在后台扫描字库目录：成功才替换字库、记住路径并刷新预览；空目录/失败保留现有字库。
    fn apply_font_dir(&mut self, dir: &Path) {
        if !dir.is_dir() {
            self.font_guide_error = Some(format!("目录不存在：{}", dir.display()));
            self.font_guide_open = true;
            return;
        }
        if self.font_scan_rx.is_some() {
            self.status = "正在加载字库，请稍候…".into();
            return;
        }
        let dir = dir.to_path_buf();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.font_scan_rx = Some(rx);
        self.font_guide_error = None;
        self.status = format!("正在扫描字库目录：{}…", dir.display());
        self.rt
            .spawn_blocking(move || match ps_app::scan_font_dir_reporting(&dir) {
                Ok((library, notes)) => {
                    let _ = tx.send(FontScanOutcome::Picked {
                        dir,
                        result: Ok(library),
                        notes,
                    });
                }
                Err(e) => {
                    let _ = tx.send(FontScanOutcome::Picked {
                        dir,
                        result: Err(e.to_string()),
                        notes: Vec::new(),
                    });
                }
            });
    }

    /// 取回后台字库扫描结果（启动探测 / 用户选择目录）。
    fn poll_font_scan(&mut self) {
        let polled = match self.font_scan_rx.as_mut() {
            None => return,
            Some(rx) => match rx.try_recv() {
                Ok(outcome) => Ok(Some(outcome)),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Ok(None),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => Err(()),
            },
        };
        match polled {
            Ok(None) => {}
            Ok(Some(outcome)) => {
                self.font_scan_rx = None;
                match outcome {
                    FontScanOutcome::Startup(found, notes) => {
                        self.finish_startup_fonts(found, notes)
                    }
                    FontScanOutcome::Picked { dir, result, notes } => {
                        self.finish_picked_font_dir(dir, result, notes)
                    }
                }
            }
            Err(()) => {
                self.font_scan_rx = None;
                let msg = "字库扫描任务异常结束".to_string();
                self.push_log(format!("[字库] {msg}"));
                self.font_guide_error = Some(msg);
                if self.app.fonts.is_empty() {
                    self.font_guide_open = true;
                }
                self.status = "加载字库失败：后台扫描任务异常结束".into();
                self.refresh_preview();
            }
        }
    }

    fn finish_startup_fonts(
        &mut self,
        found: Option<(PathBuf, ps_app::FontLibrary)>,
        notes: Vec<String>,
    ) {
        match found {
            Some((path, library)) => {
                let n = library.len();
                self.app.set_fonts(library);
                self.font_dir = Some(path.clone());
                self.font_guide_error = None;
                self.font_guide_open = false;
                self.select_default_font();
                let mut status =
                    format!("就绪：已加载 {n} 个字库，固件 {}", self.firmware.as_str());
                if !notes.is_empty() {
                    status.push_str(&format!(
                        "（跳过 {} 个：{}）",
                        notes.len(),
                        notes.join("；")
                    ));
                }
                self.status = status;
                self.push_log(format!("[字库] 已加载 {n} 个字库（{}）", path.display()));
                for note in notes {
                    self.push_log(format!("[字库] {note}"));
                }
                // 启动时自动选中默认字库不应让初始空项目变成“有未保存修改”
                // 但若用户在异步扫描期间已经编辑，不能把输入内容并入保存基准，
                // 否则 dirty 被清掉后关闭不提示、自动保存也不触发。
                if self.project_path.is_none()
                    && self.recovery.is_none()
                    && self.confirm_action.is_none()
                    && !self.dirty
                {
                    let light = self.snapshot_light();
                    self.saved_light = Some(light.clone());
                    self.last_light = light;
                }
            }
            None => {
                self.font_guide_open = true;
                self.status = format!(
                    "就绪：未找到字库目录（gcodeFonts）——请点击「选择字库目录…」指定；固件 {}",
                    self.firmware.as_str()
                );
            }
        }
        self.validation_dirty = true;
        self.refresh_preview();
    }

    fn finish_picked_font_dir(
        &mut self,
        dir: PathBuf,
        result: std::result::Result<ps_app::FontLibrary, String>,
        notes: Vec<String>,
    ) {
        match result {
            Ok(library) => {
                let n = library.len();
                if n == 0 {
                    // 保留当前已加载的字库，只向用户提示该目录不可用
                    let msg = format!("该目录中没有可用的 .gfont 字库：{}", dir.display());
                    self.font_guide_error = Some(msg.clone());
                    self.font_guide_open = true;
                    self.status = msg;
                    return;
                }
                self.app.set_fonts(library);
                self.font_dir = Some(dir.clone());
                self.font_guide_error = None;
                self.font_guide_open = false;
                if let Err(e) = self.project_service.save_font_dir(&dir) {
                    self.push_log(format!("[字库] 记住字库目录失败：{e}"));
                }
                self.select_default_font();
                let mut status = format!("已加载 {n} 个字库：{}", dir.display());
                if !notes.is_empty() {
                    status.push_str(&format!(
                        "（跳过 {} 个：{}）",
                        notes.len(),
                        notes.join("；")
                    ));
                }
                self.status = status;
                self.push_log(format!("[字库] 已加载 {n} 个字库（{}）", dir.display()));
                for note in notes {
                    self.push_log(format!("[字库] {note}"));
                }
                if self.project_path.is_none()
                    && self.recovery.is_none()
                    && self.confirm_action.is_none()
                    && !self.dirty
                {
                    let light = self.snapshot_light();
                    self.saved_light = Some(light.clone());
                    self.last_light = light;
                }
                self.validation_dirty = true;
                self.refresh_preview();
            }
            Err(e) => {
                self.font_guide_error = Some(format!("加载字库目录失败：{e}"));
                self.font_guide_open = true;
                self.status = format!("加载字库目录失败：{e}");
            }
        }
    }

    /// 用原生对话框选择 gcodeFonts 目录（启动引导或左侧「字库目录…」按钮）。
    fn pick_font_dir(&mut self) {
        if self.font_scan_rx.is_some() {
            self.status = "正在加载字库，请稍候…".into();
            return;
        }
        let mut dialog = rfd::FileDialog::new().set_title("选择 gcodeFonts 字库目录");
        if let Some(dir) = self.font_dir.clone().filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(dir) = dialog.pick_folder() {
            self.apply_font_dir(&dir);
        }
    }

    /// 启动引导弹窗：未找到可用字库时说明授权与查找顺序，并引导选择目录。
    fn font_guide_modal(&mut self, ctx: &egui::Context) {
        if !self.font_guide_open {
            return;
        }
        let mut pick = false;
        let mut later = false;
        let scanning = self.font_scan_rx.is_some();
        egui::Modal::new(egui::Id::new("font_guide_modal"))
            .backdrop_color(egui::Color32::from_black_alpha(120))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(
                    egui::RichText::new("字库目录引导")
                        .strong()
                        .size(16.0),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("未找到可用字库（gcodeFonts）")
                        .strong()
                        .color(WARN),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        "文字 / 字库 / 格子 / 表格排版需要 .gfont 字库文件。字库不随本软件分发，请从合法授权来源获取。",
                    )
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(
                        "选择包含 .gfont 文件的 gcodeFonts 目录后，软件会立即加载字库并记住该路径，下次启动自动使用。",
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "查找顺序：环境变量 PLOTSMITH_FONT_DIR → 已记住的路径 → 程序目录 / 工作目录下的 gcodeFonts",
                        )
                        .small()
                        .weak(),
                    )
                    .wrap(),
                );
                if scanning {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(egui::RichText::new("正在扫描并加载字库，请稍候…").color(ACCENT));
                    });
                } else if let Some(err) = &self.font_guide_error {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(err).color(DANGER));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!scanning, egui::Button::new("选择 gcodeFonts 目录…"))
                        .clicked()
                    {
                        pick = true;
                    }
                    if ui.button("稍后再说").clicked() {
                        later = true;
                    }
                });
            });
        if pick {
            self.pick_font_dir();
        }
        if later {
            self.font_guide_open = false;
            self.font_guide_error = None;
        }
    }

    /// 重新计算当前 `tabs.file_data` 的指纹（文件被替换时显式调用）。
    fn refresh_asset_fp(&mut self) {
        self.asset_fp = self
            .tabs
            .file_data
            .as_ref()
            .map(|data| (data.len(), ps_app::project::sha256_hex(data)));
    }

    /// 在缓存仍有效（长度一致）时复用指纹，否则重算。
    fn sync_asset_fp(&mut self) {
        match &self.tabs.file_data {
            Some(data) => {
                if self.asset_fp.as_ref().map(|(len, _)| *len) != Some(data.len()) {
                    self.asset_fp = Some((data.len(), ps_app::project::sha256_hex(data)));
                }
            }
            None => self.asset_fp = None,
        }
    }

    fn push_log(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > 400 {
            let overflow = self.log.len() - 400;
            self.log.drain(..overflow);
        }
    }

    /// 组装当前标签页的排版任务快照。
    fn current_job(&mut self) -> Result<ProcessJob, &'static str> {
        self.select_font();
        self.app.font_fallback = self.font_fallback;
        match self.tabs.job(self.tab, self.font_fallback) {
            Job::Layout(params, input) => Ok(self.app.process_job(input, params)),
            Job::Template(tpl) => Ok(self.app.template_job(tpl)),
            Job::Missing(msg) => Err(msg),
        }
    }

    /// 使旧的 Toolpath / 导出请求失效：提交新预览或缺少输入时调用。
    fn invalidate_outputs(&mut self) {
        self.pending_send = false;
        self.pending_send_ack = false;
        self.gcode_export_id = None;
        self.png_export_id = None;
        self.validation_dirty = true;
        self.app.invalidate_toolpath();
    }

    fn apply_serial_ports(&mut self, ports: Vec<String>) {
        if self.serial_port.is_empty() || !ports.contains(&self.serial_port) {
            self.serial_port = ports.first().cloned().unwrap_or_default();
        }
        self.serial_ports = ports;
        self.serial_port_error = None;
    }

    /// 在后台重新枚举系统串口（「刷新」按钮 / 启动时调用）。
    fn refresh_serial_ports(&mut self) {
        if self.serial_ports_rx.is_some() {
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.serial_ports_rx = Some(rx);
        self.rt.spawn_blocking(move || {
            let _ = tx.send(list_serial_ports().map_err(|e| e.to_string()));
        });
    }

    fn poll_serial_ports(&mut self) {
        let Some(rx) = self.serial_ports_rx.as_mut() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                Err("串口枚举任务异常结束".to_string())
            }
        };
        self.serial_ports_rx = None;
        match result {
            Ok(ports) => self.apply_serial_ports(ports),
            Err(e) => {
                self.serial_ports.clear();
                self.serial_port_error = Some(e);
            }
        }
    }

    /// 重新计算当前作业的安全预检结果（工作区或排版结果变化时调用）。
    fn refresh_validation(&mut self) {
        let validation = if self.app.toolpath.is_some() {
            self.app.validate_current_job()
        } else if self.artwork.is_some() {
            let key = (
                self.artwork_gen,
                self.app.workspace.settings.feed_rate,
                self.app.workspace.profile.transform,
            );
            if self.validation_plan_key != Some(key) {
                self.validation_plan = self
                    .app
                    .artwork
                    .as_ref()
                    .map(|artwork| self.app.plan_artwork(artwork));
                self.validation_plan_key = Some(key);
            }
            self.validation_plan
                .as_ref()
                .map(|toolpath| self.app.validate_toolpath(toolpath))
        } else {
            None
        };
        self.validation = validation;
        self.validation_workspace = self.app.workspace.clone();
        self.validation_dirty = false;

        // 同步模拟时间线：优先已导出的 toolpath，其次预检规划缓存
        let toolpath = self
            .app
            .toolpath
            .clone()
            .or_else(|| self.validation_plan.clone());
        self.simulation = toolpath.map(|tp| match self.app.artwork.as_ref() {
            Some(artwork) => Simulation::build_paged(
                &tp,
                artwork,
                &self.app.workspace.profile,
                &self.app.workspace.settings,
            ),
            None => Simulation::build(
                &tp,
                &self.app.workspace.profile,
                &self.app.workspace.settings,
            ),
        });
        match &self.simulation {
            Some(sim) => {
                let sig = (sim.segments.len(), sim.total_secs.to_bits());
                if self.sim_sig != Some(sig) {
                    self.sim_sig = Some(sig);
                    self.sim_cursor = 0.0;
                    self.sim_play = false;
                }
                self.sim_cursor = self.sim_cursor.clamp(0.0, sim.total_secs);
            }
            None => {
                self.sim_sig = None;
                self.sim_cursor = 0.0;
                self.sim_play = false;
                self.sim_mode = false;
            }
        }
    }

    /// 提交后台预览：UI 线程只组装快照并记下 generation，不阻塞。
    fn refresh_preview(&mut self) {
        self.validation_dirty = true;
        let job = match self.current_job() {
            Ok(job) => job,
            Err(msg) => {
                // 失效在途预览与导出，避免旧结果在当前无输入时被接受
                self.preview_gen = self.worker.invalidate_preview();
                self.invalidate_outputs();
                self.artwork = None;
                self.artwork_gen = 0;
                self.page_count = 0;
                self.preview_pending = false;
                self.status = msg.to_string();
                return;
            }
        };
        self.invalidate_outputs();
        self.preview_pending = true;
        self.app.state = SessionState::Processing;
        self.status = "处理中…".into();
        self.last_file_sig = self.tabs.file_data.as_ref().map(|d| d.len());
        self.preview_gen = self.worker.submit_preview(job);
    }

    /// 播放 / 暂停模拟回放（空格或按钮）。
    fn toggle_sim_play(&mut self) {
        let Some(total) = self.simulation.as_ref().map(|s| s.total_secs) else {
            return;
        };
        if self.sim_play {
            self.sim_play = false;
            return;
        }
        if total <= 0.0 {
            self.sim_cursor = 0.0;
            return;
        }
        if self.sim_cursor >= total {
            self.sim_cursor = 0.0;
        }
        self.sim_mode = true;
        self.sim_play = true;
    }

    /// 每帧推进模拟回放光标（按速度倍率）。
    fn tick_simulation(&mut self, ctx: &egui::Context) {
        let Some(total) = self.simulation.as_ref().map(|s| s.total_secs) else {
            return;
        };
        if self.sim_play {
            if total <= 0.0 {
                self.sim_play = false;
            } else {
                let dt = f64::from(ctx.input(|i| i.stable_dt).clamp(0.0, 0.1));
                self.sim_cursor += dt * f64::from(self.sim_speed);
                if self.sim_cursor >= total {
                    self.sim_cursor = total;
                    self.sim_play = false;
                }
                ctx.request_repaint();
            }
        }
        self.sim_cursor = self.sim_cursor.clamp(0.0, total.max(0.0));
    }

    /// 当前选中/悬停笔画的状态栏摘要：序号、点数、长度。
    fn stroke_info(&self) -> Option<String> {
        let art = self.artwork.as_ref()?;
        let page = art.pages.get(self.preview_page)?;
        let selected = self.canvas.selected_stroke;
        let idx = selected.or(self.canvas.hover_stroke)?;
        let stroke = page.strokes.get(idx)?;
        let tag = if selected == Some(idx) {
            "已选"
        } else {
            "悬停"
        };
        Some(format!(
            "{tag} 第 {} 笔画：{} 点 · {:.1} mm",
            idx + 1,
            stroke.points.len(),
            stroke_length(stroke)
        ))
    }

    /// 按当前作品缓存每页笔画数与总长度，避免每帧重扫全部点。
    fn ensure_page_stats(&mut self) {
        let Some(art) = self.artwork.as_ref() else {
            self.page_stats = None;
            return;
        };
        if self
            .page_stats
            .as_ref()
            .is_some_and(|(gen, _)| *gen == self.artwork_gen)
        {
            return;
        }
        let stats: Vec<(usize, f64)> = art
            .pages
            .iter()
            .map(|page| {
                let mm: f64 = page.strokes.iter().map(stroke_length).sum();
                (page.strokes.len(), mm)
            })
            .collect();
        self.page_stats = Some((self.artwork_gen, stats));
    }

    /// 项目名（用于默认导出目录）。
    fn project_stem(&self) -> String {
        self.project_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "未命名".to_string())
    }

    /// 默认导出目录：已保存项目用 .psm 同级目录；否则用「文档/PlotSmith/项目名」。
    pub(crate) fn default_export_dir(&self) -> PathBuf {
        if let Some(parent) = self.project_path.as_ref().and_then(|p| p.parent()) {
            if !parent.as_os_str().is_empty() {
                return parent.to_path_buf();
            }
        }
        let base = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("Documents"))
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|p| p.join("Documents"))
            })
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        base.join("PlotSmith").join(self.project_stem())
    }

    /// 解析导出路径：相对路径落到默认导出目录，返回绝对路径。
    pub(crate) fn resolve_export_path(&self, raw: &str, default_name: &str) -> PathBuf {
        let trimmed = raw.trim();
        let candidate = if trimmed.is_empty() {
            PathBuf::from(default_name)
        } else {
            PathBuf::from(trimmed)
        };
        let joined = if candidate.is_absolute() {
            candidate
        } else {
            self.default_export_dir().join(candidate)
        };
        std::path::absolute(&joined).unwrap_or(joined)
    }

    pub(crate) fn resolved_gcode_path(&self) -> PathBuf {
        self.resolve_export_path(&self.gcode_path, "output.gcode")
    }

    pub(crate) fn resolved_png_path(&self) -> PathBuf {
        self.resolve_export_path(&self.png_path, "preview.png")
    }

    /// 提交后台导出 G-code（并写入输出路径）。
    fn start_export_gcode(&mut self) {
        if self.gcode_export_id.is_some() {
            self.status = "正在导出 G-code…".into();
            return;
        }
        let path = self.resolved_gcode_path();
        self.begin_export_gcode(path);
    }

    /// 「导出 G-code」按钮：目标已存在时先确认覆盖。
    pub(crate) fn request_export_gcode(&mut self) {
        if self.gcode_export_id.is_some() {
            self.status = "正在导出 G-code…".into();
            return;
        }
        let path = self.resolved_gcode_path();
        if path.exists() {
            self.pending_export = Some(PendingExport::Gcode(path));
            return;
        }
        self.begin_export_gcode(path);
    }

    fn begin_export_gcode(&mut self, path: PathBuf) {
        if self.gcode_export_id.is_some() {
            self.status = "正在导出 G-code…".into();
            return;
        }
        let job = match self.current_job() {
            Ok(job) => job,
            Err(msg) => {
                self.pending_send = false;
                self.pending_send_ack = false;
                self.app.invalidate_toolpath();
                self.status = msg.to_string();
                return;
            }
        };
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                self.status = format!("导出失败：无法创建目录 {}：{e}", parent.display());
                return;
            }
        }
        // 旧动作序列立即失效，导出完成前不得下发旧作业
        self.app.invalidate_toolpath();
        self.status = format!("正在导出 G-code → {}…", path.display());
        self.gcode_export_id = Some(self.worker.submit_gcode(job, path));
    }

    /// 「导出 PNG」按钮：目标已存在时先确认覆盖。
    pub(crate) fn request_export_png(&mut self) {
        if self.png_export_id.is_some() {
            self.status = "正在导出 PNG…".into();
            return;
        }
        if self.preview_pending {
            self.status = "预览处理中，请稍候…".into();
            return;
        }
        let path = self.resolved_png_path();
        if path.exists() {
            self.pending_export = Some(PendingExport::Png(path));
            return;
        }
        self.begin_export_png(path);
    }

    fn begin_export_png(&mut self, path: PathBuf) {
        if self.png_export_id.is_some() {
            self.status = "正在导出 PNG…".into();
            return;
        }
        if self.preview_pending {
            self.status = "预览处理中，请稍候…".into();
            return;
        }
        let Some(art) = self.artwork.clone() else {
            self.status = "尚无处理结果，请先预览".into();
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                self.status = format!("导出失败：无法创建目录 {}：{e}", parent.display());
                return;
            }
        }
        let page_index = self.preview_page.min(art.pages.len().saturating_sub(1));
        self.status = format!(
            "正在导出 PNG（第 {}/{} 页）→ {}…",
            page_index + 1,
            art.pages.len(),
            path.display()
        );
        self.png_export_id = Some(
            self.worker
                .submit_png_page(art, page_index, path, 1200, 1600),
        );
    }

    /// 导出覆盖确认弹窗。
    fn export_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_export.clone() else {
            return;
        };
        let path = match &pending {
            PendingExport::Gcode(p) | PendingExport::Png(p) => p.clone(),
        };
        let mut overwrite = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("export_confirm_modal"))
            .backdrop_color(egui::Color32::from_black_alpha(120))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(egui::RichText::new("覆盖已有文件？").strong().size(16.0));
                ui.add_space(4.0);
                ui.label("目标文件已存在，继续导出将覆盖原文件：");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(path.display().to_string())
                            .monospace()
                            .small(),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("覆盖").clicked() {
                        overwrite = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            });
        if overwrite {
            self.pending_export = None;
            match pending {
                PendingExport::Gcode(p) => self.begin_export_gcode(p),
                PendingExport::Png(p) => self.begin_export_png(p),
            }
        } else if cancel {
            self.pending_export = None;
            self.status = "已取消导出".into();
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        if !self.tab.needs_file() || self.modal_active() {
            return;
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let Some(file) = dropped.first() else { return };
        // 拖入文件后回到「排版」页，便于查看已加载文件与参数
        self.page = Page::Compose;
        if let Some(bytes) = &file.bytes {
            match self
                .tabs
                .load_bytes_for(self.tab, &file.name, bytes.to_vec())
            {
                Ok(()) => {
                    self.refresh_asset_fp();
                    self.refresh_preview();
                }
                Err(e) => self.status = e.to_string(),
            }
        } else if let Some(path) = &file.path {
            match self.tabs.load_file_for(self.tab, &path.to_string_lossy()) {
                Ok(()) => {
                    self.refresh_asset_fp();
                    self.refresh_preview();
                }
                Err(e) => self.status = e.to_string(),
            }
        }
    }

    // -----------------------------------------------------------------------------
    // 项目文件（.psm）：新建 / 打开 / 保存 / 最近打开 / 自动保存 / 恢复 / 关闭确认
    // -----------------------------------------------------------------------------

    fn display_title(&self) -> String {
        let name = self
            .project_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("未命名");
        format!("{name}{} — PlotSmith", if self.dirty { "*" } else { "" })
    }

    /// 当前状态组装为项目（含内存中的文件字节，保存时由 `ProjectService` 剥离到 assets/）。
    fn build_project(&self) -> Project {
        let mut source_paths = BTreeMap::new();
        if !self.tabs.file_path.is_empty() {
            source_paths.insert("file".to_string(), self.tabs.file_path.clone());
        }
        let selected_font = self
            .app
            .fonts
            .fonts
            .get(self.selected_font)
            .map(|f| {
                if f.title.is_empty() {
                    f.name.clone()
                } else {
                    f.title.clone()
                }
            })
            .or_else(|| self.app.font_name.clone());
        let mut tabs = self.tabs.clone();
        // 文件加载错误仅是界面提示，不进项目快照 / dirty 判定
        tabs.file_error = None;
        Project {
            version: PROJECT_VERSION,
            tab: self.tab,
            tabs,
            selected_font,
            font_fallback: self.font_fallback,
            firmware: self.firmware,
            workspace: self.app.workspace.clone(),
            source_paths,
            assets: Vec::new(),
        }
    }

    /// 用于 dirty 比较的轻量快照：暂时取出 `tabs.file_data`，避免每帧克隆整块资产字节，
    /// 并附带资产指纹（长度 + SHA-256）保证同名同长度内容替换也能触发 dirty。
    fn snapshot_light(&mut self) -> LightSnapshot {
        self.sync_asset_fp();
        let data = self.tabs.file_data.take();
        let mut project = self.build_project();
        self.tabs.file_data = data;
        project.tabs.file_data = None;
        project.assets.clear();
        // 切换内容类型只是视图选择（切回原类型即恢复原状），不算内容修改：
        // 从 dirty 基准中剔除 tab，避免新项目点一下内容类型就显示“未命名*”
        project.tab = TabId::default();
        LightSnapshot {
            project,
            asset: self.asset_fp.clone(),
        }
    }

    /// 把项目内容应用到界面状态并刷新预览；不改变项目路径与保存基准。
    fn apply_project(&mut self, project: Project) {
        self.tab = project.tab;
        self.page = Page::Compose;
        self.tabs = project.tabs;
        if self.tab.needs_file() {
            let stale = match self.tabs.file_name.as_deref() {
                Some(name) => !self.tab.accepts_file_name(name),
                None => self.tabs.file_data.is_some(),
            };
            if stale {
                self.tabs.clear_file();
            }
        }
        self.font_fallback = project.font_fallback;
        self.app.font_fallback = self.font_fallback;
        self.firmware = project.firmware;
        self.app.workspace = project.workspace;
        let mut font_applied = false;
        if let Some(name) = &project.selected_font {
            if let Some((i, _)) = self
                .app
                .fonts
                .fonts
                .iter()
                .enumerate()
                .find(|(_, f)| f.title == *name || f.name == *name)
            {
                self.selected_font = i;
                self.app.font_name = Some(name.clone());
                font_applied = true;
            }
        }
        if !font_applied {
            // 找不到项目记录的字库（换机器/缺字库）时回退默认，避免沿用上一个项目的字体
            self.select_default_font();
        }
        self.serial_port = self
            .app
            .workspace
            .profile
            .port
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_default();
        self.serial_baud = self.app.workspace.profile.baud;
        self.validation_dirty = true;
        self.validation_plan = None;
        self.validation_plan_key = None;
        self.simulation = None;
        self.page_stats = None;
        self.preview_page = 0;
        self.refresh_asset_fp();
        self.last_file_sig = self.tabs.file_data.as_ref().map(|d| d.len());
        self.refresh_preview();
    }

    fn request_new(&mut self) {
        if self.dirty {
            self.confirm_action = Some(PendingAction::New);
        } else {
            self.perform_new();
        }
    }

    fn request_open_dialog(&mut self) {
        if self.dirty {
            self.confirm_action = Some(PendingAction::OpenDialog);
        } else {
            self.open_project_dialog();
        }
    }

    fn request_open_recent(&mut self, path: PathBuf) {
        if self.dirty {
            self.confirm_action = Some(PendingAction::Open(path));
        } else {
            self.open_project(&path);
        }
    }

    /// 按用户选择执行被未保存修改确认框挂起的动作。
    fn perform_action(&mut self, ctx: &egui::Context, action: PendingAction) {
        match action {
            PendingAction::New => self.perform_new(),
            PendingAction::Open(path) => self.open_project(&path),
            PendingAction::OpenDialog => self.open_project_dialog(),
            PendingAction::Close => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn perform_new(&mut self) {
        self.tab = Tab::Note;
        self.tabs = TabState::default();
        self.page = Page::Compose;
        self.font_fallback = false;
        self.select_default_font();
        self.project_path = None;
        self.asset_fp = None;
        self.page_stats = None;
        self.last_file_sig = None;
        self.preview_page = 0;
        self.refresh_preview();
        self.project_service.clear_autosave();
        let light = self.snapshot_light();
        self.saved_light = Some(light.clone());
        self.last_light = light;
        self.dirty = false;
        self.status = "已新建项目".into();
        self.push_log("[项目] 已新建项目".into());
    }

    fn open_project_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("写字机项目 (*.psm)", &[PROJECT_EXTENSION])
            .set_title("打开项目");
        if let Some(dir) = self.project_path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_project(&path);
        }
    }

    /// 设备已连接或正在执行设备任务：此时替换工作区会导致会话与档案错配。
    fn device_locked_for_project(&mut self, action: &str) -> bool {
        if self.connected || self.device_busy() {
            self.status = format!("请先断开设备并等待当前设备任务结束，再{action}");
            self.push_log(format!("[项目] {action}被拒绝：设备已连接或正在执行任务"));
            return true;
        }
        false
    }

    /// 在后台读取并校验项目文件，完成后由 [`Self::poll_project_io`] 应用。
    fn open_project(&mut self, path: &Path) {
        if self.device_locked_for_project("打开项目") {
            return;
        }
        if self.project_io_rx.is_some() {
            self.status = "正在处理项目文件，请稍候…".into();
            return;
        }
        let path_buf = path.to_path_buf();
        let service = self.project_service.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.project_io_rx = Some(rx);
        self.status = format!("正在打开 {}…", path.display());
        self.rt.spawn_blocking(move || {
            let result = ProjectService::load(&path_buf);
            if result.is_ok() {
                let _ = service.add_recent(&path_buf);
                service.clear_autosave();
            }
            let recent = service.recent();
            let _ = tx.send(ProjectIoOutcome::Opened {
                path: path_buf,
                result,
                recent,
            });
        });
    }

    /// 「保存」/「另存为…」入口：在后台压缩并写入项目文件。
    ///
    /// 返回是否已提交（或排队）保存任务；用户取消对话框或任务繁忙返回 `false`。
    fn request_save(&mut self, save_as: bool, after: Option<PendingAction>) -> bool {
        if !save_as {
            if let Some(path) = self.project_path.clone() {
                return self.start_save_to(&path, after);
            }
        }
        let file_name = self
            .project_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("未命名.{PROJECT_EXTENSION}"));
        let mut dialog = rfd::FileDialog::new()
            .add_filter("写字机项目 (*.psm)", &[PROJECT_EXTENSION])
            .set_title(if save_as {
                "项目另存为"
            } else {
                "保存项目"
            })
            .set_file_name(&file_name);
        if let Some(dir) = self.project_path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else {
            self.status = if save_as {
                "已取消另存为".into()
            } else {
                "已取消保存".into()
            };
            return false;
        };
        let path = if path.extension().is_none() {
            path.with_extension(PROJECT_EXTENSION)
        } else {
            path
        };
        self.start_save_to(&path, after)
    }

    /// 提交后台保存；若已有项目 I/O 在途则排队（新请求覆盖旧排队项）。
    fn start_save_to(&mut self, path: &Path, after: Option<PendingAction>) -> bool {
        if self.project_io_rx.is_some() {
            self.queued_save = Some((path.to_path_buf(), after));
            self.status = "正在处理其他项目文件，稍后保存…".into();
            return true;
        }
        self.spawn_save(path, after);
        true
    }

    fn spawn_save(&mut self, path: &Path, after: Option<PendingAction>) {
        let project = self.build_project();
        let snapshot = self.snapshot_light();
        let path_buf = path.to_path_buf();
        let service = self.project_service.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.project_io_rx = Some(rx);
        self.status = format!("正在保存 {}…", path.display());
        self.rt.spawn_blocking(move || {
            let result = ProjectService::save(&project, &path_buf);
            let recent = if result.is_ok() {
                let _ = service.add_recent(&path_buf);
                service.clear_autosave();
                Some(service.recent())
            } else {
                None
            };
            let _ = tx.send(ProjectIoOutcome::Saved {
                path: path_buf,
                result,
                snapshot,
                after,
                recent,
            });
        });
    }

    /// 启动时在后台检查自动保存文件（避免阻塞首帧）。
    fn start_recovery_check(&mut self) {
        let service = self.project_service.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.project_io_rx = Some(rx);
        self.recovery_pending = true;
        self.rt.spawn_blocking(move || {
            let result = service.load_autosave();
            let _ = tx.send(ProjectIoOutcome::RecoveryChecked { result });
        });
    }

    fn drain_queued_save(&mut self) {
        if self.project_io_rx.is_some() {
            return;
        }
        if let Some((path, after)) = self.queued_save.take() {
            self.spawn_save(&path, after);
        }
    }

    /// 取回后台项目文件任务结果（打开 / 保存 / 自动保存 / 启动检查）。
    fn poll_project_io(&mut self, ctx: &egui::Context) {
        let polled = match self.project_io_rx.as_mut() {
            None => return,
            Some(rx) => match rx.try_recv() {
                Ok(outcome) => Ok(Some(outcome)),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Ok(None),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => Err(()),
            },
        };
        match polled {
            Ok(None) => {}
            Ok(Some(outcome)) => {
                self.project_io_rx = None;
                self.handle_project_io(ctx, outcome);
                self.drain_queued_save();
            }
            Err(()) => {
                self.project_io_rx = None;
                self.recovery_pending = false;
                self.status = "项目文件任务异常结束".into();
                self.drain_queued_save();
            }
        }
    }

    fn handle_project_io(&mut self, ctx: &egui::Context, outcome: ProjectIoOutcome) {
        match outcome {
            ProjectIoOutcome::Opened {
                path,
                result,
                recent,
            } => {
                self.recent = recent;
                match result {
                    Ok(project) => {
                        if self.connected || self.device_busy() {
                            // 读取期间用户连接了设备：拒绝替换工作区，保持会话与档案一致
                            self.status = "设备已连接，未应用刚打开的项目；请断开后重试".into();
                            self.push_log("[项目] 打开完成，但设备已连接，未应用".into());
                        } else {
                            self.apply_project(project);
                            self.project_path = Some(path.clone());
                            let light = self.snapshot_light();
                            self.saved_light = Some(light.clone());
                            self.last_light = light;
                            self.dirty = false;
                            self.status = format!("已打开 {}", path.display());
                            self.push_log(format!("[项目] 已打开 {}", path.display()));
                        }
                    }
                    Err(e) => {
                        self.status = format!("打开项目失败：{e}");
                        self.push_log(format!("[项目] 打开失败：{e}"));
                    }
                }
            }
            ProjectIoOutcome::Saved {
                path,
                result,
                snapshot,
                after,
                recent,
            } => {
                if let Some(recent) = recent {
                    self.recent = recent;
                }
                match result {
                    Ok(()) => {
                        self.project_path = Some(path.clone());
                        self.saved_light = Some(snapshot);
                        self.status = format!("已保存 {}", path.display());
                        self.push_log(format!("[项目] 已保存 {}", path.display()));
                        if let Some(action) = after {
                            self.perform_action(ctx, action);
                        }
                    }
                    Err(e) => {
                        self.status = format!("保存项目失败：{e}");
                        self.push_log(format!("[项目] 保存失败：{e}"));
                        if let Some(action) = after {
                            // 保存失败：重新弹出未保存修改确认框（如关闭前保存）
                            self.confirm_action = Some(action);
                        }
                    }
                }
            }
            ProjectIoOutcome::Autosaved { result } => {
                if let Err(e) = result {
                    self.push_log(format!("[项目] 自动保存失败：{e}"));
                }
            }
            ProjectIoOutcome::RecoveryChecked { result } => {
                self.recovery_pending = false;
                match result {
                    Ok(Some(project)) => {
                        self.recovery = Some(project);
                        self.push_log(
                            "[项目] 发现上次未保存的自动保存，等待用户选择恢复或丢弃".into(),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.project_service.clear_autosave();
                        self.push_log(format!("[项目] 自动保存文件无法读取，已忽略：{e}"));
                    }
                }
            }
        }
    }

    /// 启动自动保存、更新 dirty 状态与窗口标题（每帧在界面绘制后调用）。
    fn tick_project(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let light = self.snapshot_light();
        if light != self.last_light {
            self.last_light = light.clone();
            self.last_change = now;
        }
        // 启动恢复期间不判 dirty：基准还是字库加载前的状态，此时显示“未命名*”没有意义
        let dirty = if self.recovery.is_some() || self.recovery_pending {
            false
        } else {
            match &self.saved_light {
                Some(base) => base != &light,
                None => true,
            }
        };
        self.dirty = dirty;

        // 自动保存：距上次写入 ≥60 秒，或有修改且距最后一次改动 ≥5 秒（静默保存一次）
        // 压缩与写盘放到后台任务，避免在界面帧内阻塞。
        let periodic = now.duration_since(self.last_autosave) >= AUTOSAVE_PERIOD;
        let quiet = dirty
            && self.last_autosave < self.last_change
            && now.duration_since(self.last_change) >= AUTOSAVE_QUIET;
        if dirty
            && !self.recovery_pending
            && self.recovery.is_none()
            && self.project_io_rx.is_none()
            && (quiet || periodic)
        {
            self.last_autosave = now;
            let project = self.build_project();
            let service = self.project_service.clone();
            let exiting = self.exiting.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.project_io_rx = Some(rx);
            self.rt.spawn_blocking(move || {
                let result = service.save_autosave(&project);
                // 保存期间窗口已退出：删除刚写出的自动保存，避免留下陈旧恢复文件
                if result.is_ok() && exiting.load(Ordering::SeqCst) {
                    service.clear_autosave();
                }
                let _ = tx.send(ProjectIoOutcome::Autosaved { result });
            });
        }
        if dirty {
            // 保持定时刷新，使静默 5 秒/周期 60 秒的自动保存在无输入时也能触发
            ctx.request_repaint_after(Duration::from_secs(1));
        }

        let title = self.display_title();
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// 是否有模态对话框打开（打开时屏蔽背后快捷键与拖放）。
    fn modal_active(&self) -> bool {
        self.recovery.is_some()
            || self.confirm_action.is_some()
            || self.pending_export.is_some()
            || self.font_guide_open
            || self.confirm_send
    }

    /// 键盘快捷键（Ctrl+N/O/S、Ctrl+Shift+S）。
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.modal_active() {
            return;
        }
        let cmd = egui::Modifiers::COMMAND;
        let cmd_shift = egui::Modifiers {
            shift: true,
            ..egui::Modifiers::COMMAND
        };
        let (save_as, save, open, new) = ctx.input_mut(|i| {
            let save_as = i.consume_key(cmd_shift, egui::Key::S);
            let save = !save_as && i.consume_key(cmd, egui::Key::S);
            let open = i.consume_key(cmd, egui::Key::O);
            let new = i.consume_key(cmd, egui::Key::N);
            (save_as, save, open, new)
        });
        if new {
            self.request_new();
        }
        if open {
            self.request_open_dialog();
        }
        if save_as {
            self.request_save(true, None);
        }
        if save {
            self.request_save(false, None);
        }
    }

    /// 拦截窗口关闭：有未保存修改时取消关闭并弹出「保存 / 不保存 / 取消」。
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.allow_close {
            return;
        }
        if self.dirty {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.confirm_action.is_none() && self.recovery.is_none() {
                self.confirm_action = Some(PendingAction::Close);
            }
        }
    }

    /// 恢复自动保存的弹窗（启动时发现 autosave.psm）。
    fn recovery_modal(&mut self, ctx: &egui::Context) {
        if self.recovery.is_none() {
            return;
        }
        let mut restore = false;
        let mut discard = false;
        egui::Modal::new(egui::Id::new("recovery_modal"))
            .backdrop_color(egui::Color32::from_black_alpha(120))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(egui::RichText::new("恢复未保存的工作").strong().size(16.0));
                ui.add_space(4.0);
                ui.label("检测到上次退出前未保存的工作（自动保存）。是否恢复？");
                if let Some(p) = &self.recovery {
                    // 摘要：显示内容类型 + 文本首行（多行文本取第一个非空行，超长省略）
                    let first_line = p
                        .tabs
                        .text
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("");
                    let char_count = first_line.chars().count();
                    let mut excerpt: String = first_line.chars().take(28).collect();
                    if char_count > 28 {
                        excerpt.push('…');
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!(
                                "内容类型：{} · 首行内容：{excerpt}",
                                p.tab.label()
                            ))
                            .small()
                            .weak(),
                        )
                        .wrap(),
                    );
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("恢复").clicked() {
                        restore = true;
                    }
                    if ui.button("丢弃").clicked() {
                        discard = true;
                    }
                });
            });
        if restore && !self.device_locked_for_project("恢复自动保存") {
            if let Some(project) = self.recovery.take() {
                self.project_service.clear_autosave();
                self.apply_project(project);
                self.project_path = None;
                // 恢复的内容尚无对应项目文件：强制标记为未保存，提示用户保存
                self.saved_light = None;
                self.dirty = true;
                self.status = "已恢复自动保存的工作（尚未保存到项目文件）".into();
                self.push_log("[项目] 已恢复自动保存".into());
            }
        }
        if discard {
            self.recovery = None;
            self.project_service.clear_autosave();
            // 丢弃后回到默认新项目：以当前状态重建保存基准，
            // 否则启动期间字库加载引起的状态变化会一直显示“未命名*”
            let light = self.snapshot_light();
            self.saved_light = Some(light.clone());
            self.last_light = light;
            self.dirty = false;
            self.status = "已丢弃自动保存".into();
            self.push_log("[项目] 已丢弃自动保存".into());
        }
    }

    /// 未保存修改确认框：保存 / 不保存 / 取消。
    fn confirm_action_modal(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm_action.clone() else {
            return;
        };
        let mut choice: u8 = 0; // 0 未选 / 1 保存 / 2 不保存 / 3 取消
        egui::Modal::new(egui::Id::new("confirm_action_modal"))
            .backdrop_color(egui::Color32::from_black_alpha(120))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label(egui::RichText::new("未保存的修改").strong().size(16.0));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(format!(
                        "当前项目有未保存的修改，是否保存后再{}？",
                        action.description()
                    ))
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("保存").clicked() {
                        choice = 1;
                    }
                    if ui.button("不保存").clicked() {
                        choice = 2;
                    }
                    if ui.button("取消").clicked() {
                        choice = 3;
                    }
                });
            });
        match choice {
            1 => {
                let action = self.confirm_action.clone();
                if let Some(action) = action {
                    if self.request_save(false, Some(action)) {
                        self.confirm_action = None;
                    }
                }
            }
            2 => {
                if let Some(action) = self.confirm_action.take() {
                    self.perform_action(ctx, action);
                }
            }
            3 => {
                self.confirm_action = None;
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------------
    // 后台设备任务：连接 / 断开 / 命令（含下发作业）
    // -----------------------------------------------------------------------------

    fn device_busy(&self) -> bool {
        self.device_rx.is_some()
    }

    fn spawn_connect(&mut self, target: ConnectTarget) {
        if self.device_busy() {
            return;
        }
        // 丢弃可能残留的失效会话，避免旧串口句柄继续占用端口
        if !self.connected {
            let _ = self.app.take_session();
        }
        let workspace = self.app.workspace.clone();
        let (events_tx, events_rx) = ps_app::event_channel();
        self.rx = Some(events_rx);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.device_rx = Some(rx);
        self.device_cancel = None;
        self.device_activity = Some("连接中");
        self.device_done_note = None;
        self.device_banner = None;
        self.status = "连接中…".into();
        self.rt.spawn(async move {
            // 打开串口、创建传输等可能阻塞的准备工作放到阻塞线程池
            let prepared =
                tokio::task::spawn_blocking(move || ConnectRequest::prepare(target, &workspace))
                    .await;
            let payload: DeviceTask = match prepared {
                Ok(Ok(request)) => match request.connect(events_tx).await {
                    Ok((session, info)) => (Some(session), Ok(DeviceOutcome::Connected(info))),
                    Err(e) => (None, Err(e.to_string())),
                },
                Ok(Err(e)) => (None, Err(e.to_string())),
                Err(e) => (None, Err(format!("连接准备任务失败：{e}"))),
            };
            let _ = tx.send(payload);
        });
    }

    /// 「连接」按钮入口：按当前连接方式组装目标并发起后台连接。
    fn request_connect(&mut self) {
        let target = match self.connect_mode {
            ConnectMode::Simulator => ConnectTarget::Simulator {
                firmware: self.firmware,
            },
            ConnectMode::Serial => {
                let port = self.serial_port.trim().to_string();
                if port.is_empty() {
                    self.status =
                        "请选择串口（可点击「刷新」重新枚举，或检查串口驱动/权限）".into();
                    return;
                }
                ConnectTarget::Serial {
                    port,
                    baud: self.serial_baud.max(1),
                    firmware: self.serial_firmware,
                }
            }
        };
        self.spawn_connect(target);
    }

    fn disconnect(&mut self) {
        if self.device_busy() {
            return;
        }
        self.pending_send = false;
        self.pending_send_ack = false;
        self.send_progress = None;
        let Some(session) = self.app.take_session() else {
            self.connected = false;
            self.device_banner = None;
            self.status = "已断开".into();
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.device_rx = Some(rx);
        self.device_cancel = None;
        self.device_activity = Some("断开中");
        self.device_done_note = None;
        self.rt.spawn(async move {
            let payload: DeviceTask = match session.disconnect().await {
                Ok(()) => (None, Ok(DeviceOutcome::Disconnected)),
                Err(e) => (None, Err(e.to_string())),
            };
            let _ = tx.send(payload);
        });
    }

    /// 把设备会话借给后台任务执行一条命令，结束后归还。
    fn spawn_device_command(&mut self, command: DeviceCommand) {
        if self.device_busy() {
            return;
        }
        let Some(mut session) = self.app.take_session() else {
            self.status = "未连接设备".into();
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.device_rx = Some(rx);
        self.device_cancel = Some(session.cancel_flag());
        self.device_activity = Some(match &command {
            DeviceCommand::Jog { .. } => "点动中",
            DeviceCommand::Home => "回零中",
            DeviceCommand::ApplySettings => "写入设置中",
            DeviceCommand::SendRaw(_) => "发送命令中",
            DeviceCommand::SendJob(_) => "下发中",
        });
        self.device_done_note = if matches!(&command, DeviceCommand::ApplySettings) {
            let p = &self.app.workspace.profile;
            Some(format!(
                "机器设置已写入：笔抬起位置 {} / 落下位置 {}（{}，笔控 {}）",
                p.pen_up_pos,
                p.pen_down_pos,
                firmware_label(p.firmware),
                pen_mode_label(p.pen_mode)
            ))
        } else {
            None
        };
        if matches!(&command, DeviceCommand::SendJob(_)) {
            self.app.state = SessionState::Sending;
            self.status = "下发中…".into();
        }
        self.rt.spawn(async move {
            let payload: DeviceTask = match session.execute(command).await {
                Ok(DeviceResult::Done) => (Some(session), Ok(DeviceOutcome::Done)),
                Ok(DeviceResult::Job(outcome)) => (Some(session), Ok(DeviceOutcome::Job(outcome))),
                Err(e) => (Some(session), Err(e.to_string())),
            };
            let _ = tx.send(payload);
        });
    }

    /// 「下发作业」按钮入口：预检有阻塞错误则拒绝；仅有告警时先弹确认框。
    fn request_send_job(&mut self) {
        self.try_send_job(false);
    }

    /// 统一下发入口。`allow_warnings == true` 表示用户已确认预检告警。
    fn try_send_job(&mut self, allow_warnings: bool) {
        if self.device_busy() {
            return;
        }
        if self.validation_dirty || self.validation_workspace != self.app.workspace {
            self.refresh_validation();
        }
        if let Some(v) = &self.validation {
            if v.is_blocking() {
                self.status = format!("预检未通过：{}", v.blocking_summary());
                self.pending_send = false;
                self.pending_send_ack = false;
                return;
            }
            if !allow_warnings && v.warnings().next().is_some() {
                self.confirm_send = true;
                return;
            }
        }
        let Some(job) = self.app.toolpath.clone() else {
            self.pending_send = true;
            self.pending_send_ack = allow_warnings;
            self.start_export_gcode();
            return;
        };
        self.pending_send = false;
        self.pending_send_ack = false;
        self.spawn_device_command(DeviceCommand::SendJob(job));
    }

    /// 导出完成且设备空闲后，执行此前排队的「下发作业」。
    fn flush_pending_send(&mut self) {
        if !self.pending_send || self.device_busy() || self.app.toolpath.is_none() {
            return;
        }
        if !self.connected {
            self.pending_send = false;
            self.pending_send_ack = false;
            return;
        }
        let ack = self.pending_send_ack;
        self.pending_send = false;
        self.pending_send_ack = false;
        // 重新走统一预检入口：未确认的告警会再次弹出确认框
        self.try_send_job(ack);
    }

    fn poll_device(&mut self) {
        let polled = match self.device_rx.as_mut() {
            None => return,
            Some(rx) => match rx.try_recv() {
                Ok(payload) => Ok(Some(payload)),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Ok(None),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => Err(()),
            },
        };

        match polled {
            Ok(None) => {}
            Ok(Some((session, outcome))) => {
                self.device_rx = None;
                self.device_cancel = None;
                self.device_activity = None;
                self.send_progress = None;
                let done_note = self.device_done_note.take();
                // 连接成功时把会话（含自动识别出的固件与重建档案）同步回工作区；
                // 普通命令结束只归还会话，不覆盖用户期间编辑的机器档案。
                let connected_profile = match &outcome {
                    Ok(DeviceOutcome::Connected(_)) => {
                        session.as_ref().map(|session| session.profile().clone())
                    }
                    _ => None,
                };
                if let Some(session) = session {
                    self.app.restore_session(session);
                }
                if let Some(mut profile) = connected_profile {
                    // 保留连接握手期间用户在机器面板编辑的字段（笔控/功率/安全限位）
                    profile.pen_mode = self.app.workspace.profile.pen_mode;
                    profile.laser_power = self.app.workspace.profile.laser_power;
                    profile.limits = self.app.workspace.profile.limits;
                    self.app.workspace.profile = profile;
                    self.validation_dirty = true;
                }
                match outcome {
                    Ok(DeviceOutcome::Connected(info)) => {
                        self.connected = true;
                        self.firmware = info.firmware;
                        let banner = format!(
                            "{} {}",
                            info.firmware.as_str(),
                            info.version.as_deref().unwrap_or("(未知版本)")
                        );
                        self.device_banner = Some(banner.clone());
                        self.status = format!("已连接：{banner}");
                        if let Some(port) = &self.app.workspace.profile.port {
                            self.serial_port = port.clone();
                        }
                        self.serial_baud = self.app.workspace.profile.baud;
                    }
                    Ok(DeviceOutcome::Disconnected) => {
                        self.connected = false;
                        self.device_banner = None;
                        self.rx = None;
                        self.app.state = SessionState::Idle;
                        self.status = "已断开".into();
                    }
                    Ok(DeviceOutcome::Done) => {
                        let msg = done_note.unwrap_or_else(|| "设备操作完成".into());
                        self.status = msg.clone();
                        if msg.starts_with("机器设置已写入") {
                            self.push_log(format!("[信息] {msg}"));
                        }
                    }
                    Ok(DeviceOutcome::Job(outcome)) => {
                        self.app.state = if outcome == JobOutcome::Completed {
                            SessionState::Preview
                        } else {
                            SessionState::Idle
                        };
                        self.status = format!("作业结束：{}", outcome_label(outcome));
                    }
                    Err(e) => {
                        self.app.state = SessionState::Failed;
                        self.app.last_error = Some(e.clone());
                        if self.app.is_connected() {
                            if is_io_failure(&e) {
                                // 传输层 I/O 失败多半是串口热拔出/掉线：释放失效会话/事件通道并降级为未连接
                                self.connected = false;
                                self.device_banner = None;
                                self.rx = None;
                                let _ = self.app.take_session();
                                self.app.state = SessionState::Idle;
                                self.status = format!("设备连接中断：{e}");
                                self.push_log(format!("[断开] {e}"));
                            } else {
                                self.status = format!("设备操作失败：{e}");
                            }
                        } else if self.connected {
                            // 断开任务失败：会话已释放，但向用户说明关闭错误
                            self.connected = false;
                            self.device_banner = None;
                            self.rx = None;
                            self.status = format!("断开失败：{e}");
                        } else {
                            self.connected = false;
                            self.status = format!("连接失败：{e}");
                            self.push_log(format!("[连接失败] {e}"));
                        }
                    }
                }
                // 若此前因设备忙碌暂存了「下发作业」，设备空闲后继续
                self.flush_pending_send();
            }
            Err(()) => {
                // 后台任务异常退出（会话已丢失）
                self.device_rx = None;
                self.device_cancel = None;
                self.device_activity = None;
                self.connected = false;
                self.device_banner = None;
                self.app.state = SessionState::Failed;
                self.status = "设备任务异常结束".into();
                self.flush_pending_send();
            }
        }
    }

    /// 取回后台排版 / 导出结果（每帧调用；矢量画布不再需要位图页渲染）。
    fn poll_worker(&mut self) {
        let outcomes = self.worker.poll();
        if outcomes.is_empty() {
            return;
        }
        self.validation_dirty = true;
        for outcome in outcomes {
            match outcome {
                WorkerOutcome::Preview { generation, result } => {
                    if generation != self.preview_gen {
                        continue; // 过期任务的结果直接丢弃
                    }
                    self.preview_pending = false;
                    match result {
                        Ok(artwork) => {
                            self.page_count = artwork.pages.len();
                            self.preview_page = 0;
                            self.status = format!(
                                "预览已更新：{} 页 / {} 笔画",
                                artwork.pages.len(),
                                artwork.stroke_count()
                            );
                            let arc = Arc::new(artwork);
                            self.app.apply_artwork((*arc).clone());
                            self.artwork = Some(arc);
                            self.artwork_gen = generation;
                            self.page_stats = None;
                        }
                        Err(e) => {
                            self.artwork = None;
                            self.artwork_gen = 0;
                            self.page_count = 0;
                            self.page_stats = None;
                            self.app.state = SessionState::Failed;
                            self.app.last_error = Some(e.clone());
                            self.status = format!("处理失败：{e}");
                        }
                    }
                }
                WorkerOutcome::Gcode {
                    generation,
                    request,
                    result,
                } => {
                    if generation != self.preview_gen || self.gcode_export_id != Some(request) {
                        continue; // 过期/已被新预览或新导出取代
                    }
                    self.gcode_export_id = None;
                    match result {
                        Ok(export) => {
                            let lines = export.gcode.lines().count();
                            let bytes = export.gcode.len();
                            self.app.apply_export(export.toolpath, export.gcode);
                            match export.write_result {
                                Ok(_) => {
                                    self.status = format!(
                                        "已导出 {}（{} 行 / {} 字节）",
                                        export.out_path.display(),
                                        lines,
                                        bytes
                                    )
                                }
                                Err(e) => self.status = format!("导出失败：{e}"),
                            }
                            self.flush_pending_send();
                        }
                        Err(e) => {
                            // 排版/规划失败：没有可用 Toolpath，不得下发
                            self.pending_send = false;
                            self.pending_send_ack = false;
                            self.app.invalidate_toolpath();
                            self.app.state = SessionState::Failed;
                            self.app.last_error = Some(e.clone());
                            self.status = format!("导出失败：{e}");
                        }
                    }
                }
                WorkerOutcome::Png {
                    generation,
                    request,
                    result,
                } => {
                    if generation != self.preview_gen || self.png_export_id != Some(request) {
                        continue;
                    }
                    self.png_export_id = None;
                    match result {
                        Ok((path, bytes)) => {
                            self.status = format!("已导出 {}（{} 字节）", path.display(), bytes)
                        }
                        Err(e) => self.status = format!("导出失败：{e}"),
                    }
                }
            }
        }
    }

    fn pump_events(&mut self) {
        let Some(mut rx) = self.rx.take() else { return };
        let mut closed = false;
        loop {
            match rx.try_recv() {
                Ok(event) => match event {
                    MachineEvent::CommandSent(line) => self.push_log(format!(">>> {line}")),
                    MachineEvent::Response(raw) => self.push_log(format!("<<< {raw}")),
                    MachineEvent::Error(e) => self.push_log(format!("[错误] {e}")),
                    MachineEvent::Resend(n) => self.push_log(format!("[重发] {n}")),
                    MachineEvent::Info(s) => self.push_log(format!("[信息] {s}")),
                    MachineEvent::Progress { sent, total } => {
                        self.status = format!("下发中：{sent}/{total}");
                        self.send_progress = Some((sent, total));
                        // 设备进度映射到模拟时间线（可选联动）：按已发/总数比例推进光标
                        if sent <= total {
                            if let Some(sim) = &self.simulation {
                                if total > 0 && sim.total_secs > 0.0 {
                                    let frac = (sent as f64 / total as f64).clamp(0.0, 1.0);
                                    self.sim_cursor =
                                        (sim.total_secs * frac).clamp(0.0, sim.total_secs);
                                    self.sim_mode = true;
                                    self.sim_play = false;
                                }
                            }
                        }
                    }
                    MachineEvent::JobFinished(outcome) => {
                        self.send_progress = None;
                        self.status = format!("作业结束：{}", outcome_label(outcome));
                        self.push_log(format!("[完成] {}", outcome_label(outcome)));
                    }
                    MachineEvent::Connected { firmware, .. } => {
                        self.connected = true;
                        self.status = format!("已连接：{}", firmware.as_str());
                    }
                    MachineEvent::Disconnected => {
                        self.connected = false;
                        self.send_progress = None;
                    }
                    MachineEvent::Status { state, .. } => {
                        self.status = format!("设备状态：{state}")
                    }
                    MachineEvent::Ok => {}
                },
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        if !closed {
            self.rx = Some(rx);
        } else if self.connected && !self.device_busy() {
            // 非显式断开/操作期间通道关闭：事件通道已失效，释放残留会话与句柄
            self.connected = false;
            self.device_banner = None;
            let _ = self.app.take_session();
            self.app.state = SessionState::Idle;
            self.status = "设备连接已断开：事件通道已关闭（串口可能被拔出）".into();
            self.push_log("[断开] 设备事件通道已关闭".into());
        }
    }
}

fn outcome_label(outcome: JobOutcome) -> &'static str {
    match outcome {
        JobOutcome::Completed => "已完成",
        JobOutcome::Cancelled => "已取消",
        JobOutcome::Failed => "失败",
    }
}

impl eframe::App for PlotSmithApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump_events();
        self.poll_device();
        self.poll_worker();
        self.poll_serial_ports();
        self.poll_project_io(ctx);
        self.poll_font_scan();
        self.handle_close_request(ctx);
        self.handle_shortcuts(ctx);
        if self.validation_dirty || self.validation_workspace != self.app.workspace {
            self.refresh_validation();
        }
        self.tick_simulation(ctx);
        // 后台任务进行中保持刷新，及时呈现进度与完成状态
        if self.preview_pending
            || self.device_busy()
            || self.worker.has_in_flight()
            || self.serial_ports_rx.is_some()
            || self.project_io_rx.is_some()
            || self.font_scan_rx.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        self.handle_drops(ctx);

        // 页面切换检测：回到排版页时把中栏滚动复位到顶部，
        // 避免从机器/画布页返回后停在旧位置导致误点参数；
        // 进入预览页时无条件重新「适应页面」，不沿用上次的缩放/平移
        if self.last_page != self.page {
            self.last_page = self.page;
            match self.page {
                Page::Compose => self.compose_scroll_reset = true,
                Page::Canvas => {
                    self.canvas.request_fit();
                    self.mini_canvas.request_fit();
                }
                _ => {}
            }
        }

        // 加载新文件后自动刷新预览
        if self.tab.needs_file() {
            let sig = self.tabs.file_data.as_ref().map(|d| d.len());
            if sig.is_some() && sig != self.last_file_sig {
                self.last_file_sig = sig;
                self.refresh_preview();
            }
        }

        // 顶部：品牌 + 项目文件动作；功能页面由左侧导航栏切换
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| self.top_bar(ui));

        // 底部状态栏
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| self.status_bar(ui));

        // 左侧一级导航：排版 / 预览画布 / 机器 发送 / 设置
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(188.0)
            .show(ctx, |ui| self.nav_rail(ui));

        // 主内容：一次只呈现一个页面，降低单屏信息密度
        egui::CentralPanel::default().show(ctx, |ui| match self.page {
            Page::Compose => self.compose_page(ui),
            Page::Canvas => self.canvas_page(ui),
            Page::Machine => self.machine_page(ui),
            Page::Settings => self.settings_page(ui),
        });

        // 预检告警确认框：存在非阻塞告警时，需要用户显式确认才会下发
        if self.confirm_send {
            let mut confirm = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::new("confirm_send_modal"))
                .backdrop_color(egui::Color32::from_black_alpha(120))
                .show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.label(egui::RichText::new("预检警告").strong().size(16.0));
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new("作业预检存在以下告警（不会阻止下发），仍然要下发吗？")
                            .wrap(),
                    );
                    ui.add_space(4.0);
                    if let Some(v) = &self.validation {
                        for issue in v.warnings() {
                            ui.add(egui::Label::new(format!("⚠ {}", issue.message)).wrap());
                        }
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("仍然下发").clicked() {
                            confirm = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if confirm {
                self.confirm_send = false;
                self.try_send_job(true);
            }
            if cancel {
                self.confirm_send = false;
            }
        }

        // 项目状态：dirty 判定、自动保存、标题栏、启动恢复与关闭前确认弹窗
        self.tick_project(ctx);
        self.recovery_modal(ctx);
        self.font_guide_modal(ctx);
        self.confirm_action_modal(ctx);
        self.export_confirm_modal(ctx);
        self.poll_update(ctx);
    }
}

impl PlotSmithApp {
    /// 后台检查新版本（结果在设置页内联展示，不弹模态窗口、不阻塞主界面）。
    fn check_update(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.update.rx = Some(rx);
        self.update.busy = Some("正在检查更新…");
        self.update.manifest = None;
        self.update.installed = false;
        self.update.error = false;
        self.update.message = "正在检查更新（最长等待 10 秒）…".into();
        let current = ps_core::version();
        std::thread::spawn(move || {
            let result = ps_update::Updater::new()
                .check()
                .map_err(|e| ps_update::friendly_error(&e, current));
            let _ = tx.send(UpdateEvent::Checked(result));
        });
    }

    /// 后台下载并安装已发现的更新。
    fn install_update(&mut self) {
        let Some(manifest) = self.update.manifest.clone() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.update.rx = Some(rx);
        self.update.busy = Some("正在下载并安装…");
        self.update.error = false;
        self.update.message = format!("正在下载 {}…", manifest.version);
        let current = ps_core::version();
        std::thread::spawn(move || {
            let result = ps_update::Updater::new()
                .install(&manifest)
                .map_err(|e| ps_update::friendly_error(&e, current));
            let _ = tx.send(UpdateEvent::Installed(result));
        });
    }

    /// 取回后台更新任务的结果。
    fn poll_update(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(rx) = self.update.rx.as_ref() {
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            self.update.rx = None;
            self.update.busy = None;
            match event {
                UpdateEvent::Checked(Ok(Some(manifest))) => {
                    self.update.error = false;
                    self.update.message = format!(
                        "发现新版本 {}（当前 {}）。",
                        manifest.version,
                        ps_core::version()
                    );
                    self.update.manifest = Some(manifest);
                }
                UpdateEvent::Checked(Ok(None)) => {
                    self.update.error = false;
                    self.update.message = format!("已是最新版本（{}）。", ps_core::version());
                    self.update.manifest = None;
                }
                UpdateEvent::Checked(Err(err)) => {
                    self.update.error = true;
                    self.update.message = format!("检查更新失败：{err}");
                }
                UpdateEvent::Installed(Ok(outcome)) => {
                    self.update.error = false;
                    self.update.installed = true;
                    self.update.manifest = None;
                    self.update.message = format!("已安装 {}，重启后生效。", outcome.version);
                }
                UpdateEvent::Installed(Err(err)) => {
                    self.update.error = true;
                    self.update.message = format!("安装失败：{err}");
                }
            }
        }
        if self.update.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }
}

impl Drop for PlotSmithApp {
    fn drop(&mut self) {
        // 正常退出（关闭窗口/无修改直接关）时清除自动保存；崩溃（进程被杀、断电）不会走到这里，
        // 下次启动即可通过「恢复未保存的工作」找回。恢复弹窗尚未作答就退出时保留自动保存。
        self.exiting.store(true, Ordering::SeqCst);
        if self.recovery.is_none() && !self.recovery_pending {
            self.project_service.clear_autosave();
        }
    }
}
