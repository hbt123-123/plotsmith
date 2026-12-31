# 构建、发布与自动更新

CI 定义见 [`.github/workflows/release.yml`](../.github/workflows/release.yml)。

## 1. 自动发布流程

| 触发 | 版本号 | 行为 |
| --- | --- | --- |
| 推送到 `main`（代码改动） | `主.次.构建序号`（来自 `Cargo.toml` 的主/次版本 + Actions 运行序号） | 三平台构建 → 创建 Release → 上传便携包与 `update.json` |
| 推送 `v*` 标签 | 取标签中的版本号 | 同上，按手写版本发布 |
| 手动运行 `Release` | 同 main 推送 | 同上 |

仅修改 `docs/`、`*.md` 等文档的提交不会触发发布（`paths-ignore`）。同一分支的发布任务串行执行，避免版本号冲突。

发布任务会：

1. 计算版本号并注入构建环境变量 `PLOTSMITH_BUILD_VERSION`；
2. Windows / Linux 分别执行 `cargo build --release --all-features -p ps-cli -p ps-gui`；
3. 打包便携包并上传 artifact；
4. 下载产物，由 `tools/gen_update_manifest.py` 计算 SHA-256 并生成 `update.json`；
5. 以该版本号创建 GitHub Release，附带压缩包和 `update.json`。

macOS 构建是独立任务（`continue-on-error`）：运行器排队较久时不会阻塞 Windows/Linux 发布；
构建成功后由 `publish-macos` 任务追加 `plotsmith-macos-arm64.tar.gz` 并刷新 `update.json`。

## 2. 发布产物

| 平台 | 产物 | 内容 |
| --- | --- | --- |
| Windows x64 | `plotsmith-windows-x64.zip` | `plotsmith.exe`、`plotsmith-gui.exe`、`README.md`、`LICENSE`、`docs/` |
| Linux x64 | `plotsmith-linux-x64.tar.gz` | `plotsmith`、`plotsmith-gui` 及同样文档；基于 Ubuntu 22.04 构建（glibc ≥ 2.35） |
| macOS arm64 | `plotsmith-macos-arm64.tar.gz` | `plotsmith`、`plotsmith-gui` 及同样文档 |

不包含 `gcodeFonts` 字库目录与用户设置；字库需自行获取并在首次启动时指定。

## 3. 更新清单 `update.json`

```json
{
  "version": "0.1.42",
  "pub_date": "2026-12-31T12:00:00Z",
  "notes": "提交说明或自动构建说明",
  "assets": {
    "windows-x86_64": {
      "url": "https://github.com/<owner>/<repo>/releases/download/v0.1.42/plotsmith-windows-x64.zip",
      "sha256": "……",
      "size": 12345678
    },
    "linux-x86_64": { "url": "……", "sha256": "……", "size": 12345678 },
    "macos-aarch64": { "url": "……", "sha256": "……", "size": 12345678 }
  }
}
```

- 平台键由 `std::env::consts::{OS, ARCH}` 拼接：`windows-x86_64`、`linux-x86_64`、`macos-aarch64`。
- 更新源固定指向最新 Release：
  `https://github.com/<owner>/<repo>/releases/latest/download/update.json`。
- 程序内更新检查（GUI「检查更新」、`plotsmith update`）读取该清单，比较语义化版本，
  下载当前平台压缩包、校验 SHA-256、替换同目录可执行文件并支持重启。

### 自定义更新源

| 环境变量 | 作用 |
| --- | --- |
| `PLOTSMITH_UPDATE_REPO` | 覆盖仓库（`owner/repo`），用于 Fork 或迁移 |
| `PLOTSMITH_UPDATE_URL` | 直接指定 `update.json` 的完整地址（镜像/自建源） |

更新器会自动读取 `HTTPS_PROXY` / `HTTP_PROXY` 环境变量，便于在代理网络下检查与下载。

若仓库改名，除环境变量外，还应同步修改 `crates/ps-update/src/lib.rs` 中的 `DEFAULT_REPO`。

## 4. 本地构建便携包

```powershell
# Windows（PowerShell）
cargo build --release --all-features -p ps-cli -p ps-gui
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target/release/plotsmith.exe, target/release/plotsmith-gui.exe dist/
Compress-Archive -Path dist/* -DestinationPath plotsmith-windows-x64.zip
```

```bash
# Linux / macOS
cargo build --release --all-features -p ps-cli -p ps-gui
mkdir -p dist && cp target/release/plotsmith target/release/plotsmith-gui dist/
tar -czf plotsmith-linux-x64.tar.gz -C dist .
```

本地验证版本号时可设置 `PLOTSMITH_BUILD_VERSION=0.1.99` 后再构建（该变量在编译期写入二进制）。

## 5. 质量门禁

发布前建议在本地执行与 CI 相同的检查：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test  --workspace --all-features
```

## 6. 平台安装包（可选扩展）

当前工作流只产出便携包。如需系统级安装包，可在发布流程中增加独立任务：

- **Windows MSI**：`cargo install cargo-wix` + `cargo wix`（需 WiX Toolset），配置 `plotsmith.exe` / `plotsmith-gui.exe` 快捷方式。
- **Linux `.deb`**：`cargo install cargo-deb`，在 `crates/ps-gui/Cargo.toml` 增加 `[package.metadata.deb]` 后 `cargo deb -p ps-gui`。
- **Linux AppImage**：用 `linuxdeploy` 封装 `plotsmith-gui` 及 GTK/X11 依赖。
- **macOS `.app` / `.dmg`**：用 `cargo-bundle` 组装，再用 `hdiutil` 生成 dmg；分发需签名与公证。
