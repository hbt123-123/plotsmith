# PlotSmith 架构设计

本文描述 PlotSmith 的分层、crate 职责、核心领域模型与运行管线，供二次开发与代码评审参考。

## 1. 目标

1. **跨平台单二进制**：Windows / Linux / macOS 使用同一套 Rust 代码，不依赖任何外部运行时或原生动态库。
2. **无界面内核**：排版、路径规划、G-code 生成与设备控制全部位于库 crate，CLI 与 GUI 只是薄壳，支持无头自动化。
3. **可测试、可仿真**：协议方言、G-code、字库解析都能用纯数据驱动测试锁定；不接实机也能跑完整下发流程。
4. **可演进**：项目文件、模板与设置带版本号；新格式在保持用户数据可读的前提下演进。

### 非目标

- 不做传统桌面界面的像素级复刻，交互语义保留、视觉重新设计。
- 不提供 32 位 x86 构建。
- 不包含任何授权校验、加密狗或发布保护逻辑。

## 2. 设计原则

| 原则 | 含义 |
| --- | --- |
| 纯核心、薄外壳 | 业务规则只在库 crate；GUI/CLI 不包含算法 |
| 管线化 | 一切处理都是 `输入 → 排版 → Artwork → Toolpath → 指令流 → 输出` 的纯函数变换 |
| 协议即数据 | 固件方言 = 纯文本命令构造 + 行解析；驱动 = 传输 + 流控状态机。导出文件与在线下发共用同一生成器 |
| 显式错误 | 库内 `thiserror` 枚举错误，禁止用 panic 处理可预期失败 |
| 异步 I/O、同步计算 | 串口/网络用 `tokio`；排版与几何计算在阻塞线程池执行，可取消 |

## 3. 总体分层

```
┌─────────────────────────── 应用层（壳） ───────────────────────────┐
│  ps-gui (eframe/egui 桌面 UI)            ps-cli (plotsmith 命令行)  │
├─────────────────────────── 编排层 ────────────────────────────────┤
│  ps-app：用例、会话状态、事件总线、任务调度（处理/导出/下发）        │
├─────────────────────────── 领域服务层 ────────────────────────────┤
│  ps-layout   ps-raster   ps-vector   ps-doc   ps-font               │
│  ps-gcode    ps-machine  ps-render   ps-storage   ps-update        │
│  ps-cloud（可选）                                                   │
├─────────────────────────── 基础层 ────────────────────────────────┤
│  ps-geometry（2D 路径与变换）      ps-core（领域模型/设置/错误）     │
└───────────────────────────────────────────────────────────────────┘
```

依赖方向严格自上而下；`ps-core` 不依赖任何内部 crate；任何业务库不得依赖 `ps-gui` / `ps-cli` / `ps-app`。

## 4. Crate 划分

| Crate | 职责 | 主要依赖 |
| --- | --- | --- |
| `ps-core` | 单位与领域模型（`Point` / `Stroke` / `Page` / `Artwork`）、`AppSettings` / `MachineProfile`、`LayoutParams`、`LayoutEngine` trait、错误与版本号 | `serde` `thiserror` |
| `ps-geometry` | 变换、包围盒、长度、简化（RDP）、平滑、重采样、偏置、扫描线/填充、曲线拟合、多边形运算 | `ps-core` |
| `ps-font` | `.gfont` 读写（zip + 每字形条目）、字形轮廓与缓存、字体库扫描 | `ps-core` `ps-geometry` |
| `ps-raster` | 位图解码、边缘提取、细化、波浪线、扫描线、矢量化 | `ps-core` `ps-geometry` |
| `ps-vector` | SVG / DXF → 路径集合，单位归一化、路径简化与曲线拟合 | `ps-core` `ps-geometry` |
| `ps-doc` | DOCX / XLSX / 纯文本抽取为统一的表格/段落模型 | `ps-core` |
| `ps-layout` | 页面模板、分页、文本流式排版、表格/网格布局、图文对齐 → `Artwork` | `ps-core` `ps-geometry` `ps-font` `ps-doc` `ps-raster` `ps-vector` |
| `ps-gcode` | Artwork → Toolpath 规划（含坐标变换、起止自定义代码）；固件方言的命令构造与响应解析 | `ps-core` `ps-geometry` |
| `ps-machine` | 传输抽象（串口/内存）、驱动状态机、作业流式下发与流控、暂停/停止、设置同步、事件流 | `ps-core` `ps-gcode` `tokio` |
| `ps-storage` | 默认配置（`default.properties`）、JSON 持久化（原子写入） | `ps-core` `serde` |
| `ps-render` | `Artwork` / `Toolpath` 栅格预览、UI 用路径细分、视口与分页视图模型 | `ps-core` `ps-geometry` |
| `ps-update` | 更新清单获取、版本比较、下载校验与可执行文件替换 | `ps-core` |
| `ps-cloud` | 可选云端能力占位；默认关闭，feature = `cloud` | `ps-core` |
| `ps-app` | 用例编排：打开 → 处理 → 预览 → 导出 → 下发；任务与取消；会话状态；项目文件 | 业务库 |
| `ps-cli` | `plotsmith` 二进制：`gcode` / `render` / `send` / `sim` / `fonts` / `selfcheck` / `update` / `version` | `ps-app` `ps-update` |
| `ps-gui` | `eframe/egui` 桌面应用：页面导航（排版 / 预览画布 / 机器·发送 / 设置）、机器面板、命令日志、矢量画布、更新对话框 | `ps-app` `ps-update` |

> `ps-layout` 依赖各解码 crate 是为了让「标签页」的输入预处理与排版收口在同一处；如需解耦，可再拆分独立的解码层。

## 5. 核心领域模型

```rust
// ps-core
pub struct Point { x: f64, y: f64 }              // 单位 mm，原点在页面左上
pub struct Size { width: f64, height: f64 }

pub struct Stroke { points: Vec<Point>, closed: bool, feed_override: Option<u32> } // 一次落笔的连续轨迹
pub struct Page   { label: Option<String>, size: Size, strokes: Vec<Stroke> }
pub struct Artwork { pages: Vec<Page> }           // 排版后的最终几何结果（与设备无关）

pub enum LayoutParams {                           // 各标签页参数
    Text(TextParams), FontText(TextParams), Table(TableParams),
    Grid(GridParams), Image(ImageParams), Vector(VectorParams),
}

pub enum SourceInput { Text(String), File(PathBuf), Bytes { name: Option<String>, data: Vec<u8> } }

pub trait LayoutEngine: Send + Sync {
    fn supports(&self, params: &LayoutParams) -> bool;
    fn layout(&self, input: &SourceInput, params: &LayoutParams, ctx: &ProcessContext)
        -> Result<Artwork>;
}
```

关键点：

- **Artwork 与设备无关**：坐标是 mm、页面左上为原点；坐标轴反转/交换/原点角、速度、笔控方式属于机器配置，在规划阶段一次性施加。
- **参数、引擎与界面分离**：`LayoutParams` 可序列化为项目文件/模板，`LayoutEngine` 是纯函数，GUI 只负责编辑参数。
- **分页是排版产物**：每个 `Page` 对应一次导出的可选分页，预览与 G-code 分页共用同一结果。

## 6. 数据流与管线

```
源文件 / 文本
   │  decode（ps-doc / ps-vector / ps-raster / ps-font）
   ▼
SourceInput ──layout(LayoutParams, 字体库, 模板)──▶ Artwork { pages: [Page { strokes }] }
   │
   ├─ render(ps-render) ──▶ 预览位图 / GPU 图元
   │
   └─ plan(CoordTransform, feed/jog) ──▶ Toolpath { actions: [PenUp|PenDown|Rapid|Linear] }
                                              ├─ emit(Dialect) ──▶ 文本指令流 ──▶ 导出文件 / 预览
                                              └─ run_job(Driver) ──▶ Transport ──▶ 设备
```

1. **排版**（CPU 密集，`spawn_blocking`，可取消）：按标签页参数把输入转成 `Artwork`。
2. **规划**：逐页逐笔生成动作序列，应用坐标系变换与速度。
3. **发射**：`Dialect` 将动作翻译为固件命令；导出 G-code 与在线下发共用同一个 `Dialect`，保证「文件里是什么，机器就收到什么」。
4. **下发**：`FirmwareDriver` 负责握手、逐行流控、应答解析、错误/重发/中止，并通过事件通道汇报进度与状态。

## 7. 关键抽象

### 7.1 固件方言（纯函数，可单测）

```rust
// ps-gcode::dialect
pub trait Dialect: Send + Sync {
    fn firmware(&self) -> Firmware;
    fn line_ending(&self) -> &'static str;              // Grbl/EBB: "\r\n"，Marlin/KAT: "\n"
    fn handshake(&self) -> Vec<String>;
    fn begin(&self) -> Vec<String>;                     // G21/G90/F、自定义起始代码
    fn end(&self) -> Vec<String>;                       // 自定义结束代码、回原点动作
    fn pen(&self, down: bool) -> Vec<String>;           // 落笔/抬笔（各机型笔控方式）
    fn rapid(&self, to: Point) -> Vec<String>;          // G0 / 空移
    fn linear(&self, to: Point, feed: u32) -> Vec<String>; // G1 / XM
    fn home(&self) -> Vec<String>;
    fn jog(&self, delta: Point, feed: u32) -> Vec<String>;
    fn apply_settings(&self) -> Vec<String>;            // 把当前笔参数写入设备
    fn parse(&self, line: &str) -> Vec<DeviceResponse>; // ok / error / Resend / <status> / 设置行
}
```

`DeviceResponse`：`Ok | Error(String) | Resend(u32) | Status { state, position } | Info(String) | Setting { key, value } | Raw(String)`。

### 7.2 传输与驱动

```rust
#[async_trait]
pub trait Transport: Send {
    async fn write_line(&mut self, line: &str) -> io::Result<()>;
    async fn read_line(&mut self) -> io::Result<String>;
}

#[async_trait]
pub trait FirmwareDriver: Send {
    fn firmware(&self) -> Firmware;
    async fn connect(&mut self) -> Result<FirmwareInfo, MachineError>;
    async fn disconnect(&mut self) -> Result<(), MachineError>;
    async fn home(&mut self) -> Result<(), MachineError>;
    async fn jog(&mut self, delta: Point, feed: u32) -> Result<(), MachineError>;
    async fn run_job(&mut self, job: &Toolpath) -> Result<JobOutcome, MachineError>;
    async fn send_raw(&mut self, line: &str) -> Result<(), MachineError>;
}
```

- 具体驱动：`GrblDriver`、`MarlinDriver`、`EbbDriver`、`KatDriver`（KAT 复用 Marlin 主体，仅检测与笔控覆盖）。
- 传输实现：`SerialTransport`（`tokio-serial`，端口枚举用 `serialport`）、`MockTransport`（内存回环，用于协议仿真与 e2e 测试）。
- 事件：`MachineEvent::{Connected, Disconnected, CommandSent, Response, Ok, Error, Resend, Status, Progress, JobFinished}` 经 `tokio::sync::mpsc::UnboundedSender<MachineEvent>` 上报。

### 7.3 流控策略

| 策略 | 适用 | 说明 |
| --- | --- | --- |
| `AckPerLine` | 全部固件（默认） | 发一行等一个 `ok`/`OK`，最稳，速度受往返延迟限制 |
| `CharacterCounting` | Grbl ≥ 1.1 | 用 RX 缓冲预算提前发送，高波特率下提速 |
| `Window` | EBB | 利用 `QM` 查询运动队列余量，维持窗口 |
| `Resend` | Marlin | `Resend: N` 时回退重发 |

暂停/停止：`CancellationToken` 取消作业 + 固件级 feed hold / reset（Grbl `!` / `~` / `Ctrl-X`，EBB `ES` 等，按机型在驱动中封装）。

## 8. 异步与线程模型

- 每个设备一个 I/O 任务，独占 `Transport`（读写在同一任务内串行化，避免并发写串口）。
- 作业下发任务通过通道接收 `JobCommand::{Start, Pause, Resume, Stop}`，通过 `EventSink` 输出事件。
- 纯 CPU 的处理任务用 `tokio::task::spawn_blocking` + 取消令牌；不阻塞 UI 线程。
- GUI 主线程运行 `eframe`，通过 `ps-app` 的命令接口提交任务、轮询/订阅事件快照。
- 核心 crate 统一 `#![forbid(unsafe_code)]`。

## 9. 配置与持久化

优先级（高 → 低）：命令行/显式参数 → 项目文件 → 用户设置 `settings.json` → 机型 `MachineProfile` → `default.properties` → 内置默认值。

- **默认配置**：`ps-storage::defaults` 强类型解析 `default.properties`（`feed_rate`、`tool_on_delay`、`pen_up_pos`、`axe_pos`、`laser_power`、`mm_to_steps` 等）。
- **用户数据目录**：Windows `%APPDATA%\plotsmith`，Linux/macOS `~/.local/share/plotsmith`；`PLOTSMITH_DATA_DIR` 可覆盖。
- **项目文件**：`.psm`（zip 容器：`project.json` + 按 SHA-256 校验的资产），保存标签页参数、机器档案、输出设置等。
- **原子写入**：写临时文件后重命名替换，避免异常退出留下半个文件。

## 10. 渲染与预览

- **无头栅格**：`ps-render` 把 `Artwork`/`Toolpath` 画到像素缓冲，服务于缩略图、PNG 导出与测试截图。
- **交互画布**：`egui` 自绘；大批量路径先做展平缓存，再按视口变换绘制；平移/缩放只改变换矩阵。
- 预览元素：页面框、笔画、空移轨迹（可关）、当前页、模拟叠影、工作区域。
- 图像算法（边缘/细化/波浪线/扫描线）输出仍是 `Artwork`，与文字排版统一进入同一渲染与规划管线。

## 11. GUI 与 CLI

### GUI（`ps-gui`，二进制 `plotsmith-gui`）

- 选型：`eframe/egui 0.31`。纯 Rust、跨平台、即时模式便于快速搭建「参数面板 + 画布 + 机器面板」。
- 布局：左侧一级导航（排版 / 预览画布 / 机器·发送 / 设置）+ 顶栏（项目文件动作 + 面包屑）+ 页面内容 + 底部状态栏；
  排版页内以二级列表切换十一个内容类型，每个页面只承载自己那部分信息。
- 耗时操作（字库扫描、排版、渲染、项目读写、串口枚举）全部在后台任务执行，UI 线程只提交任务与取回结果。
- 设置页的「检查更新」通过 `ps-update` 检查 Release 更新清单，支持下载、替换与重启。

### CLI（`ps-cli`，二进制 `plotsmith`）

```
plotsmith gcode  <input> --font 宋 -o out.gcode   # 无界面生成 G-code
plotsmith render <input> -o preview.png          # 无界面预览
plotsmith sim    out.gcode --firmware grbl       # 协议仿真
plotsmith send   out.gcode --port COM7           # 串口下发（--features serial）
plotsmith fonts  <dir>                           # 列出字库
plotsmith selfcheck [--runtime-dir DIR]          # 资源/功能自检
plotsmith update [--check]                       # 检查/安装更新
plotsmith version
```

## 12. 错误处理与可观测性

- 每个库 crate 暴露自己的 `Error`（`thiserror`），`ps-core::Error` 提供跨层通用变体（`Io` / `InvalidData` / `UnsupportedFormat` / `Cancelled` / `Machine` / `Storage`）。
- 面向用户的错误带可读中文描述；协议收发按 `>>>` / `<<<` 记录到命令日志。
- 禁止在库代码中用 `unwrap` / `expect` 处理外部输入；关键不变量用类型与单元测试保证。

## 13. 测试策略

1. **单元测试**：每个 crate 内，覆盖几何不变量、排版规则、方言输出与解析。
2. **快照/夹具**：`tests/fixtures/` 保存四种固件的 G-code、SVG/DXF/DOCX/XLSX 样例，做端到端回归。
3. **协议仿真**：`ps-machine::testing` 提供 Grbl/Marlin/EBB/KAT 的 `MockTransport`，按真实应答序列驱动驱动状态机，覆盖超时、乱序、`Resend`、错误中止。
4. **端到端**：内存回环模拟「假硬件」跑完整「打开 → 排版 → 规划 → 下发」。
5. **CI**：Windows / Linux / macOS 三平台 `fmt + clippy -D warnings + test`。

## 14. 关键设计决策

| 编号 | 决策 | 备选 | 理由 |
| --- | --- | --- | --- |
| D-01 | 多 crate 工作区，`ps-core` 零内部依赖 | 单 crate 多模块 | 强制分层，业务库可被 CLI/测试独立复用，增量编译快 |
| D-02 | 排版输出统一为 `Artwork`，设备相关只存在于 Plan/Dialect/Driver | 每个标签页各自生成 G-code | 预览、导出、下发共用结果；坐标变换只做一次 |
| D-03 | `Dialect`（纯文本）与 `Driver`（I/O 状态机）分离 | 每个固件一个类 | 协议逻辑可单测、可仿真；导出与下发共享同一命令构造 |
| D-04 | `egui/eframe` 作为 GUI | `iced` / `slint` / Tauri | 纯 Rust、自绘画布简单、迭代快；保留迁移可能 |
| D-05 | 持久化使用 JSON（serde），带版本号 | SQLite | 单用户小数据量；便于人工排查与互操作 |
| D-06 | 保留 `.gfont` 字库格式 | 全新字体格式 | 用户既有字库零转换成本 |
| D-07 | 更新器直接读取 Release 资产中的 `update.json` | 自建更新服务 | 无需额外基础设施，发布即更新源 |

## 15. 目录结构

```
plotsmith/
├── Cargo.toml                 工作区与共享依赖
├── README.md
├── docs/
│   ├── architecture.md        本文件
│   ├── protocols.md           设备协议与流控
│   ├── user-guide.md          用户手册
│   └── release.md             构建、发布与自动更新
└── crates/
    ├── ps-core/               领域模型、设置、处理参数、错误
    ├── ps-geometry/           2D 几何与路径运算
    ├── ps-font/               .gfont 与字形
    ├── ps-raster/             位图 → 矢量
    ├── ps-vector/             SVG / DXF
    ├── ps-doc/                DOCX / XLSX / 文本
    ├── ps-layout/             排版与分页
    ├── ps-gcode/              Toolpath、方言、G-code
    ├── ps-machine/            传输、驱动、作业下发
    ├── ps-storage/            配置与持久化
    ├── ps-render/             预览渲染
    ├── ps-update/             自动更新
    ├── ps-cloud/              可选云端服务
    ├── ps-app/                用例编排
    ├── ps-cli/                命令行
    └── ps-gui/                桌面界面
```
