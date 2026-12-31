# 设备协议与机器控制

本文记录 PlotSmith 支持的四种固件方言、握手识别、流控与仿真器。命令构造集中在
`crates/ps-gcode/src/dialect.rs`，驱动状态机与传输在 `crates/ps-machine/`。

## 1. 四类固件速览

| 项 | Grbl | Marlin | EBB | K_AT |
| --- | --- | --- | --- | --- |
| 定位 | 通用 CNC/激光/写字机 | 3D 打印机主板 | EiBotBoard（AxiDraw 系） | 自动换纸写字机 |
| 行结束 | `\r\n` | `\n` | `\r\n` | 同 Marlin |
| 握手/识别 | 读开机横幅 `Grbl x.y`（正则取版本）；先发字节 24 软复位；随后 `$$` 拉设置 | 发 `M115`；响应含 `Marlin` / `FIRMWARE_NAME:Marlin`；版本正则 `x.y.z` | 发 `R`；响应 `EBB ... Version ...`；设置同步时按机型发 `V` 或 `VV` | 同 Marlin，识别条件为响应含 `K_AT` |
| 就绪 | `ok` | `ok`；`Resend: N` 重发 | `OK` | `ok` |
| 状态 | `<Idle|Run|...>` 状态报告，`[|,]` 分割取首字段 | 无统一状态行 | `QS` 等查询 | `paper ready`；`Error:` → 纸张/传感器告警 |
| 设置读取 | `$$` 返回 `$N=value (注释)` | `echo:` 行的 `M92/M203/M201` 参数解析 | 本地保存，写入时 `SC` | 同 Marlin |
| 笔控 | 舵机 / 步进 / 激光 / 生态舵机 | 舵机 / 步进 / 挤出机 / 风扇 | `SP,1` 抬 / `SP,0` 落 | `G1G90 E0.2/6 F4000` |
| 自定义起止 | `start_gcode` / `end_gcode` | 同 | 同 | 同 |

## 2. Grbl

- 程序开始：`startGcode` → `G21` → `G90` → `F{feed_rate}` → 抬笔。
- 程序结束：抬笔 → 落笔延时（`G4 P{delay}`）→ 抬笔延时（`G4 P{delay}`）→ `endGcode`。
- 空移/走线：`G0 X{x}Y{y}F{jog_speed}` 或 `G1 X{x}Y{y}F{feed_rate}`，坐标保留三位小数。
- 笔控按 `GrblSettings.type`：
  - `Stepper`：`G1G90 Z{zOff|zOn}F{zSpeed}`
  - `Laser`：抬 `M5`，落 `M3S{laserPower}`
  - `Servo` / `Servo_bachin`：`M3S{penUpPos}` / `M3S{penDownPos}`（`$6` 为生态舵机开关）
- 回原点：`G90G0 X0Y0`。
- 点动：固件 ≥ 1.1 用 `$J=G21G91 X{dx}Y{dy}Z{dz}F{feed}`；更老版本降级为 `G21G91 X..Y..`。
- 写设置：`$30={penUpPos}`、`$31={penDownPos}`、`$6={ecoServo?0:1}`；`$SLP` 休眠。
- 状态：`<...>` 行首字段映射为中文状态（`Alarm/Idle/Sleep/Run/Home/Jog`）；`error:N` 映射错误文案。
- 状态轮询：约 500ms 节拍发送 `?`，周期同步 `$$` 设置。

## 3. Marlin / K_AT

- 握手：`M115`；`echo:` 行解析步进/速度/加速度（`M92/M203/M201`）。
- 程序开始：`startGcode` → `G21` → `G90` → 点动归位类指令（`G0 X0Y0F{jogSpeed}`）。
- 程序结束：抬笔 → 延时（`G4 P{ms}`）→ 归位 → `endGcode`。
- 笔控按 `MarlinSettings.type`：
  - `Servo`：`M280 P0 S{penUpPos|penDownPos}`
  - `Stepper`：`G1G90 Z{penUpMM|penDownMM}F{zSpeed}`
  - `EStepper`：`G1G90 E{penUpMM|penDownMM}F{zSpeed}`
  - `Fan`：抬 `M107`，落 `M106 S{fanSpeed}`
- 点动：`G91` 后 `G0 X{dx}Y{dy}F{feed}`。
- 重发：`Resend: N` → `MachineEvent::Resend`，由流控回退对应行；默认逐行 `ok` 流控。
- **K_AT 覆盖**：笔控固定 `G1G90 E0.2 F4000`（抬）/ `G1G90 E6 F4000`（落）；收到 `paper ready` 发事件；
  `Error:` 触发缺纸/传感器告警；换纸动作 `G0 Y420 F8000` / `G0 X290 F3000`。

## 4. EBB

- 程序开始：`startGcode`；结束：先抬笔，再空移到累计坐标取反处（`XM`），再 `endGcode`。
- 笔控：落 `SP,0,{toolOnDelay_ms}`，抬 `SP,1,{toolOffDelay_ms}`。
- 移动：每一步按相对步进生成：
  - `dx_mm * mm_to_steps` 取整，**保留小数步累积**（跨步累加，避免长距离漂移）；
  - 速度换算 `v = speed/60 * mm_to_steps`，上限 25000 步/秒；
  - 时长 `dur_ms = round(max(|dx_steps|, |dy_steps|) / v * 1000)`，下限 1ms；
  - 输出 `XM,{dur_ms},{dx_steps},{dy_steps}`；
  - 固件应答里的时长字段用作节流依据（`SP` 第三字段或 `XM` 第二字段）。
- 设置：`SC,4,penUpPos`、`SC,5,penDownPos`、`SC,11,penUpSpeed`、`SC,12,penDownSpeed`、`V`（或换纸机型 `VV`）。
- 其他：`R` 复位；`EM,0,0`、`S2,0,4`；点动由累计坐标取反生成 `XM`。
- 参数：`mm_to_steps`、`max_pen_speed`、`max_pen_value`、`servo_speed`。

## 5. 框架抽象

```
Transport（tokio-serial / MockTransport）
   │  write_line / read_line
   ▼
FirmwareDriver  ←─ 状态机：Disconnected → Handshaking → Ready → Running → Ready
   │  持有 Dialect、Transport、PenConfig、LinePump
   ├─ run_job(&Toolpath)：逐 Action 调 Dialect → CommandStream → LinePump（流控）→ Transport
   ├─ jog/home/send_raw/apply_settings
   └─ EventSink：Connected / Response / Status / Resend / Error / Progress / JobFinished
```

### 5.1 分层

| 层 | 类型 | 是否 I/O | 测试方式 |
| --- | --- | --- | --- |
| 方言 | `ps_gcode::dialect::{GrblDialect, MarlinDialect, EbbDialect, KatDialect}` | 否 | 输入动作/档案断言命令字符串；输入响应行断言解析结果 |
| 作业流 | `ps_gcode::job::{Action, Toolpath, plan}` | 否 | 对 `Artwork` 断言动作序列 |
| 传输 | `ps_machine::transport::{Transport, SerialTransport, MockTransport}` | 是 | 内存回环 |
| 驱动 | `ps_machine::driver::{GrblDriver, MarlinDriver, EbbDriver, KatDriver}` | 是 | `MockTransport` + 协议仿真器 |
| 编排 | `ps_app` 的设备会话 | 是 | 假硬件端到端 |

### 5.2 驱动状态机

```
Idle ──connect()──▶ Opening ──port ok──▶ Handshaking ──banner/ok──▶ Ready
                                               │ 超时/错误                │
                                               ▼                         ├─ run_job ─▶ Running（流控中）
                                            Failed ◀───── error/alarm ────┘                │
                                                                                          ├─ 完成 ─▶ Ready
                                                                                          └─ cancel ─▶ Stopping ─▶ Ready
```

- 连接超时、握手超时、行应答超时均可配置（默认：打开 3s、握手 5s、单行 5s）。
- `GrblDriver` 连接后发软复位字节（0x18）并等待横幅；`MarlinDriver` 发 `M115`；`EbbDriver` 发 `R`；`KatDriver` 复用 Marlin 并加 `K_AT` 判定。
- 任何 I/O 错误 → `Failed` 并发 `MachineEvent::Error`，上层可发起重连。

### 5.3 行泵（流控）

- **AckPerLine（默认）**：发送一行 → 等待 `Ok`（或 `Status`/`Info` 等非阻断行）→ 发下一行；`Error` → 中止并上报；`Resend(n)` → 回退到第 n 行重发（Marlin）。
- **EbbPacing**：EBB 的 `OK` 仅表示语法接收，按应答返回的时长对待发队列节流，保持运动队列不溢出。
- **CharacterCounting**：Grbl ≥1.1 按 RX 缓冲预算批发送，提高高波特率下的吞吐。
- 暂停/停止：取消令牌触发后，驱动在安全点停止发送并下发固件级 stop。
- 单步模式：每行后等待显式继续再发下一行。

### 5.4 设置同步

| 固件 | 同步命令 | 说明 |
| --- | --- | --- |
| Grbl | `$30=..`、`$31=..`、`$6=..` | 仅固件 ≥1.1 且非步进笔控时执行 |
| Marlin | 无 | 仅使用本地参数生成笔控指令 |
| EBB | `SC,4/5/11/12` + `V`/`VV` | 写入笔位与速度 |
| KAT | 继承 Marlin | — |

## 6. 事件模型

```rust
pub enum MachineEvent {
    Connected { firmware: Firmware, version: Option<String> },
    Disconnected,
    CommandSent(String),                  // ">>> ..."
    Response(String),                     // "<<< ..."
    Ok,
    Error(String),                        // 固件 error:N / Error: / I/O
    Resend(u32),
    Status { state: String, position: Option<Point> },
    Info(String),
    Progress { sent: usize, total: usize },
    JobFinished(JobOutcome),
}
```

- 命令日志 = 订阅 `CommandSent` / `Response` 的视图。
- 状态栏 = `Connected` / `Status` / `Progress` 的视图。
- 上报通道：`tokio::sync::mpsc::UnboundedSender<MachineEvent>`，由 `ps-app` 统一扇出到 GUI 与日志。

## 7. 测试用仿真器

`ps-machine::testing` 提供按脚本应答的 `MockTransport`：

- `GrblSim`：首行 `Grbl 1.1h`，`$$` 输出设置表，`?` 输出 `<Idle|MPos:0,0,0>`，每条命令回 `ok`，可注入 `error:2`。
- `MarlinSim`：`M115` 回 `FIRMWARE_NAME:Marlin 2.0`，`echo:` 设置行，可注入 `Resend: N` 验证回退。
- `EbbSim`：`V`/`R` 回 `OK`/版本串，`XM`/`SP` 回带时长的应答，校验步数/时长算式。
- `KatSim`：Marlin 基础 + `K_AT`、`paper ready`、`Error:`。
- 端到端：用内存回环跑通「握手 → 设置 → 回零 → 点动 → 抬落笔 → 完整作业」。

## 8. 真机验证建议

- 首次连接先确认握手横幅与固件版本识别正确，再用「写入机器设置」同步笔位。
- 用低速、小页面的短作业验证笔控与坐标方向，再逐步提高速度。
- 仿真器与预检不能替代硬件急停与限位开关；激光模式请勿直视光路。
