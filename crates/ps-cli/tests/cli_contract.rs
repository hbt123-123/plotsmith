//! CLI 集成测试：`sim` 的默认/逐行输出契约，以及 `--table-split-whitespace` 的模式互斥。
//!
//! 这些断言跑真实二进制（`CARGO_BIN_EXE_plotsmith`），因为默认输出行数、退出码与
//! stderr 文案属于进程级契约，单元测试覆盖不到。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plotsmith-it-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("写入临时文件失败");
    path
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plotsmith"))
        .args(args)
        .output()
        .expect("启动 plotsmith 失败")
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn sim_default_prints_only_one_summary_line() {
    let dir = tmp_dir("sim-default");
    let file = write(&dir, "a.gcode", "G0 X0 Y0\nM3 S100\nG1 X10 Y10\n");
    let out = run(&["sim", file.to_str().unwrap()]);
    assert!(out.status.success(), "stderr={}", stderr_of(&out));
    let stdout = stdout_of(&out);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "默认应只有 1 行摘要，实际输出：{stdout:?}");
    assert!(lines[0].contains("仿真完成"), "{stdout}");
    assert!(lines[0].contains("3 条"), "摘要应含命令数：{stdout}");
    assert!(
        lines[0].contains("省略 3 条 ok 应答"),
        "摘要应注明省略的 ok 应答条数：{stdout}"
    );
}

#[test]
fn sim_default_keeps_non_ok_responses_visible() {
    let dir = tmp_dir("sim-status");
    // `?` 在 Grbl 方言下返回状态行（非 ok），默认模式不得吞掉
    let file = write(&dir, "status.gcode", "?\n");
    let out = run(&["sim", file.to_str().unwrap()]);
    assert!(out.status.success(), "stderr={}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert!(
        stdout.contains("<<< ") && stdout.contains("Idle"),
        "非 ok 状态行必须可见：{stdout:?}"
    );
    assert!(
        stdout.lines().count() == 2,
        "状态行 + 摘要，共 2 行：{stdout:?}"
    );
}

#[test]
fn sim_verbose_prints_every_command_and_response() {
    let dir = tmp_dir("sim-verbose");
    let file = write(&dir, "a.gcode", "G0 X0 Y0\nM3 S100\nG1 X10 Y10\n");
    let out = run(&["sim", file.to_str().unwrap(), "--verbose"]);
    assert!(out.status.success(), "stderr={}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert_eq!(stdout.matches(">>> ").count(), 3, "{stdout}");
    assert_eq!(stdout.matches("<<< ").count(), 3, "{stdout}");
    assert!(
        stdout.lines().last().unwrap().contains("仿真完成"),
        "{stdout}"
    );
    // 逐行模式下不再出现「省略」字样
    assert!(!stdout.contains("省略"), "{stdout}");
}

#[test]
fn split_whitespace_flag_is_rejected_when_grid_overrides_table_input() {
    let dir = tmp_dir("split-grid");
    let csv = write(&dir, "t.csv", "Name,Score\nAlice,95\n");
    let out = run(&[
        "render",
        csv.to_str().unwrap(),
        "--grid",
        "--table-split-whitespace",
    ]);
    assert_eq!(out.status.code(), Some(2), "stderr={}", stderr_of(&out));
    let err = stderr_of(&out);
    assert!(err.contains("仅用于表格模式"), "{err}");
    assert!(err.contains("--grid"), "应指出被哪个模式覆盖：{err}");
}

#[test]
fn split_whitespace_flag_is_rejected_for_json_template_input() {
    let dir = tmp_dir("split-json");
    let tpl = write(&dir, "tpl.json", "{\"items\":[]}");
    let out = run(&["render", tpl.to_str().unwrap(), "--table-split-whitespace"]);
    assert_eq!(out.status.code(), Some(2), "stderr={}", stderr_of(&out));
    assert!(
        stderr_of(&out).contains("不能与 --table-split-whitespace 同时使用"),
        "{}",
        stderr_of(&out)
    );
}
