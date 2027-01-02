# PlotSmith

[![CI](https://github.com/hbt123-123/plotsmith/actions/workflows/ci.yml/badge.svg)](https://github.com/hbt123-123/plotsmith/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/hbt123-123/plotsmith)](https://github.com/hbt123-123/plotsmith/releases)

PlotSmith 是一款用 Rust 编写的**笔式绘图机 / 写字机控制软件**：从文字、图片、矢量与文档生成笔式绘图路径，
在矢量画布上预览与模拟，再通过串口把 G-code / 设备指令下发给机器。

- **纯 Rust、跨平台、单可执行文件**：Windows / Linux / macOS 同一套代码，无 JRE、无原生动态库。
- **无界面内核**：排版、规划、协议全部在库 crate，`plotsmith` 命令行可脱离界面完成批量导出与下发。
- **协议即数据**：Grbl / Marlin / K_AT / EBB 四种固件的命令构造与应答解析可单测、可仿真。
- **安全预检**：越界、超速、超功率、笔控兼容性在下载前拦截，支持告警确认。

## 功能

| 分类 | 能力 |
| --- | --- |
| 文字排版 | 多行文字、字库回退、对齐（左/中/右/分散）、首行/悬挂缩进、自动分页 |
| 版式 | 格子稿纸、DOCX/XLSX/CSV/TSV/Markdown 红字表格（合并单元格/内边距/DOCX 正文红字段落）、誊写模板（多文本框，GUI 可逐框选字体或继承全局） |
| 图像矢量化 | 边缘轮廓、骨架单线、波浪线、扫描线填充四种模式 |
| 矢量导入 | SVG、DXF（ASCII） |
| 路径规划 | 坐标轴反转/交换/原点角、笔控模式（舵机/步进/挤出机/激光）、速度与延时 |
| 设备控制 | 串口/仿真器连接、端口刷新、固件自动识别、点动、回零、设置同步、流式下发与取消 |
| 预览 | 交互式矢量画布（缩放/平移/网格/空移/方向/工作区）、作业预检、模拟时间线回放 |
| 工程化 | 项目文件 `.psm`（含内嵌资产校验）、自动保存与崩溃恢复、最近打开 |

## 界面

界面采用深色主题，按「排版 → 预览画布 → 机器 / 发送」三段主流程拆成独立页面，
左侧导航栏切换页面，另有「设置」页收口字库、更新与关于：

- **① 排版**：内容类型二级列表（文字与表格 / 图像矢量化 / 矢量与图纸）+ 参数卡片 + 缩略预览；
- **② 预览画布**：整页矢量画布、翻页与显示开关、作业模拟回放、PNG 导出；
- **③ 机器 / 发送**：连接、点动、机器档案与安全限位、作业预检、下发与命令日志；
- **⚙ 设置**：字库目录、软件更新、关于与快捷键。

顶栏只保留项目文件动作（新建/打开/保存/另存为/最近打开）与当前页面面包屑，
底部状态栏显示连接状态、笔画信息与页数。

## 快速开始

需要 Rust 1.82+。

> **桌面端图形要求**：`plotsmith-gui` 优先使用 OpenGL 2.0+，失败时自动尝试 wgpu（硬件或 Direct3D/WARP
> 软件适配器）。Windows 便携包随包附带 Mesa3D llvmpipe 软件渲染 DLL（`opengl32.dll`、`libgallium_wgl.dll`、
> `dxil.dll`），启动时自动启用（无需手工设置 `GALLIUM_DRIVER`），无 GPU / 远程桌面 / 仅 OpenGL 1.1 的虚拟机
> 可直接进入界面；也可用环境变量 `PLOTSMITH_RENDERER=glow|wgpu` 强制渲染后端。仍无法启动时可使用命令行
> `plotsmith` 完成排版、预览与导出。窗口启动时默认最大化并适配高 DPI 屏幕。

```bash
cargo test  --workspace --all-features     # 单元 + 夹具集成测试
cargo build --workspace --all-features     # target/debug/plotsmith 与 plotsmith-gui
cargo run -p ps-cli -- version
cargo run -p ps-cli -- help
```

常用命令：

```bash
plotsmith fonts  <dir>                                        # 列出字库目录中的 .gfont
plotsmith gcode  "文字" --font 宋 --font-dir gcodeFonts -o out.gcode
plotsmith render "文字" --font 宋 -o preview.png
plotsmith render long.txt -o out.png --page-index 2            # 导出第 2 页（--all-pages 逐页）
plotsmith render table.md --table -o table.png                # Markdown 管道表格按列解析
plotsmith render box.svg -o svg.png                           # 按扩展名自动分派
plotsmith render photo.png --image-mode lines -o lines.png
plotsmith gcode report.xlsx --table -o table.gcode
plotsmith sim    out.gcode --firmware grbl               # 协议仿真器验证（默认摘要 + 非 ok 应答，--verbose 逐行）
plotsmith selfcheck --font-dir gcodeFonts                     # 资源与功能自检
plotsmith send   out.gcode --port COM7 --baud 115200          # 串口下发（--features serial）
plotsmith update [--check]                                    # 检查并安装新版本
plotsmith-gui                                                 # 桌面工作台
```

字库目录 `gcodeFonts` 不随软件分发，请从合法授权来源获取；也可用环境变量 `PLOTSMITH_FONT_DIR` 指定。

## 架构速览

```
源文件/文本 → decode → SourceInput → layout → Artwork(pages of strokes)
                                              ├─ render → 预览
                                              └─ plan → Toolpath(actions)
                                                          ├─ Dialect::emit → G-code / 指令流（导出）
                                                          └─ Driver::run_job → Transport → 设备
```

- **纯核心、薄外壳**：算法全部在库 crate，`ps-cli` / `ps-gui` 只做壳。
- **统一几何中间表示**：排版输出设备无关的 `Artwork`（mm、页左上为原点）；坐标变换/笔控/速度只存在于规划与发射阶段。
- **协议即数据**：`Dialect` 是纯文本命令构造 + 响应解析；`FirmwareDriver` 是传输 + 流控状态机。

### 工作区结构

```
plotsmith/
├── Cargo.toml              工作区与共享依赖
├── docs/                   设计、协议、用户与发布文档
└── crates/
    ├── ps-core             领域模型、设置、处理参数、错误、版本
    ├── ps-geometry         2D 路径/变换/简化/扫描线等几何运算
    ├── ps-font             .gfont 解析与字形轮廓、字库管理
    ├── ps-raster           位图 → 矢量（边缘/细化/波浪/扫描线）
    ├── ps-vector           SVG / DXF 导入
    ├── ps-doc              DOCX / XLSX / 文本抽取
    ├── ps-layout           排版、分页、模板 → Artwork
    ├── ps-gcode            Toolpath 规划、固件方言（Grbl/Marlin/EBB/KAT）
    ├── ps-machine          传输、驱动状态机、作业流式下发
    ├── ps-storage          配置、JSON 持久化
    ├── ps-render           预览栅格化与路径细分
    ├── ps-cloud            云端能力占位（feature = cloud，默认关闭）
    ├── ps-update           自动更新（检查 Release、校验、替换、重启）
    ├── ps-app              用例编排、会话状态、事件总线
    ├── ps-cli              命令行 `plotsmith`
    └── ps-gui              eframe/egui 桌面应用 `plotsmith-gui`
```

## 自动构建与自动更新

- 推送到 `main` 分支（且改动包含代码）会自动构建 **Windows x64** 便携包并发布到
  [Releases](https://github.com/hbt123-123/plotsmith/releases)：`plotsmith-windows-x64.zip`。
- 每次发布同时生成 `update.json` 更新清单，作为程序的更新源：
  `https://github.com/hbt123-123/plotsmith/releases/latest/download/update.json`。
- 桌面端顶栏「检查更新」、命令行 `plotsmith update` 均从该清单读取版本，下载压缩包、
  校验 SHA-256 后替换同目录可执行文件并支持立即重启。
- 推送 `v*` 标签可按手写版本号发布；自定义更新源可用 `PLOTSMITH_UPDATE_URL` 或
  `PLOTSMITH_UPDATE_REPO` 覆盖。

详见 [docs/release.md](docs/release.md)。

## 文档

| 文档 | 内容 |
| --- | --- |
| [docs/architecture.md](docs/architecture.md) | 分层、crate 职责、领域模型、管线、并发、持久化、测试与设计决策 |
| [docs/protocols.md](docs/protocols.md) | Grbl / Marlin / EBB / K_AT 命令、握手、流控与仿真器 |
| [docs/user-guide.md](docs/user-guide.md) | 用户手册：字库 → 连接 → 导入 → 排版 → 预检 → 模拟 → 导出/下发 |
| [docs/release.md](docs/release.md) | 自动构建、发布流程、更新清单与本地打包 |

## 许可证

本仓库代码为专有软件（Proprietary，All rights reserved），见 [LICENSE](LICENSE)。

- `gcodeFonts` 字库目录不随仓库分发，需自行从合法来源获取后在软件中指定；字库授权不在本仓库范围内。
