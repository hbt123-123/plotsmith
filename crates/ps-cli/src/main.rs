//! `plotsmith` 命令行。
//!
//! 子命令：
//! - `version` / `help`
//! - `fonts <dir>`：列出字库目录中的 `.gfont`（标题、名称、字形数、版本、文件）
//! - `gcode <输入> -o <out.gcode>`：文本 → 排版 → G-code（支持四个固件方言）
//! - `render <输入> -o <out.png>`：文本 → 排版 → PNG 预览
//! - `sim [文件] --firmware grbl|marlin|kat|ebb`：把命令逐行喂给协议仿真器并打印应答
//! - `send <file.gcode> --port COM7`：经真实串口下发（需 `--features serial` 构建）
//! - `selfcheck [--runtime-dir DIR]`：资源与功能自检

use std::collections::HashMap;
use std::io::{BufWriter, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ps_app::AppService;
use ps_core::{
    Align, Artwork, EdgeParams, Firmware, GridParams, ImageMode, ImageParams, LayoutParams,
    LinesParams, PageTemplate, SourceInput, SquiggleParams, TableParams, TextParams,
    ThinningParams, VectorParams,
};
use ps_font::FontLibrary;
use ps_layout::CopyTemplate;
use ps_machine::testing::MockTransport;
use ps_machine::Transport;
use ps_storage::Defaults;

fn print_help() {
    let version = ps_core::version();
    println!(
        "PlotSmith {version}

用法:
  plotsmith <命令> [参数]

命令:
  version                                 显示版本
  fonts <dir>                             列出字库目录中的 .gfont
  gcode <输入> -o <out.gcode>             生成 G-code
  render <输入> -o <out.png>              渲染 PNG 预览
  sim [文件] [--firmware grbl] [--verbose]  用协议仿真器逐行应答（验证命令文本）
  send <file.gcode> --port COM7           经串口下发（需 --features serial 构建）
  selfcheck [--runtime-dir DIR]           资源与功能自检
  update [--check]                        检查并安装新版本（更新源指向 Git 仓库 Release）
  help                                    显示帮助

输入:
  文件路径 | `-` 从标准输入读取 | 其它字符串按字面文本处理
  按扩展名自动选择模式：png/jpg/bmp/gif/tif/webp→图像，svg/dxf→矢量，
  docx/xlsx/xlsm→表格（仅红字），csv/tsv→表格，json→誊写模板，
  含管道表格的 md/markdown→表格，其余→文字。也可用下方标志显式指定。
  形似路径（含 / \\ 或已知扩展名）但文件不存在时直接报错，不再当文字排版。

排版选项（gcode / render 共用）:
  --font-dir DIR        字库目录（默认自动查找 ./gcodeFonts、runtime/gcodeFonts）
  --font NAME           指定字库（名称 / 标题 / 文件名片段）
  --font-text           使用字库回退模式（FontText：逐字找可用字库）
  --page-size WxH       页面尺寸 mm（默认 209x296；--page WxH 为兼容别名）
  --left/--right/--top/--bottom MM   页边距（默认 31.8/31.8/25.4/25.4，不能为负）
  --font-size PCT       字号百分比（默认 95，须 > 0）
  --line-height K       行高倍率（1.0 ≈ 10mm 行高，默认 1.0，须 > 0）
  --spacing MM          字间距 mm（默认 0，不能为负；实际字距 = max(设定值, 最小安全字距)，
                        最小安全字距约为字高的 13%，默认页/95% 字号约 1.26mm；
                        字形之间与空格字符都适用该下限，故 0~1.26mm 排版结果相同）
  --align left|center|right|disperse 行对齐（默认 center；非法值报错，任何模式都校验）
  --first-indent MM / --hang-indent MM   首行 / 悬挂缩进（不能为负）

模式选项（显式覆盖自动检测）:
  --grid                格子排版：--rows N --cols N --row-gap MM --col-gap MM
  --table               表格排版：--cell-gap MM --no-grid --table-split-whitespace
                        （支持 docx/xlsx/xlsm/txt/md/csv/tsv；Markdown 管道表格按列解析，
                          单元格内的 \\| 视为字面竖线，紧凑分隔行 |-|-| 同样识别；
                          纯文本默认每行一列，需要按空白分列时加 --table-split-whitespace）
  --image-mode MODE     图像矢量化：edge|thinning|squiggle|lines
                        edge: --threshold 0..1 --turd N --thin --thin-thr 0..255
                        thinning: --smooth N --simplify PX --thin 0..255
                        squiggle: --lines-per-mm N --strength PX --detail PX --smooth PX --min/--max 0..255
                        lines: --lines-per-mm N --thin 0..255 --scan-mode horizontal|vertical|contour
                        共用: --max-size PX
  --vector              矢量导入：--simplify MM（不能为负） --curve-fit
  --template FILE       誊写模板 JSON（多文本框 + 缩进）；输入为 .json 文件时自动按模板解析
                        （.json 输入与 --table/--grid/--vector/--image-mode 互斥）

机器选项:
  --defaults FILE       读取 default.properties（默认自动查找 runtime/default.properties，否则内置默认；
                        显式指定但文件不存在或解析失败时报错）
  --firmware grbl|marlin|kat|ebb     覆盖固件方言
  --feed N / --jog N    覆盖走线 / 点动速度（mm/min）
  --start-gcode CODE / --end-gcode CODE   自定义起止代码（`;` 分隔多条）

render 选项:
  --width PX / --height PX           输出图尺寸（默认 900x1200；须为 1..16384 的正整数）
  --page-index N                     导出第 N 页（1 起；--page N 为兼容别名）
  --all-pages                        逐页导出全部页面（输出名追加 _p1/_p2…）

sim 选项:
  --verbose                          逐行打印 >>> / <<< 全部应答；大作业在真实终端受滚动渲染
                                     限制可能极慢（60k 行约数分钟），建议只在小样本上用
  --quiet                            兼容选项，与默认行为相同
  默认行为                           标准输出第一行为摘要，另外只打印「非 ok 应答」
                                     （error / 状态行 / 任何非 ok 内容都会显示），
                                     ok 应答只计数、在摘要里注明省略条数

说明:
  - 缺字不再静默跳过：stderr 打印缺字清单并以退出码 3 结束（加 --allow-missing 可仅告警），
    缺字位置在预览/PNG 中以占位框标出；
  - --font-text 回退时优先使用 --font 指定的主字库，全角标点只按相同码位回退；
  - 最小安全字距约为字高的 13%（默认页/95% 字号约 1.26mm），字间距 0~1.26mm 等效。"
    );
}

/// 解析命令行：`--key value` / `--key=value` / `--flag`（布尔）。
fn parse_args(args: &[String]) -> Result<(HashMap<String, String>, Vec<String>), String> {
    // 注意："thin" 不是纯布尔：edge 模式当开关，thinning/lines 模式需要 0..255 数值，
    // 因此走通用值路径（裸 --thin 在末尾时取值 "true"，edge 的 contains_key 仍可用）。
    const BOOL_FLAGS: &[&str] = &[
        "font-text",
        "help",
        "grid",
        "table",
        "vector",
        "no-grid",
        "table-split-whitespace",
        "curve-fit",
        "all-pages",
        "allow-missing",
        "check",
        "quiet",
        "verbose",
    ];
    const KNOWN_OPTS: &[&str] = &[
        "defaults",
        "firmware",
        "feed",
        "jog",
        "start-gcode",
        "end-gcode",
        "font-dir",
        "font",
        "font-text",
        "page",
        "page-size",
        "page-index",
        "left",
        "right",
        "top",
        "bottom",
        "template",
        "output",
        "o",
        "width",
        "height",
        "grid",
        "rows",
        "cols",
        "row-gap",
        "col-gap",
        "font-size",
        "table",
        "cell-gap",
        "no-grid",
        "table-split-whitespace",
        "align",
        "line-height",
        "spacing",
        "first-indent",
        "hang-indent",
        "image-mode",
        "turd",
        "threshold",
        "thin",
        "thin-thr",
        "smooth",
        "simplify",
        "detail",
        "strength",
        "min",
        "max",
        "lines-per-mm",
        "scan-mode",
        "max-size",
        "vector",
        "curve-fit",
        "runtime-dir",
        "port",
        "baud",
        "url",
        "check",
        "all-pages",
        "allow-missing",
        "quiet",
        "verbose",
        "help",
    ];
    let mut opts = HashMap::new();
    let mut positional = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        // 短选项：-o/--output 输出路径，-h，-V
        if arg == "-o" || arg == "--output" {
            let Some(value) = args.get(i + 1) else {
                return Err(format!("{arg} 缺少输出路径（用法：{arg} <文件>）"));
            };
            opts.insert("o".to_string(), value.clone());
            i += 2;
            continue;
        }
        if arg == "-h" {
            opts.insert("help".to_string(), "true".to_string());
            i += 1;
            continue;
        }
        if arg == "-V" {
            positional.insert(0, "--version".to_string());
            i += 1;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let key = rest.split_once('=').map(|(k, _)| k).unwrap_or(rest);
            if !KNOWN_OPTS.contains(&key) {
                return Err(format!(
                    "未知参数 --{key}（运行 `plotsmith help` 查看可用选项）"
                ));
            }
            if let Some((k, v)) = rest.split_once('=') {
                opts.insert(k.to_string(), v.to_string());
            } else if BOOL_FLAGS.contains(&rest) {
                opts.insert(rest.to_string(), "true".to_string());
            } else if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                opts.insert(rest.to_string(), args[i + 1].clone());
                i += 1;
            } else {
                opts.insert(rest.to_string(), "true".to_string());
            }
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((opts, positional))
}

fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.exists()).cloned()
}

/// 默认值：`--defaults` 优先（显式指定必须存在且可解析）；否则自动查找
/// `runtime/default.properties`；再否则内置默认。
fn load_defaults(opts: &HashMap<String, String>) -> Result<Defaults, String> {
    if let Some(path) = opts.get("defaults") {
        let p = Path::new(path);
        if !p.is_file() {
            return Err(format!("--defaults 指定的文件不存在: {path}"));
        }
        return Defaults::load(p).map_err(|e| format!("读取默认值 {path} 失败: {e}"));
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let mut candidates = vec![
        PathBuf::from("runtime/default.properties"),
        PathBuf::from("default.properties"),
        PathBuf::from("../runtime/default.properties"),
    ];
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("runtime/default.properties"));
        candidates.push(dir.join("../../../runtime/default.properties"));
    }
    Ok(match first_existing(&candidates) {
        Some(path) => Defaults::load(&path).unwrap_or_else(|_| Defaults::builtin()),
        None => Defaults::builtin(),
    })
}

fn find_font_dir(opts: &HashMap<String, String>) -> Option<PathBuf> {
    if let Some(dir) = opts.get("font-dir") {
        let p = PathBuf::from(dir);
        return if p.is_dir() { Some(p) } else { None };
    }
    // 环境变量 PLOTSMITH_FONT_DIR 优先于自动探测（便于脚本/安装包指定字库位置）
    if let Ok(dir) = std::env::var("PLOTSMITH_FONT_DIR") {
        let dir = dir.trim();
        if !dir.is_empty() {
            let p = PathBuf::from(dir);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    // GUI 记住的字库目录（数据目录 font_dir.json）
    let remembered =
        ps_app::ProjectService::new(ps_app::ProjectService::default_data_dir()).load_font_dir();
    if let Some(dir) = remembered {
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let mut candidates = vec![
        PathBuf::from("gcodeFonts"),
        PathBuf::from("fonts"),
        PathBuf::from("runtime/gcodeFonts"),
        PathBuf::from("../gcodeFonts"),
        PathBuf::from("../runtime/gcodeFonts"),
    ];
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("gcodeFonts"));
        candidates.push(dir.join("../../../runtime/gcodeFonts"));
    }
    first_existing(&candidates)
}

fn parse_align(text: &str) -> Result<Align, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "left" => Ok(Align::Left),
        "center" => Ok(Align::Center),
        "right" => Ok(Align::Right),
        "disperse" => Ok(Align::Disperse),
        other => Err(format!(
            "未知对齐 `{other}`（可选 left / center / right / disperse）"
        )),
    }
}

fn parse_firmware(text: &str) -> Result<Firmware, String> {
    Firmware::parse(text)
        .ok_or_else(|| format!("未知固件 `{text}`（可选 grbl / marlin / kat / ebb）"))
}

/// 组装应用与排版参数。
fn build_app(opts: &HashMap<String, String>) -> Result<(AppService, PageTemplate), String> {
    let defaults = load_defaults(opts)?;
    let mut app = AppService::with_defaults(&defaults);

    if let Some(fw) = opts.get("firmware") {
        let firmware = parse_firmware(fw)?;
        let name = app.workspace.profile.name.clone();
        let mut profile = ps_core::MachineProfile::for_firmware(firmware);
        profile.name = name;
        profile.feed_rate = app.workspace.profile.feed_rate;
        profile.jog_speed = app.workspace.profile.jog_speed;
        profile.tool_on_delay = app.workspace.profile.tool_on_delay;
        profile.tool_off_delay = app.workspace.profile.tool_off_delay;
        app.workspace.profile = profile;
    }
    if let Some(feed) = opts.get("feed") {
        let v: u32 = feed
            .parse()
            .map_err(|_| format!("--feed 需要整数: {feed}"))?;
        if v == 0 {
            return Err("--feed 必须大于 0（mm/min）".to_string());
        }
        app.workspace.profile.feed_rate = v;
        app.workspace.settings.feed_rate = v;
    }
    if let Some(jog) = opts.get("jog") {
        let v: u32 = jog.parse().map_err(|_| format!("--jog 需要整数: {jog}"))?;
        if v == 0 {
            return Err("--jog 必须大于 0（mm/min）".to_string());
        }
        app.workspace.profile.jog_speed = v;
        app.workspace.settings.jog_speed = v;
    }
    if let Some(code) = opts.get("start-gcode") {
        app.workspace.settings.start_gcode = code.clone();
    }
    if let Some(code) = opts.get("end-gcode") {
        app.workspace.settings.end_gcode = code.clone();
    }

    // 字库
    match find_font_dir(opts) {
        Some(dir) => {
            app.load_font_dir(&dir)
                .map_err(|e| format!("加载字库目录 {} 失败: {e}", dir.display()))?;
        }
        None => {
            if opts.contains_key("font-dir") {
                return Err(format!("--font-dir 指定的目录不存在: {}", opts["font-dir"]));
            }
        }
    }
    if let Some(name) = opts.get("font") {
        // 依次按 name、title、文件名片段匹配
        let library = &app.fonts;
        let matched = library
            .fonts
            .iter()
            .find(|f| f.name == *name || f.title == *name)
            .or_else(|| {
                library.fonts.iter().find(|f| {
                    f.path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .is_some_and(|file| file.contains(name.as_str()))
                })
            });
        match matched {
            Some(f) => app.font_name = Some(font_key(f)),
            None => {
                return Err(format!(
                    "未找到字库 `{name}`（可用 `plotsmith fonts <dir>` 查看）"
                ))
            }
        }
    }

    // 页面模板：--page-size 优先；--page 为兼容别名（WxH 为页面尺寸，纯整数留给 render 页码）
    let mut template = PageTemplate::default();
    let page_size_from_alias = opts
        .get("page")
        .filter(|v| v.contains(['x', 'X', '*']))
        .cloned();
    if let (Some(a), Some(b)) = (opts.get("page-size"), page_size_from_alias.as_ref()) {
        if a != b {
            return Err(format!(
                "--page-size {a} 与 --page {b} 冲突；只需指定一个页面尺寸"
            ));
        }
    }
    let page_size = opts.get("page-size").cloned().or(page_size_from_alias);
    if let Some(page) = page_size {
        let Some((w, h)) = page.split_once(['x', 'X', '*']) else {
            return Err(format!("--page-size 格式应为 WxH（如 209x296）: {page}"));
        };
        template.width = w.parse().map_err(|_| format!("无效页宽: {w}"))?;
        template.height = h.parse().map_err(|_| format!("无效页高: {h}"))?;
    } else if let Some(page) = opts.get("page") {
        if page.contains(['x', 'X', '*']) {
            if let Some((w, h)) = page.split_once(['x', 'X', '*']) {
                template.width = w.parse().map_err(|_| format!("无效页宽: {w}"))?;
                template.height = h.parse().map_err(|_| format!("无效页高: {h}"))?;
            }
        } else if page.parse::<usize>().is_err() {
            return Err(format!(
                "--page-size / --page 格式应为 WxH（如 209x296）: {page}"
            ));
        }
        // 纯整数由 render 子命令解释为页码（--page N / --page-index N）
    }
    let num = |key: &str, target: &mut f64| -> Result<(), String> {
        if let Some(v) = opts.get(key) {
            *target = v.parse().map_err(|_| format!("--{key} 需要数字: {v}"))?;
        }
        Ok(())
    };
    num("left", &mut template.left)?;
    num("right", &mut template.right)?;
    num("top", &mut template.top)?;
    num("bottom", &mut template.bottom)?;
    if !template.width.is_finite()
        || !template.height.is_finite()
        || template.width <= 0.0
        || template.height <= 0.0
    {
        return Err(format!(
            "页面尺寸必须为正数: {}×{} mm",
            template.width, template.height
        ));
    }
    for (name, value) in [
        ("left", template.left),
        ("right", template.right),
        ("top", template.top),
        ("bottom", template.bottom),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(format!("--{name} 边距不能为负数: {value}"));
        }
    }
    if template.left + template.right >= template.width
        || template.top + template.bottom >= template.height
    {
        return Err(format!(
            "页边距过大：内容区 {}×{} mm 必须为正",
            template.width - template.left - template.right,
            template.height - template.top - template.bottom
        ));
    }
    Ok((app, template))
}

/// CLI 作业：常规排版参数，或誊写模板。
#[derive(Debug)]
enum CliJob {
    Layout(LayoutParams),
    Template(CopyTemplate),
}

/// 校验模板至少有一个可绘制文本框且参数合法。
fn validate_template(tpl: &CopyTemplate, path: &str) -> Result<(), String> {
    let mut has_text = false;
    for (i, it) in tpl.items.iter().enumerate() {
        if it.text.trim().is_empty() {
            continue;
        }
        has_text = true;
        if !it.x.is_finite() || !it.y.is_finite() || !it.w.is_finite() || !it.h.is_finite() {
            return Err(format!("模板 {path} 的 items[{i}] 坐标/尺寸不是有效数字"));
        }
        if it.w <= 0.0 || it.h <= 0.0 {
            return Err(format!(
                "模板 {path} 的 items[{i}] 尺寸必须为正数: {}×{} mm",
                it.w, it.h
            ));
        }
        if !it.font_size.is_finite() || it.font_size <= 0.0 {
            return Err(format!(
                "模板 {path} 的 items[{i}] 字号必须大于 0: {}",
                it.font_size
            ));
        }
        if !it.line_height.is_finite() || it.line_height <= 0.0 {
            return Err(format!(
                "模板 {path} 的 items[{i}] 行高倍率必须大于 0: {}",
                it.line_height
            ));
        }
        if !it.letter_spacing.is_finite() || it.letter_spacing < 0.0 {
            return Err(format!(
                "模板 {path} 的 items[{i}] 字间距不能为负数: {}",
                it.letter_spacing
            ));
        }
    }
    if !has_text {
        return Err(format!(
            "模板 {path} 没有可绘制内容：items 为空或文本框缺少有效 text/尺寸"
        ));
    }
    Ok(())
}

/// 按显式标志或输入文件扩展名选择排版模式。
fn build_job(
    opts: &HashMap<String, String>,
    positional: &[String],
    template: PageTemplate,
) -> Result<CliJob, String> {
    if let Some(path) = opts.get("template") {
        let tpl = CopyTemplate::load(Path::new(path))
            .map_err(|e| format!("读取模板 {path} 失败: {e}"))?;
        validate_template(&tpl, path)?;
        return Ok(CliJob::Template(tpl));
    }

    let input_path = positional.first().map(Path::new);
    let ext = input_path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // 形似路径（含分隔符或已知扩展名）但文件不存在：直接报错。
    // 否则拼错的文件名会被当成字面文字排版，.json 模板作业会静默退化成一段文字。
    if let Some(arg) = positional.first() {
        if arg != "-" && input_path.is_some_and(|p| !p.is_file()) && looks_like_path(arg) {
            return Err(format!(
                "输入文件不存在: {arg}（若确实要写这段文字，请去掉扩展名/路径分隔符，或用 `-` 从标准输入读取）"
            ));
        }
    }

    let explicit_mode = ["table", "grid", "vector", "image-mode"]
        .into_iter()
        .find(|key| opts.contains_key(*key));

    // 直接传入 .json 文件且未带 --template：按誊写模板自动解析，绝不把 JSON 原文当文字渲染
    if ext == "json" {
        let label = positional.first().map(String::as_str).unwrap_or("输入");
        if let Some(mode) = explicit_mode {
            return Err(format!(
                "{label} 是誊写模板 JSON，不能与 --{mode} 同时使用（模板已决定排版方式）"
            ));
        }
        // 模板分支在表格模式判断之前返回，这里必须单独拦一次，否则该标志会被静默忽略
        if opts.contains_key("table-split-whitespace") {
            return Err(format!(
                "{label} 是誊写模板 JSON，不能与 --table-split-whitespace 同时使用（该选项仅用于表格模式）"
            ));
        }
        let Some(path) = input_path else {
            return Err(format!("{label} 不是可读取的模板文件"));
        };
        let tpl = CopyTemplate::load(path).map_err(|e| {
            format!(
                "JSON 输入 {} 按誊写模板解析失败: {e}（模板 JSON 需包含 items 数组）",
                path.display()
            )
        })?;
        validate_template(&tpl, &path.display().to_string())?;
        return Ok(CliJob::Template(tpl));
    }

    let numf = |key: &str, default: f32| -> Result<f32, String> {
        match opts.get(key) {
            Some(v) => v.parse().map_err(|_| format!("--{key} 需要数字: {v}")),
            None => Ok(default),
        }
    };
    let numu = |key: &str, default: u32| -> Result<u32, String> {
        match opts.get(key) {
            Some(v) => v.parse().map_err(|_| format!("--{key} 需要整数: {v}")),
            None => Ok(default),
        }
    };
    let numu8 = |key: &str, default: u8| -> Result<u8, String> {
        match opts.get(key) {
            Some(v) => v
                .parse()
                .map_err(|_| format!("--{key} 需要 0..255 整数: {v}")),
            None => Ok(default),
        }
    };
    let positive = |key: &str, v: f32| -> Result<f32, String> {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!("--{key} 必须大于 0: {v}"));
        }
        Ok(v)
    };
    let nonneg = |key: &str, v: f32| -> Result<f32, String> {
        if !v.is_finite() || v < 0.0 {
            return Err(format!("--{key} 不能为负数: {v}"));
        }
        Ok(v)
    };
    // 与模式无关的通用排版参数先统一校验：grid / 图像 / 矢量模式虽然不消费这些值，
    // 但手误（非法枚举报错、负值）必须在任何模式下都能被发现。
    if let Some(v) = opts.get("align") {
        parse_align(v)?;
    }
    if opts.contains_key("spacing") {
        nonneg("spacing", numf("spacing", 0.0)?)?;
    }
    if opts.contains_key("line-height") {
        positive("line-height", numf("line-height", 1.0)?)?;
    }
    for key in ["first-indent", "hang-indent"] {
        if opts.contains_key(key) {
            nonneg(key, numf(key, 0.0)?)?;
        }
    }

    // 表格类输入：docx/xlsx/xlsm/csv/tsv 直接按表格；md 仅当含管道表格时按表格
    let table_input = matches!(
        ext.as_str(),
        "docx" | "xlsx" | "xlsm" | "csv" | "tsv" | "tab"
    ) || (matches!(ext.as_str(), "md" | "markdown")
        && input_path.is_some_and(markdown_has_table));

    // 除 --table 之外的显式排版模式：一旦指定就不再按输入类型推断表格
    let explicit_layout = ["grid", "vector", "image-mode"]
        .into_iter()
        .find(|key| opts.contains_key(*key));
    // 「实际会进入表格分支」的条件，必须与下方分派顺序保持一致
    let table_mode = opts.contains_key("table") || (table_input && explicit_layout.is_none());

    // --table-split-whitespace 仅在表格模式生效：脱离表格模式时显式报错，
    // 而不是被静默忽略后按纯文字/格子排版（exit 0）
    if opts.contains_key("table-split-whitespace") && !table_mode {
        let detail = match explicit_layout {
            Some(mode) => format!("当前指定了 --{mode}，不会进入表格排版"),
            None => "请配合 --table 使用，或输入 docx/xlsx/xlsm/csv/tsv/md 表格文件".to_string(),
        };
        return Err(format!("--table-split-whitespace 仅用于表格模式：{detail}"));
    }

    // 显式模式标志优先
    if opts.contains_key("grid") {
        let rows = numu("rows", 20)?;
        let cols = numu("cols", 20)?;
        if rows == 0 || cols == 0 {
            return Err(format!("--rows / --cols 必须为正整数: {rows}×{cols}"));
        }
        return Ok(CliJob::Layout(LayoutParams::Grid(GridParams {
            page: template,
            rows,
            cols,
            row_gap: nonneg("row-gap", numf("row-gap", 2.9)?)?,
            col_gap: nonneg("col-gap", numf("col-gap", 0.0)?)?,
            font_size: positive("font-size", numf("font-size", 100.0)?)?,
        })));
    }
    if table_mode {
        return Ok(CliJob::Layout(LayoutParams::Table(TableParams {
            page: template,
            cell_gap: nonneg("cell-gap", numf("cell-gap", 0.0)?)?,
            draw_grid: !opts.contains_key("no-grid"),
            // 预留字段：排版引擎未消费，保持默认值
            background_alpha: 1.0,
            split_whitespace: opts.contains_key("table-split-whitespace"),
            font_size: positive("font-size", numf("font-size", 95.0)?)?,
            line_height: positive("line-height", numf("line-height", 1.0)?)?,
            align: match opts.get("align") {
                Some(s) => parse_align(s)?,
                None => Align::Left,
            },
        })));
    }
    if opts.contains_key("image-mode")
        || matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff" | "webp"
        )
    {
        let mode_name = opts.get("image-mode").map(|s| s.as_str()).unwrap_or("edge");
        let mode = match mode_name {
            "edge" => ImageMode::Edge(EdgeParams {
                denoise: numu("turd", 0)?,
                pdf_page: None,
                // 阈值与 0.1.10 保持一致：超出 0..1 时由渲染端钳制，不因历史脚本失败
                threshold: numf("threshold", 0.5)?,
                thin: opts.contains_key("thin"),
                thin_threshold: numu8("thin-thr", 127)?,
            }),
            "thinning" => ImageMode::Thinning(ThinningParams {
                smooth: nonneg("smooth", numf("smooth", 2.0)?)?,
                simplify: nonneg("simplify", numf("simplify", 0.015)?)?,
                gray_threshold: numu8("thin", 75)?,
            }),
            "squiggle" => ImageMode::Squiggle(SquiggleParams {
                lines_per_mm: positive("lines-per-mm", numf("lines-per-mm", 0.5)?)?,
                strength: nonneg("strength", numf("strength", 6.0)?)?,
                detail: positive("detail", numf("detail", 1.475)?)?,
                smooth: nonneg("smooth", numf("smooth", 130.5)?)?,
                brightness_min: numu8("min", 0)?,
                brightness_max: numu8("max", 255)?,
            }),
            "lines" => ImageMode::Lines(LinesParams {
                tool_size: positive("lines-per-mm", numf("lines-per-mm", 0.5)?)?,
                scan_mode: match opts
                    .get("scan-mode")
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                    .unwrap_or("horizontal")
                {
                    "horizontal" => ps_core::ScanMode::Horizontal,
                    "vertical" => ps_core::ScanMode::Vertical,
                    "contour" => ps_core::ScanMode::Contour,
                    other => {
                        return Err(format!(
                            "未知扫描方向 `{other}`（可选 horizontal / vertical / contour）"
                        ))
                    }
                },
                gray_threshold: numu8("thin", 153)?,
            }),
            other => {
                return Err(format!(
                    "未知 --image-mode `{other}`（edge/thinning/squiggle/lines）"
                ))
            }
        };
        let max_size = numu("max-size", 4000)?;
        if max_size == 0 {
            return Err("--max-size 必须为正整数（像素）".into());
        }
        return Ok(CliJob::Layout(LayoutParams::Image(ImageParams {
            page: template,
            max_size,
            mode,
        })));
    }
    if opts.contains_key("vector") || matches!(ext.as_str(), "svg" | "dxf") {
        return Ok(CliJob::Layout(LayoutParams::Vector(VectorParams {
            page: template,
            simplify_tolerance: nonneg("simplify", numf("simplify", 0.0)?)?,
            curve_fit: opts.contains_key("curve-fit"),
        })));
    }

    // 文字 / 字库回退
    let params = TextParams {
        page: template,
        font_size: positive("font-size", numf("font-size", 95.0)?)?,
        line_height: positive("line-height", numf("line-height", 1.0)?)?,
        letter_spacing: nonneg("spacing", numf("spacing", 0.0)?)?,
        align: match opts.get("align") {
            Some(s) => parse_align(s)?,
            None => Align::Center,
        },
        first_line_indent: nonneg("first-indent", numf("first-indent", 0.0)?)?,
        hanging_indent: nonneg("hang-indent", numf("hang-indent", 0.0)?)?,
    };
    let layout = if opts.contains_key("font-text") {
        LayoutParams::FontText(params)
    } else {
        LayoutParams::Text(params)
    };
    Ok(CliJob::Layout(layout))
}

/// 构造输入：存在的文件 → `File`（图像/矢量/文档/文本通用）；`-`/缺省 → stdin 文本；否则字面文本。
fn build_input(positional: &[String]) -> Result<SourceInput, String> {
    match positional.first().map(String::as_str) {
        None | Some("-") => {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("读取标准输入失败: {e}"))?;
            Ok(SourceInput::Text(buf))
        }
        Some(arg) => {
            let path = Path::new(arg);
            if path.is_file() {
                Ok(SourceInput::File(path.to_path_buf()))
            } else {
                Ok(SourceInput::Text(arg.to_string()))
            }
        }
    }
}

/// 已知的「文件型」扩展名：出现这些后缀但文件不存在时按错误处理。
const FILE_INPUT_EXTS: &[&str] = &[
    "json", "txt", "md", "markdown", "csv", "tsv", "tab", "docx", "xlsx", "xlsm", "svg", "dxf",
    "png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp",
];

/// 参数看起来像文件路径（含路径分隔符或已知扩展名）。
fn looks_like_path(arg: &str) -> bool {
    let ext = Path::new(arg)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    FILE_INPUT_EXTS.contains(&ext.as_str()) || arg.contains('/') || arg.contains('\\')
}

/// Markdown 文件是否含管道表格（用于 CLI 自动选择表格模式）。
fn markdown_has_table(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .map(|text| ps_layout::looks_like_markdown_table(&text))
        .unwrap_or(false)
}

/// 字库选择键：优先显示名（`title`，样本中唯一），为空时用文件名（不含扩展名）。
fn font_key(font: &ps_font::Gfont) -> String {
    if !font.title.is_empty() {
        return font.title.clone();
    }
    font.path
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|n| n.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| font.name.clone())
}

fn cmd_fonts(opts: &HashMap<String, String>, positional: &[String]) -> Result<(), String> {
    let dir = positional
        .first()
        .map(PathBuf::from)
        .or_else(|| opts.get("font-dir").map(PathBuf::from))
        .ok_or_else(|| "用法: plotsmith fonts <dir>".to_string())?;
    if !dir.is_dir() {
        return Err(format!("字库目录不存在：{}", dir.display()));
    }
    let (library, report) = FontLibrary::scan_dir_reporting(&dir).map_err(|e| e.to_string())?;
    if library.is_empty() {
        return Err(format!(
            "目录中没有可用的 .gfont 字库：{}（跳过/失败 {} 个）",
            dir.display(),
            report.len()
        ));
    }
    println!(
        "字库目录: {}（成功 {}，跳过/失败 {}）",
        dir.display(),
        library.len(),
        report.len()
    );
    for font in &library.fonts {
        let file = font
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("-");
        println!(
            "  {:<10}\t{:<12}\t{} glyphs\tv{}\t{}",
            font.name,
            font.title,
            font.glyph_count(),
            font.version,
            file
        );
    }
    for (path, err) in &report {
        println!("  [跳过] {}: {err}", path.display());
    }
    Ok(())
}

/// 读取文本类输入内容（用于空文本校验）。
fn source_text(input: &SourceInput) -> Result<String, String> {
    match input {
        SourceInput::Text(text) => Ok(text.clone()),
        SourceInput::File(path) => {
            std::fs::read_to_string(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))
        }
        SourceInput::Bytes { data, .. } => Ok(String::from_utf8_lossy(data).into_owned()),
    }
}

/// 校验文本/格子类输入非空（纯空白视为没有可绘制内容）。
fn validate_drawable(job: &CliJob, input: &SourceInput) -> Result<(), String> {
    match job {
        CliJob::Layout(LayoutParams::Text(_))
        | CliJob::Layout(LayoutParams::FontText(_))
        | CliJob::Layout(LayoutParams::Grid(_)) => {
            let text = source_text(input)?;
            if text.trim().is_empty() {
                return Err("没有可绘制内容：输入文本为空或仅包含空白".into());
            }
        }
        _ => {}
    }
    Ok(())
}

/// 打印缺字/回退诊断并计算退出码（缺字且未加 --allow-missing 时返回 3）。
fn report_layout_diagnostics(opts: &HashMap<String, String>, artwork: &Artwork) -> i32 {
    if !artwork.missing_glyphs.is_empty() {
        eprintln!(
            "plotsmith: 缺 {} 字：{}（已用占位框标出；可更换字库或使用 --font-text 字库回退）",
            artwork.missing_glyphs.len(),
            artwork.missing_summary()
        );
        if !opts.contains_key("allow-missing") {
            return 3;
        }
    }
    if !artwork.fallback_glyphs.is_empty() {
        eprintln!(
            "plotsmith: 已从其它字库回退 {} 字：{}",
            artwork.fallback_glyphs.len(),
            artwork.fallback_summary()
        );
    }
    0
}

fn cmd_gcode(opts: &HashMap<String, String>, positional: &[String]) -> Result<i32, String> {
    if opts.contains_key("page-index") {
        return Err(
            "--page-index 仅用于 render；gcode 的页面尺寸请使用 --page-size WxH（或 --page WxH）"
                .into(),
        );
    }
    if opts
        .get("page")
        .is_some_and(|v| !v.contains(['x', 'X', '*']) && v.parse::<usize>().is_ok())
    {
        return Err("--page 页码仅用于 render；gcode 的页面尺寸请使用 --page-size WxH".into());
    }
    let (mut app, template) = build_app(opts)?;
    let job = build_job(opts, positional, template)?;
    let input = build_input(positional)?;
    validate_drawable(&job, &input)?;
    if app.fonts.is_empty() {
        eprintln!("plotsmith: 未找到字库（用 --font-dir 指定 gcodeFonts 目录）");
    }
    let gcode = match job {
        CliJob::Layout(layout) => app
            .export_gcode(&input, &layout)
            .map_err(|e| format!("生成 G-code 失败: {e}"))?,
        CliJob::Template(tpl) => {
            let artwork = app
                .process_template(&tpl)
                .map_err(|e| format!("模板排版失败: {e}"))?;
            let toolpath = app.plan_artwork(&artwork);
            let text = app.export_artwork_gcode(&artwork);
            app.toolpath = Some(toolpath);
            app.last_gcode = Some(text.clone());
            text
        }
    };
    let out = opts
        .get("o")
        .or_else(|| opts.get("output"))
        .cloned()
        .unwrap_or_else(|| "out.gcode".to_string());
    std::fs::write(&out, gcode.as_bytes()).map_err(|e| format!("写入 {out} 失败: {e}"))?;
    let artwork = app.artwork.as_ref().expect("export 成功必有 artwork");
    let actions = app.toolpath.as_ref().map(|t| t.actions.len()).unwrap_or(0);
    let lines = gcode.lines().count();
    println!(
        "已生成 {out}：固件 {}，{} 页 / {} 笔画，{} 个动作，{} 行，{} 字节",
        app.workspace.profile.firmware.as_str(),
        artwork.pages.len(),
        artwork.stroke_count(),
        actions,
        lines,
        gcode.len()
    );
    Ok(report_layout_diagnostics(opts, artwork))
}

/// `--all-pages` 时给输出文件名追加 `_pN`。
fn page_output_path(out: &str, page_no: usize) -> String {
    let path = Path::new(out);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    let name = match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => format!("{stem}_p{page_no}.{ext}"),
        _ => format!("{stem}_p{page_no}"),
    };
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            parent.join(name).to_string_lossy().into_owned()
        }
        _ => name,
    }
}

/// 解析图像尺寸参数：必须为 1..=16384 的正整数（`-100`/`abc`/`0` 给出同一清晰错误）。
fn parse_dim(key: &str, raw: Option<&String>, default: u32) -> Result<u32, String> {
    let Some(raw) = raw else {
        return Ok(default);
    };
    let text = raw.trim();
    let value: i64 = text
        .parse()
        .map_err(|_| format!("--{key} 必须为正整数（1..=16384）: {text}"))?;
    if !(1..=16384).contains(&value) {
        return Err(format!("--{key} 必须为正整数（1..=16384）: {text}"));
    }
    Ok(value as u32)
}

fn cmd_render(opts: &HashMap<String, String>, positional: &[String]) -> Result<i32, String> {
    // 先校验输出尺寸，非法时不要排版/写文件
    let width = parse_dim("width", opts.get("width"), 900)?;
    let height = parse_dim("height", opts.get("height"), 1200)?;
    // 页码语法先校验，避免浪费排版时间
    let page_index_arg = opts.get("page-index");
    let page_alias_arg = opts.get("page").filter(|v| !v.contains(['x', 'X', '*']));
    if page_index_arg.is_some() && page_alias_arg.is_some() {
        return Err("--page-index 与 --page 页码不能同时指定".into());
    }
    // 记录用户实际使用的选项名，报错时不要把小写别名说成 --page-index
    let page_key = if page_index_arg.is_some() {
        "--page-index"
    } else {
        "--page"
    };
    let page_sel = match page_index_arg.or(page_alias_arg) {
        Some(v) => Some(
            v.trim()
                .parse::<usize>()
                .map_err(|_| format!("{page_key} 需要页码整数（从 1 开始）: {v}"))?,
        ),
        None => None,
    };
    let all_pages = opts.contains_key("all-pages");
    if all_pages && page_sel.is_some() {
        return Err("--page-index / --page 与 --all-pages 不能同时使用".into());
    }
    if let Some(p) = page_sel {
        if p == 0 {
            return Err(format!("{page_key} 页码从 1 开始: 0 无效"));
        }
    }

    let (mut app, template) = build_app(opts)?;
    let job = build_job(opts, positional, template)?;
    let input = build_input(positional)?;
    validate_drawable(&job, &input)?;
    let artwork = match job {
        CliJob::Layout(layout) => app
            .process(&input, &layout)
            .map_err(|e| format!("排版失败: {e}"))?,
        CliJob::Template(tpl) => app
            .process_template(&tpl)
            .map_err(|e| format!("模板排版失败: {e}"))?,
    };
    let out = opts
        .get("o")
        .or_else(|| opts.get("output"))
        .cloned()
        .unwrap_or_else(|| "out.png".to_string());
    let page_count = artwork.pages.len().max(1);
    if let Some(p) = page_sel {
        if p > page_count {
            return Err(format!(
                "{page_key} {p} 超出范围：共 {page_count} 页（页码从 1 开始）"
            ));
        }
    }
    let pages: Vec<usize> = if all_pages {
        (0..page_count).collect()
    } else {
        vec![page_sel.unwrap_or(1) - 1]
    };
    if !all_pages && page_sel.is_none() && page_count > 1 {
        eprintln!(
            "plotsmith: 共 {page_count} 页，仅导出第 1 页；使用 --page-index N 或 --all-pages 导出其余页"
        );
    }
    for &idx in &pages {
        let png = app
            .render_page_png(&artwork, idx, width, height)
            .map_err(|e| format!("渲染失败: {e}"))?;
        let target = if all_pages {
            page_output_path(&out, idx + 1)
        } else {
            out.clone()
        };
        std::fs::write(&target, &png).map_err(|e| format!("写入 {target} 失败: {e}"))?;
        if all_pages {
            println!(
                "已生成 {target}：{width}×{height}，第 {}/{} 页 / {} 笔画，{} 字节",
                idx + 1,
                page_count,
                artwork.pages[idx].strokes.len(),
                png.len()
            );
        } else {
            println!(
                "已生成 {target}：{width}×{height}，{page_count} 页 / {} 笔画，{} 字节（第 {} 页）",
                artwork.stroke_count(),
                png.len(),
                idx + 1
            );
        }
    }
    Ok(report_layout_diagnostics(opts, &artwork))
}

/// 读取并校验仿真脚本：拒绝空输入、二进制/非 UTF-8 文本。
fn decode_sim_script(bytes: &[u8], label: &str) -> Result<String, String> {
    if bytes.is_empty() {
        return Err(format!("没有可仿真的命令：{label} 为空（0 字节）"));
    }
    if bytes.contains(&0) {
        return Err(format!("{label} 不是 G-code 文本文件（包含二进制 0 字节）"));
    }
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|_| format!("{label} 不是 UTF-8 文本 G-code 文件"))?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(format!(
            "{label} 不是 G-code 文本文件（包含二进制控制字符）"
        ));
    }
    Ok(text)
}

/// 应答是否属于「正常确认」。默认摘要模式只省略这类应答，
/// 其余（error、状态行、告警等）一律打印，避免未来仿真器补上错误应答后被静默吞掉。
fn is_ok_response(resp: &str) -> bool {
    matches!(resp.trim(), "ok" | "OK")
}

fn cmd_sim(opts: &HashMap<String, String>, positional: &[String]) -> Result<(), String> {
    let firmware = opts
        .get("firmware")
        .map(|s| parse_firmware(s))
        .transpose()?
        .unwrap_or(Firmware::Grbl);
    let verbose = opts.contains_key("verbose");
    let script = match positional.first().map(String::as_str) {
        None | Some("-") => {
            let mut buf = Vec::new();
            std::io::stdin()
                .read_to_end(&mut buf)
                .map_err(|e| format!("读取标准输入失败: {e}"))?;
            decode_sim_script(&buf, "标准输入")?
        }
        Some(path) => {
            let p = Path::new(path);
            if !p.is_file() {
                return Err(format!("仿真输入文件不存在: {path}"));
            }
            let bytes = std::fs::read(p).map_err(|e| format!("读取 {path} 失败: {e}"))?;
            decode_sim_script(&bytes, path)?
        }
    };
    let command_total = script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(';') && !line.starts_with('#'))
        .count();
    if command_total == 0 {
        return Err("没有可仿真的命令：输入为空或仅包含注释".into());
    }
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let mut transport: Box<dyn Transport> = match firmware {
            Firmware::Grbl => Box::new(MockTransport::grbl()),
            Firmware::Marlin => Box::new(MockTransport::marlin()),
            Firmware::Kat => Box::new(MockTransport::kat()),
            Firmware::Ebb => Box::new(MockTransport::ebb()),
        };
        let mut commands = 0usize;
        let mut responses = 0usize;
        // 默认（摘要）模式下被省略的 ok 应答条数：error / 状态行等一律照常打印
        let mut suppressed = 0usize;
        let write_err = |e: std::io::Error| format!("写入标准输出失败: {e}");
        let stderr_is_tty = std::io::stderr().is_terminal();
        let stdout_is_tty = std::io::stdout().is_terminal();
        // 逐行模式在真实终端受滚动渲染限制（与程序无关），大作业先给一次明确提示
        if verbose && stdout_is_tty && command_total > 2000 {
            eprintln!(
                "plotsmith: 提示：{command_total} 条命令逐行输出在终端可能非常慢（瓶颈在终端渲染），\
                 建议改用默认摘要模式，或把输出重定向到文件"
            );
        }
        let stdout = std::io::stdout();
        let mut out = BufWriter::with_capacity(64 * 1024, stdout.lock());
        for raw in script.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if verbose {
                writeln!(out, ">>> {line}").map_err(write_err)?;
            }
            transport
                .write_line(line)
                .await
                .map_err(|e| e.to_string())?;
            commands += 1;
            // 内存仿真器写入后应答已同步排队：立即排空，无需逐行等待超时
            while let Some(resp) = transport.try_read_line() {
                if verbose || !is_ok_response(&resp) {
                    writeln!(out, "<<< {resp}").map_err(write_err)?;
                } else {
                    suppressed += 1;
                }
                responses += 1;
            }
            // 逐行模式：每 200 行批量落盘，避免每行一次系统调用；真实终端额外每 1 万条报进度
            if verbose && commands % 200 == 0 {
                out.flush().map_err(write_err)?;
                if stderr_is_tty && commands % 10_000 == 0 {
                    eprintln!("plotsmith: 仿真进度 {commands}/{command_total}");
                }
            }
        }
        out.flush().map_err(write_err)?;
        drop(out);
        if verbose || suppressed == 0 {
            println!("仿真完成：{firmware:?} 应答 {responses} 行 / 命令 {commands} 条");
        } else {
            println!(
                "仿真完成：{firmware:?} 应答 {responses} 行 / 命令 {commands} 条（省略 {suppressed} 条 ok 应答，加 --verbose 查看全部）"
            );
        }
        if responses == 0 {
            eprintln!(
                "plotsmith: 警告：{commands} 条命令没有任何应答行，传输可能不支持同步读取（try_read_line）"
            );
        }
        Ok::<(), String>(())
    })
}

#[cfg(feature = "serial")]
fn cmd_send(opts: &HashMap<String, String>, positional: &[String]) -> Result<(), String> {
    use ps_app::event_channel;
    use ps_machine::SerialTransport;

    let file = positional.first().ok_or_else(|| {
        "用法: plotsmith send <file.gcode> --port COM7 [--baud 115200]".to_string()
    })?;
    let port = opts
        .get("port")
        .ok_or_else(|| "缺少 --port（如 COM7 或 /dev/ttyUSB0）".to_string())?;
    let (mut app, _layout) = build_app(opts)?;
    let baud: u32 = opts
        .get("baud")
        .map(|s| s.parse())
        .transpose()
        .map_err(|_| "--baud 需要整数".to_string())?
        .unwrap_or(app.workspace.profile.baud);
    let script = std::fs::read_to_string(file).map_err(|e| format!("读取 {file} 失败: {e}"))?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let transport =
            SerialTransport::open(port, baud).map_err(|e| format!("打开串口 {port} 失败: {e}"))?;
        let (tx, mut rx) = event_channel();
        let pump = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    ps_machine::MachineEvent::CommandSent(l) => println!(">>> {l}"),
                    ps_machine::MachineEvent::Response(r) => println!("<<< {r}"),
                    ps_machine::MachineEvent::Progress { sent, total }
                        if sent % 50 == 0 || sent == total =>
                    {
                        println!("[进度] {sent}/{total}");
                    }
                    ps_machine::MachineEvent::JobFinished(outcome) => {
                        println!("[完成] {outcome:?}")
                    }
                    _ => {}
                }
            }
        });
        let info = app
            .connect(Box::new(transport), tx)
            .await
            .map_err(|e| e.to_string())?;
        println!("已连接：{} 版本 {:?}", info.firmware.as_str(), info.version);
        // 文件已是完整 G-code 程序：逐行原样发送（不走 run_job 的 begin/end 包装）
        for line in script.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            app.send_raw(line)
                .await
                .map_err(|e| format!("发送 `{line}` 失败: {e}"))?;
        }
        let _ = app.disconnect().await;
        let _ = pump.await;
        Ok::<(), String>(())
    })
}

#[cfg(not(feature = "serial"))]
fn cmd_send(_opts: &HashMap<String, String>, _positional: &[String]) -> Result<(), String> {
    Err("当前构建未启用真实串口支持；请用 `cargo build -p ps-cli --features serial` 重新构建，或先用 `plotsmith sim` 通过内置仿真器验证。".to_string())
}

fn discover_runtime_dir(opts: &HashMap<String, String>) -> Option<PathBuf> {
    if let Some(dir) = opts.get("runtime-dir") {
        return Some(PathBuf::from(dir));
    }
    let candidates = vec![
        PathBuf::from("runtime"),
        PathBuf::from("../runtime"),
        PathBuf::from("../../runtime"),
    ];
    first_existing(&candidates)
}

/// `plotsmith update [--check] [--url URL]`：检查并安装新版本。
fn cmd_update(opts: &HashMap<String, String>) -> Result<(), String> {
    let updater = match opts.get("url") {
        Some(url) => ps_update::Updater::with_endpoint(url.clone()),
        None => ps_update::Updater::new(),
    };
    println!("当前版本：{}", ps_core::version());
    println!("更新源：{}", updater.endpoint());
    let manifest = updater.check().map_err(|e| e.to_string())?;
    let Some(manifest) = manifest else {
        println!("已是最新版本。");
        return Ok(());
    };
    println!("发现新版本：{}", manifest.version);
    if !manifest.pub_date.trim().is_empty() {
        println!("发布时间：{}", manifest.pub_date);
    }
    if !manifest.notes.trim().is_empty() {
        println!("更新说明：\n{}", manifest.notes.trim());
    }
    if opts.contains_key("check") {
        return Ok(());
    }
    println!("正在下载并安装…");
    let outcome = updater.install(&manifest).map_err(|e| e.to_string())?;
    println!("已安装 {}：", outcome.version);
    for path in &outcome.binaries {
        println!("  {}", path.display());
    }
    println!("重新启动程序后生效。");
    Ok(())
}

fn cmd_selfcheck(opts: &HashMap<String, String>) -> i32 {
    let mut failures = 0usize;
    let mut report = |ok: bool, label: &str, detail: &str| {
        if ok {
            println!("[ok]   {label:<26} {detail}");
        } else {
            println!("[FAIL] {label:<26} {detail}");
            failures += 1;
        }
    };

    println!("== PlotSmith selfcheck {} ==", ps_core::version());

    // 1) 默认值
    let runtime_dir = discover_runtime_dir(opts);
    let defaults_path = runtime_dir.as_ref().map(|d| d.join("default.properties"));
    let defaults = match defaults_path.as_ref().filter(|p| p.is_file()) {
        Some(path) => match Defaults::load(path) {
            Ok(d) => {
                report(true, "defaults", &format!("读取 {}", path.display()));
                d
            }
            Err(e) => {
                report(
                    false,
                    "defaults",
                    &format!("{} 解析失败: {e}（改用内置默认）", path.display()),
                );
                Defaults::builtin()
            }
        },
        None => {
            report(true, "defaults", "未找到 default.properties，使用内置默认");
            Defaults::builtin()
        }
    };
    let mut app = AppService::with_defaults(&defaults);
    report(
        app.workspace.profile.pen_up_pos == 12000 && app.workspace.settings.feed_rate == 1500,
        "defaults values",
        &format!(
            "固件={} pen_up={} pen_down={} feed={} jog={}",
            app.workspace.profile.firmware.as_str(),
            app.workspace.profile.pen_up_pos,
            app.workspace.profile.pen_down_pos,
            app.workspace.settings.feed_rate,
            app.workspace.settings.jog_speed
        ),
    );

    // 2) 字库
    let font_dir = find_font_dir(opts).or_else(|| {
        runtime_dir
            .as_ref()
            .map(|d| d.join("gcodeFonts"))
            .filter(|p| p.is_dir())
    });
    match &font_dir {
        Some(dir) => match FontLibrary::scan_dir_reporting(dir) {
            Ok((library, bad)) => {
                let total_glyphs: usize = library.fonts.iter().map(|f| f.glyph_count()).sum();
                report(
                    !library.is_empty(),
                    "fonts",
                    &format!(
                        "{}：成功 {} 个，跳过/失败 {} 个，字形合计 {}",
                        dir.display(),
                        library.len(),
                        bad.len(),
                        total_glyphs
                    ),
                );
                app.set_fonts(library);
            }
            Err(e) => report(false, "fonts", &format!("扫描 {} 失败: {e}", dir.display())),
        },
        None => report(
            false,
            "fonts",
            "未找到 gcodeFonts 目录（可用 --runtime-dir 或 --font-dir 指定）",
        ),
    }

    // 3) 排版（选含「中」「文」的字库，找不到则任选第一个）
    let pick = app
        .fonts
        .fonts
        .iter()
        .find(|f| f.has_char('中') && f.has_char('文'))
        .or_else(|| app.fonts.fonts.iter().max_by_key(|f| f.glyph_count()));
    let sample_text: String = match pick {
        Some(font) => {
            app.font_name = Some(font_key(font));
            let mut sample = String::new();
            for candidate in ['中', '文', '字', 'A', '1'] {
                if font.has_char(candidate) {
                    sample.push(candidate);
                }
            }
            if sample.is_empty() {
                "中".to_string()
            } else {
                sample
            }
        }
        None => "中文".to_string(),
    };
    let params = TextParams::default();
    let layout = LayoutParams::FontText(params.clone());
    let artwork: Option<Artwork> =
        match app.process(&SourceInput::Text(sample_text.clone()), &layout) {
            Ok(a) => {
                report(
                    !a.is_empty(),
                    "layout",
                    &format!(
                        "文本「{sample_text}」→ {} 页 / {} 笔画",
                        a.pages.len(),
                        a.stroke_count()
                    ),
                );
                Some(a)
            }
            Err(e) => {
                report(false, "layout", &format!("排版失败: {e}"));
                None
            }
        };

    // 4) G-code 导出（四个固件）
    for fw in [
        Firmware::Grbl,
        Firmware::Marlin,
        Firmware::Kat,
        Firmware::Ebb,
    ] {
        let mut probe = AppService::with_defaults(&defaults);
        probe.workspace.profile = ps_core::MachineProfile::for_firmware(fw);
        probe.workspace.profile.feed_rate = defaults.get_i32("feed_rate", 1500).max(0) as u32;
        probe.workspace.profile.jog_speed = defaults.get_i32("jog_speed", 2500).max(0) as u32;
        probe.workspace.profile.pen_up_pos = defaults.get_i32("pen_up_pos", 12000);
        probe.workspace.profile.pen_down_pos = defaults.get_i32("pen_down_pos", 18000);
        probe.workspace.profile.tool_on_delay = defaults.get_f64("tool_on_delay", 0.2);
        probe.workspace.profile.tool_off_delay = defaults.get_f64("tool_off_delay", 0.2);
        probe.workspace.settings.feed_rate = probe.workspace.profile.feed_rate;
        probe.workspace.settings.jog_speed = probe.workspace.profile.jog_speed;
        probe.set_fonts(app.fonts.clone());
        probe.font_name = app.font_name.clone();
        if artwork.is_none() {
            probe.workspace = app.workspace.clone();
        }
        let label = format!("gcode:{}", fw.as_str());
        match probe.export_gcode(&SourceInput::Text(sample_text.clone()), &layout) {
            Ok(gcode) => {
                let ok = gcode.lines().count() > 4 && gcode.len() > 40;
                report(
                    ok,
                    &label,
                    &format!("{} 行 / {} 字节", gcode.lines().count(), gcode.len()),
                );
            }
            Err(e) => report(false, &label, &format!("导出失败: {e}")),
        }
    }

    // 5) 渲染
    if let Some(art) = &artwork {
        match app.render_png(art, 600, 800) {
            Ok(png) => {
                let ok = png.starts_with(b"\x89PNG\r\n\x1a\n");
                report(ok, "render png", &format!("{} 字节", png.len()));
            }
            Err(e) => report(false, "render png", &format!("渲染失败: {e}")),
        }
    } else {
        report(false, "render png", "无排版结果可渲染");
    }

    // 5b) 导入与排版功能自检（合成输入，无需外部文件）
    {
        let page = PageTemplate::default();
        // 格子排版
        let grid = LayoutParams::Grid(GridParams {
            page: page.clone(),
            rows: 4,
            cols: 4,
            ..Default::default()
        });
        match app.process(&SourceInput::Text(sample_text.clone()), &grid) {
            Ok(a) => report(
                !a.is_empty(),
                "grid",
                &format!(
                    "「{sample_text}」→ {} 页 / {} 笔画",
                    a.pages.len(),
                    a.stroke_count()
                ),
            ),
            Err(e) => report(false, "grid", &format!("失败: {e}")),
        }
        // 表格排版（TSV）
        let table = LayoutParams::Table(TableParams {
            page: page.clone(),
            draw_grid: true,
            ..Default::default()
        });
        match app.process(&SourceInput::Text("中\t文\n字\tA".into()), &table) {
            Ok(a) => report(
                !a.is_empty(),
                "table",
                &format!(
                    "2×2 表格 → {} 页 / {} 笔画",
                    a.pages.len(),
                    a.stroke_count()
                ),
            ),
            Err(e) => report(false, "table", &format!("失败: {e}")),
        }
        // 图像矢量化（内嵌 16×16 PNG，四模式）
        const PNG: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 16, 0, 0, 0, 16,
            8, 0, 0, 0, 0, 58, 152, 160, 189, 0, 0, 0, 19, 73, 68, 65, 84, 120, 156, 99, 96, 32, 2,
            252, 71, 2, 67, 93, 128, 0, 0, 0, 57, 4, 143, 113, 63, 71, 76, 13, 0, 0, 0, 0, 73, 69,
            78, 68, 174, 66, 96, 130,
        ];
        for (name, mode) in [
            ("edge", ImageMode::Edge(EdgeParams::default())),
            ("thinning", ImageMode::Thinning(ThinningParams::default())),
            ("squiggle", ImageMode::Squiggle(SquiggleParams::default())),
            ("lines", ImageMode::Lines(LinesParams::default())),
        ] {
            let p = LayoutParams::Image(ImageParams {
                page: page.clone(),
                max_size: 4000,
                mode,
            });
            let label = format!("image:{name}");
            match app.process(
                &SourceInput::Bytes {
                    name: Some("t.png".into()),
                    data: PNG.to_vec(),
                },
                &p,
            ) {
                Ok(a) => report(!a.is_empty(), &label, &format!("{} 笔画", a.stroke_count())),
                Err(e) => report(false, &label, &format!("失败: {e}")),
            }
        }
        // 矢量导入（内嵌 SVG）
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm"><path d="M0 0 L20 0 L20 20 L0 20 Z"/></svg>"#;
        let vec = LayoutParams::Vector(VectorParams {
            page: page.clone(),
            ..Default::default()
        });
        match app.process(
            &SourceInput::Bytes {
                name: Some("t.svg".into()),
                data: svg.to_vec(),
            },
            &vec,
        ) {
            Ok(a) => report(
                !a.is_empty(),
                "vector:svg",
                &format!("{} 笔画", a.stroke_count()),
            ),
            Err(e) => report(false, "vector:svg", &format!("失败: {e}")),
        }
    }

    // 6) 仿真器连接 + 下发
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            report(false, "simulator", &format!("无法创建异步运行时: {e}"));
            return finish_selfcheck(failures);
        }
    };
    rt.block_on(async {
        for fw in [
            Firmware::Grbl,
            Firmware::Marlin,
            Firmware::Ebb,
            Firmware::Kat,
        ] {
            let label = format!("sim:{}", fw.as_str());
            let mut probe = AppService::with_defaults(&defaults);
            probe.workspace.profile = ps_core::MachineProfile::for_firmware(fw);
            probe.workspace.profile.feed_rate = 1500;
            probe.workspace.profile.jog_speed = 2500;
            probe.workspace.settings.feed_rate = 1500;
            probe.workspace.settings.jog_speed = 2500;
            probe.set_fonts(app.fonts.clone());
            probe.font_name = app.font_name.clone();
            let (tx, mut rx) = ps_app::event_channel();
            let transport = match fw {
                Firmware::Grbl => MockTransport::grbl(),
                Firmware::Marlin => MockTransport::marlin(),
                Firmware::Kat => MockTransport::kat(),
                Firmware::Ebb => MockTransport::ebb(),
            };
            let connect = probe.connect(Box::new(transport), tx.clone()).await;
            let info = match connect {
                Ok(info) => info,
                Err(e) => {
                    report(false, &label, &format!("握手失败: {e}"));
                    continue;
                }
            };
            match probe.export_gcode(&SourceInput::Text(sample_text.clone()), &layout) {
                Ok(gcode) => {
                    let outcome = probe.send_last_job().await;
                    let mut events = 0usize;
                    while rx.try_recv().is_ok() {
                        events += 1;
                    }
                    match outcome {
                        Ok(o) => report(
                            o == ps_machine::JobOutcome::Completed,
                            &label,
                            &format!(
                                "版本 {:?}，{} 行程序下发 {:?}，事件 {} 条",
                                info.version,
                                gcode.lines().count(),
                                o,
                                events
                            ),
                        ),
                        Err(e) => report(false, &label, &format!("下发失败: {e}")),
                    }
                }
                Err(e) => report(false, &label, &format!("导出失败: {e}")),
            }
            let _ = probe.disconnect().await;
        }
    });

    finish_selfcheck(failures)
}

fn finish_selfcheck(failures: usize) -> i32 {
    if failures == 0 {
        println!("== selfcheck 全部通过 ==");
        0
    } else {
        println!("== selfcheck 完成：{failures} 项失败 ==");
        1
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (opts, positional) = match parse_args(&args) {
        Ok(v) => v,
        Err(message) => {
            eprintln!("plotsmith: {message}");
            return ExitCode::from(2);
        }
    };
    let command = positional.first().map(String::as_str);
    let rest: Vec<String> = if positional.len() > 1 {
        positional[1..].to_vec()
    } else {
        Vec::new()
    };
    // 子命令 --help / -h：打印帮助并成功退出（不能把 --help 当成输入文本渲染）
    if opts.get("help").map(String::as_str) == Some("true")
        && command.is_some()
        && command != Some("help")
    {
        print_help();
        return ExitCode::SUCCESS;
    }

    let result: Result<i32, String> = match command {
        None | Some("help") | Some("--help") | Some("-h") => {
            print_help();
            Ok(0)
        }
        Some("version") | Some("--version") | Some("-V") => {
            println!("PlotSmith {}", ps_core::version());
            Ok(0)
        }
        Some("fonts") => cmd_fonts(&opts, &rest).map(|_| 0),
        Some("gcode") => cmd_gcode(&opts, &rest),
        Some("render") => cmd_render(&opts, &rest),
        Some("sim") => cmd_sim(&opts, &rest).map(|_| 0),
        Some("send") => cmd_send(&opts, &rest).map(|_| 0),
        Some("selfcheck") => Ok(cmd_selfcheck(&opts)),
        Some("update") => cmd_update(&opts).map(|_| 0),
        Some(other) => Err(format!(
            "未知子命令 `{other}`（运行 `plotsmith help` 查看用法）"
        )),
    };
    match result {
        Ok(code) => ExitCode::from(code as u8),
        Err(message) => {
            eprintln!("plotsmith: {message}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn unknown_option_is_rejected() {
        let err = parse_args(&args(&["render", "in.png", "--nope", "1"])).unwrap_err();
        assert!(err.contains("未知参数 --nope"), "{err}");
    }

    #[test]
    fn bool_flags_do_not_consume_following_value() {
        let (opts, positional) = parse_args(&args(&[
            "render",
            "in.png",
            "--all-pages",
            "--page-index",
            "2",
        ]))
        .unwrap();
        assert_eq!(opts.get("all-pages").map(String::as_str), Some("true"));
        assert_eq!(opts.get("page-index").map(String::as_str), Some("2"));
        assert_eq!(positional, vec!["render", "in.png"]);
    }

    #[test]
    fn page_size_and_page_index_are_separate_options() {
        let (opts, _) = parse_args(&args(&[
            "render",
            "in.png",
            "--page-size",
            "100x200",
            "--page-index",
            "3",
        ]))
        .unwrap();
        assert_eq!(opts.get("page-size").map(String::as_str), Some("100x200"));
        assert_eq!(opts.get("page-index").map(String::as_str), Some("3"));
    }

    #[test]
    fn page_output_path_appends_page_suffix() {
        assert_eq!(page_output_path("out.png", 2), "out_p2.png");
        assert_eq!(page_output_path("out", 3), "out_p3");
    }

    #[test]
    fn missing_output_value_is_reported() {
        let err = parse_args(&args(&["gcode", "in.txt", "-o"])).unwrap_err();
        assert!(err.contains("缺少输出路径"), "{err}");
    }

    #[test]
    fn dim_requires_positive_integer_with_helpful_message() {
        for raw in ["0", "-100", "abc", "16385"] {
            let raw = raw.to_string();
            let err = parse_dim("width", Some(&raw), 900).unwrap_err();
            assert!(err.contains("必须为正整数"), "{err}");
        }
        let ok = parse_dim("height", Some(&"640".to_string()), 1200).unwrap();
        assert_eq!(ok, 640);
        assert_eq!(parse_dim("width", None, 900).unwrap(), 900);
    }

    #[test]
    fn align_rejects_unknown_value() {
        let err = parse_align("bogus").unwrap_err();
        assert!(err.contains("left") && err.contains("disperse"), "{err}");
        assert_eq!(parse_align("center").unwrap(), Align::Center);
    }

    #[test]
    fn sim_script_rejects_empty_binary_and_control_chars() {
        assert!(decode_sim_script(b"", "空文件").is_err());
        let mut gfont = vec![0x50u8, 0x4bu8, 0x03, 0x04, 0x00];
        assert!(decode_sim_script(&gfont, "x.gfont").is_err());
        gfont.clear();
        assert!(decode_sim_script(b"G0 X0Y0\nM3S100\n", "a.gcode").is_ok());
        assert!(decode_sim_script(&[0xff, 0xfe, 0x00], "bad.gcode").is_err());
        assert!(decode_sim_script(b"G0\x07X0\n", "ctrl.gcode").is_err());
    }

    #[test]
    fn looks_like_path_requires_path_or_known_extension() {
        assert!(looks_like_path("tpl.json"));
        assert!(looks_like_path("a/b"));
        assert!(looks_like_path("C:\\tmp\\x.txt"));
        assert!(!looks_like_path("你好，世界"));
        assert!(!looks_like_path("Hello 123"));
    }

    /// 临时目录里写一个文件，返回路径（测试并行安全：目录名带用例名）。
    fn temp_file(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("plotsmith-cli-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn missing_file_path_is_an_error_not_literal_text() {
        let opts = HashMap::new();
        let arg = "definitely-missing-tpl.json".to_string();
        let Err(err) = build_job(&opts, std::slice::from_ref(&arg), PageTemplate::default()) else {
            panic!("应报错");
        };
        assert!(err.contains("输入文件不存在"), "{err}");
        // 纯文字仍按字面排版（不因「看起来像文件」而误伤）
        let opts = HashMap::new();
        let text = "你好".to_string();
        assert!(build_job(&opts, std::slice::from_ref(&text), PageTemplate::default()).is_ok());
    }

    #[test]
    fn json_template_rejects_explicit_layout_mode() {
        let path = temp_file("conflict.json", "{\"items\":[]}");
        let mut opts = HashMap::new();
        opts.insert("table".to_string(), "true".to_string());
        let arg = path.to_string_lossy().to_string();
        let Err(err) = build_job(&opts, &[arg], PageTemplate::default()) else {
            panic!("应报错");
        };
        assert!(err.contains("不能与 --table 同时使用"), "{err}");
    }

    #[test]
    fn common_params_are_validated_in_every_mode() {
        // grid 模式不消费 align/spacing/line-height，但手误必须被发现
        let mut opts = HashMap::new();
        opts.insert("grid".to_string(), "true".to_string());
        opts.insert("align".to_string(), "bogus".to_string());
        let text = "A".to_string();
        let Err(err) = build_job(&opts, std::slice::from_ref(&text), PageTemplate::default())
        else {
            panic!("应报错");
        };
        assert!(err.contains("未知对齐"), "{err}");

        let mut opts = HashMap::new();
        opts.insert("grid".to_string(), "true".to_string());
        opts.insert("line-height".to_string(), "-1".to_string());
        let Err(err) = build_job(&opts, std::slice::from_ref(&text), PageTemplate::default())
        else {
            panic!("应报错");
        };
        assert!(err.contains("必须大于 0"), "{err}");

        let mut opts = HashMap::new();
        opts.insert("grid".to_string(), "true".to_string());
        opts.insert("spacing".to_string(), "-0.5".to_string());
        let Err(err) = build_job(&opts, std::slice::from_ref(&text), PageTemplate::default())
        else {
            panic!("应报错");
        };
        assert!(err.contains("不能为负数"), "{err}");
    }

    #[test]
    fn bg_alpha_option_is_gone() {
        // 该参数从未影响排版，现已移除，避免「校验了却不生效」
        let err = parse_args(&args(&["render", "in.txt", "--bg-alpha", "2"])).unwrap_err();
        assert!(err.contains("未知参数 --bg-alpha"), "{err}");
    }

    #[test]
    fn table_split_whitespace_is_opt_in_flag() {
        // 不带 --table 时必须显式报错，不能静默忽略后按纯文字排版
        let mut bare = HashMap::new();
        bare.insert("table-split-whitespace".to_string(), "true".to_string());
        let err = build_job(&bare, &["hello".to_string()], PageTemplate::default()).unwrap_err();
        assert!(
            err.contains("--table-split-whitespace 仅用于表格模式"),
            "{err}"
        );
        let path = temp_file("split.txt", "姓名 分数\n张三 95\n");
        let mut opts = HashMap::new();
        opts.insert("table".to_string(), "true".to_string());
        opts.insert("table-split-whitespace".to_string(), "true".to_string());
        let arg = path.to_string_lossy().to_string();
        match build_job(&opts, std::slice::from_ref(&arg), PageTemplate::default()).unwrap() {
            CliJob::Layout(LayoutParams::Table(p)) => assert!(p.split_whitespace),
            _ => panic!("应进入表格模式"),
        }
        // 默认不带该开关：保持「每行一列」
        let mut plain = HashMap::new();
        plain.insert("table".to_string(), "true".to_string());
        match build_job(&plain, std::slice::from_ref(&arg), PageTemplate::default()).unwrap() {
            CliJob::Layout(LayoutParams::Table(p)) => assert!(!p.split_whitespace),
            _ => panic!("应进入表格模式"),
        }
        // 布尔标志本身也要被 parse_args 认识
        let (parsed, _) = parse_args(&args(&[
            "render",
            "in.txt",
            "--table",
            "--table-split-whitespace",
        ]))
        .unwrap();
        assert_eq!(
            parsed.get("table-split-whitespace").map(String::as_str),
            Some("true")
        );
    }

    #[test]
    fn page_alias_error_uses_the_option_the_user_typed() {
        let mut opts = HashMap::new();
        opts.insert("page".to_string(), "abc".to_string());
        let err = cmd_render(&opts, &[]).unwrap_err();
        assert!(err.contains("--page 需要页码整数"), "{err}");
        let mut opts = HashMap::new();
        opts.insert("page-index".to_string(), "abc".to_string());
        let err = cmd_render(&opts, &[]).unwrap_err();
        assert!(err.contains("--page-index 需要页码整数"), "{err}");
    }

    #[test]
    fn markdown_with_table_is_detected_for_auto_table_mode() {
        let md = temp_file("auto.md", "前言\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n");
        assert!(markdown_has_table(&md));
        let plain = temp_file("plain.md", "# 标题\n\n这是一段普通说明，没有表格。\n");
        assert!(!markdown_has_table(&plain));
        // .md 无表格 → 仍按文字排版
        let opts = HashMap::new();
        let arg = plain.to_string_lossy().to_string();
        let job = build_job(&opts, &[arg], PageTemplate::default()).unwrap();
        assert!(matches!(job, CliJob::Layout(LayoutParams::Text(_))));
        // .md 含表格 → 自动表格
        let arg = md.to_string_lossy().to_string();
        let job = build_job(&opts, &[arg], PageTemplate::default()).unwrap();
        assert!(matches!(job, CliJob::Layout(LayoutParams::Table(_))));
    }

    #[test]
    fn split_flag_is_rejected_when_explicit_mode_overrides_table_input() {
        let path = temp_file("override.csv", "Name,Score\nAlice,95\n");
        let arg = path.to_string_lossy().to_string();
        for mode in ["grid", "vector", "image-mode"] {
            let mut opts = HashMap::new();
            opts.insert(mode.to_string(), "true".to_string());
            opts.insert("table-split-whitespace".to_string(), "true".to_string());
            let err = build_job(&opts, std::slice::from_ref(&arg), PageTemplate::default())
                .expect_err("应报错");
            assert!(err.contains("仅用于表格模式"), "{mode}: {err}");
            assert!(err.contains(&format!("--{mode}")), "{mode}: {err}");
        }
        // 不带显式模式时，csv 自动表格允许该标志
        let mut ok = HashMap::new();
        ok.insert("table-split-whitespace".to_string(), "true".to_string());
        match build_job(&ok, std::slice::from_ref(&arg), PageTemplate::default()).unwrap() {
            CliJob::Layout(LayoutParams::Table(p)) => assert!(p.split_whitespace),
            _ => panic!("csv 应自动进入表格模式"),
        }
    }

    #[test]
    fn json_template_rejects_split_whitespace_flag() {
        let path = temp_file("flag.json", "{\"items\":[]}");
        let arg = path.to_string_lossy().to_string();
        let mut opts = HashMap::new();
        opts.insert("table-split-whitespace".to_string(), "true".to_string());
        let err = build_job(&opts, &[arg], PageTemplate::default()).expect_err("应报错");
        assert!(
            err.contains("不能与 --table-split-whitespace 同时使用"),
            "{err}"
        );
    }

    #[test]
    fn ok_response_classification() {
        assert!(is_ok_response("ok"));
        assert!(is_ok_response(" OK \r"));
        assert!(!is_ok_response("error:9"));
        assert!(!is_ok_response("<Idle|MPos:0.000,0.000,0.000>"));
        assert!(!is_ok_response(""));
    }
}
