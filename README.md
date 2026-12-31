# Open Hardware Protocol

**[v2.4.0](CHANGELOG.md)** · [协议 2.0](docs/protocol.md) · [本机和远程调用](docs/exchange.md) · [兼容性测试](docs/validation.md) · [Rust 2024](Cargo.toml) · [MIT](LICENSE)

Open Hardware Protocol（OHP）让 AI 应用通过同一套 MCP 工具查找设备、读数、执行授权动作并查询结果。Rust 网关负责和现场硬件通信。默认运行离线模拟。

A Rust MCP gateway for IoT devices, instruments, printers, cameras and robots. Runs offline by default.

[快速上手](#快速上手) · [桌面服务](desktop/README.md) · [接入其他平台](docs/desktop-bridge.md) · [服务器发现设备](#业务服务器如何发现硬件) · [LLM 调用](#llm-如何通过-mcp-调用设备) · [支持的硬件](#支持控制哪些硬件) · [物联网接入](docs/iot.md) · [协议规范](docs/protocol.md) · [验证范围](docs/validation.md) · [版本记录](CHANGELOG.md)

## 架构图

![AI 应用经 MCP 连接 Rust 网关，网关用不同驱动访问物联网设备、本机外设和机器人](docs/architecture.svg)

### 协议如何工作

**Rust 网关是工位上的 MCP 服务器。** 工位就是连接硬件的电脑。AI 应用或工位程序作为 MCP 客户端启动网关，通过 [stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) 收发 JSON-RPC 消息，每行一条。OHP 定义设备信息、能力参数和执行回执。

- **网关建立目录**　启动时读取[工位配置](examples/bench.json)，按 `target_id` 建立[设备目录](src/catalog.rs)，记录位置、用途和能力。`discover_devices` 只查已登记的目标，不扫描局域网。设备在目录中仍可能离线，实机模式下用 `read_device_status` 调用驱动检查连接。
- **驱动与硬件通信**　[驱动](src/drivers)把同一类请求翻译成设备自己的指令。例如，读取温度可以通过 HTTP 取 JSON 字段，也可以通过 Modbus 读寄存器。标签机由系统打印队列驱动，USB 线连接在工位上。地址、密钥和寄存器映射保留在本机。

### 业务服务器如何发现硬件

**工位主动上报，业务服务器根据心跳维护设备列表。** 以共享标签打印为例，工位通过 HTTPS 或 SSH 隧道里的 HTTP 轮询服务器，服务器在响应中返回任务。工位无需开放入站端口。

OHP v2.3.0 将本机发现和硬件识别集中到 [ohp-discovery](crates/ohp-discovery/src/lib.rs)。Rust 应用可直接调用 `ohp_discovery::discover()`，其他应用可读取 `open-hardware-local discover` 输出的 JSON。两种入口均只读取本机状态，设备接入仍由应用授权。详见[本机发现](docs/bench.md#本机发现)。

网关可在设备状态中返回[跨工位硬件标识](docs/protocol.md#跨工位硬件标识)。支持能核实 USB 序列号的标签机和串口设备。业务系统可据此在更换电脑后找到原设备，再由管理员确认连接。

[OHP 桌面服务](desktop/README.md) 1.7.0 使用 OHP 2.4.0 的发现库。支持开机自启、离线使用、[切换平台](docs/desktop-bridge.md)和网页设备接入。每次只连接一个平台。桌面程序和[命令行工位](desktop/legacy/README.md)在本仓库独立构建。设备登记、管理员审批和共享队列由业务服务器提供。下图展示其他应用如何通过本机网关接入共享队列。

```mermaid
sequenceDiagram
    participant A as AI 应用
    participant S as 业务服务器
    participant W as 工位程序
    participant G as 本机 OHP 网关
    W->>G: 通过 MCP 查询设备和状态
    G-->>W: 01 号就绪，纸型 30 × 20 mm
    W->>S: 认证轮询，上报设备状态
    S-->>W: 暂无任务
    A->>S: 通过 MCP 查询可用打印机
    S-->>A: 01 号可用
    A->>S: 提交 30 × 20 mm 标签
    S-->>A: 返回任务号
    W->>S: 下一次轮询
    S-->>W: 返回匹配的任务和任务号
    W->>G: 取得执行权后调用 label_print_v2
    G-->>W: 执行回执，运行中可按原号查询
    W->>S: 回传执行结果
    A->>S: 按任务号查询
    S-->>A: 01 号机，系统队列已受理
```

下面三个 HTTP 接口是业务系统的集成示例，OHP 网关本身只提供本地 MCP 接口。

| 工位主动发起的请求 | 服务器如何处理 |
| --- | --- |
| `POST /v1/poll` | 从凭据识别工位，按工位和队列更新纸型、就绪状态和心跳时间。返回匹配的任务及领取凭证，暂无任务时返回 `204` |
| `POST /v1/jobs/{id}/begin` | 核对领取凭证和有效期。确认成功后，工位把任务号作为 OHP 的 `request_id`，调用设备池 |
| `POST /v1/jobs/{id}/receipt` | 保存实际队列、系统任务号和执行状态，供业务页面或 AI 按原任务号查询 |

**服务器选工位，网关选实体机。** 心跳过期的工位退出派单。工位在线时，某台打印机仍可能缺纸。网关从池中选择已授权、就绪且纸宽和走纸长度分别匹配的打印机，30 × 20 和 20 × 30 是两种纸型。

**增加同型号打印机**时，给新机器建立独立系统队列，在配置里登记唯一编号、纸型和所属池，更新工位程序的队列映射并重启。下次上报后，服务器就能列出新机器。换纸时也要更新登记，USB 连接状态无法说明装的是哪卷纸。

**扩展到秤、相机或机器人**时，业务系统可以用 `station_id` 和 `target_id` 标识设备。首次登记或 `revision` 变化时，同步允许公开的位置、用途、能力和参数约束。日常心跳只需更新状态与时间。比如查找能称重的设备，可按 `weight_read_v2` 筛选，无需按品牌写查询逻辑。

### LLM 如何通过 MCP 调用设备

**接入共享队列时**，LLM 通过 AI 应用调用业务服务器提供的查询、提交和查结果工具。工位程序负责调用本机 OHP。**直接接入 OHP 时**，AI 应用自己启动网关，按下面的步骤调用。两种入口选一个，避免同一任务提交两遍。

客户端[初始化](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)时先发 `initialize`，收到响应后发 `notifications/initialized`，再用 [`tools/list`](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) 取得工具名、说明和输入格式。模型根据用户请求选择工具和参数，AI 应用核对授权并发送 `tools/call`。调用成功后，应用可读取 `result.structuredContent`。较早的 MCP 版本从 `result.content[0].text` 读取 JSON。

**`tools/list` 回答“能做什么”，`discover_devices` 回答“有哪些设备能做”。** 增加同类设备时可以复用已有工具。

例如用户说“打印一张 30 × 20 mm 的 OHP-TEST1 标签，告诉我是哪台打的”。下面使用[内置模拟](examples/registrations.json)的编号，按[快速上手](#快速上手)启动 `hardware-sim` 即可复现。

| 步骤 | MCP 工具 | 模型依据什么做决定 |
| --- | --- | --- |
| 找设备 | `discover_devices` | 传 `{"device_type":"label_printer"}`，找到设备池 `shared-labels` 和通过 `via_pool` 关联的实体机 `sample-printer-01` |
| 看参数 | `describe_device` | 查池的 `revision` 和各能力的 `effectiveInputSchema`，了解必填项、类型和范围。查实体机可得型号、位置和用途 |
| 查状态 | `read_device_status` | 对实体机检查 `online`、`ready`、`valid_until` 和 `details.paper`。过期就重新读取 |
| 发任务 | `label_print_v2` | 向**设备池**提交纸型、编码和新的 `request_id`，由网关选机 |
| 查结果 | `get_device_job` | 用同一个 `request_id` 查询 `state`、实际设备 `actual_device_id` 和系统任务号 `result.spool_job` |

下面是第 4 步的完整 MCP 请求。为便于阅读分行展示，实际通过 stdio 发送时压成一行。

```json
{
  "jsonrpc": "2.0",
  "id": 5,
  "method": "tools/call",
  "params": {
    "name": "label_print_v2",
    "arguments": {
      "target_id": "shared-labels",
      "revision": 1,
      "request_id": "d34b3589-1293-44cf-a271-c2f15d7a2f00",
      "params": {
        "paper": {"width_mm": 30, "feed_mm": 20},
        "codes": ["OHP-TEST1"]
      }
    }
  }
}
```

第 5 步调用 `get_device_job` 时，`arguments` 只需传 `{"request_id":"d34b3589-1293-44cf-a271-c2f15d7a2f00"}`。

`id` 只关联一次 RPC 的请求和响应。`request_id` 跟踪整个任务。网关校验目标、修订号、权限和参数后，先把请求号和摘要写入 [SQLite](src/journal.rs)，再派发动作。超时后先查原任务，避免重复出签。

在模拟中，上例返回 `simulation: true`、`actual_device_id: "sample-printer-01"` 和 `result.spool_job: "SIM-1"`，不会出纸。实机上，`submitted` 表示系统队列已受理。若 `result.physical_output` 仍为 `unknown`，模型应回答“01 号机已接单，尚未确认出纸”。

**实机控制**需要工位配置中的 `permit` 授权和启动参数 `--enable-control`。客户端应同时核对发现结果中的 `simulation`、`control_enabled` 和本次会话的工具列表。更多示例见[调用约定](docs/protocol.md#调用约定)和[外设接入](docs/bench.md)。

### 只读查询示例

例如，读取样品间的温度。下面是 `tools/call` 的 `params`，可在内置模拟中使用。

```json
{
  "name": "telemetry_read_v2",
  "arguments": {
    "target_id": "room-climate",
    "revision": 1,
    "params": {"point": "temperature"}
  }
}
```

[示例配置](examples/iot.json)把 `temperature` 映射到 `/sensors/temperature_tenths`。原始值 `235` 乘以 `0.1` 得到 **23.5 °C**。换用其他型号时，只要字段或寄存器能表达同一测点，修改配置即可。完整交互见[接入指南](docs/iot.md)。

## 支持控制哪些硬件

以下驱动已实现。**验证使用模拟对端，具体机型仍需实机验收。** 接入前请核对设备接口、固件和输出格式。

### 物联网与工业仪表

| 硬件示例 | 通信协议 | 可调用的功能 | 当前边界 |
| --- | --- | --- | --- |
| 温湿度计、[Shelly Plus 1PM](https://shelly-api-docs.shelly.cloud/gen2/Devices/Gen2/ShellyPlus1PM/) | HTTP(S) + JSON | GET 读取嵌套字段并换算单位，可按配置 POST 单个属性 | 读写必须同源。Shelly 示例只读功率、电压和输出状态 |
| [小米温湿度计](https://www.zigbee2mqtt.io/devices/WSDCGQ01LM.html)、[宜家调光灯](https://www.zigbee2mqtt.io/devices/LED2103G5.html) | MQTT 3.1.1 + JSON，可用 TLS | 订阅状态，按枚举或范围设置开关、亮度 | Zigbee 设备需经 Zigbee2MQTT。按需等待新消息，忽略保留消息 |
| 电能表、PLC、远程 I/O | Modbus TCP | 按单元号读取线圈、离散输入和寄存器 | 仅读取功能码 01–04。支持有符号数、浮点数和双寄存器换序 |
| RS-485 温度探头、门磁模块 | Modbus RTU | 按从站地址读同类测点，核验帧长度和 CRC | 只读。同一总线的串口参数须一致，从站地址须唯一 |

[四种协议配置](examples/iot.json) · [三款设备配置](examples/connected-devices.json) · [测点与属性映射](docs/iot.md) · [驱动实现](src/drivers/iot)

### 标签打印、称重、拍摄与扫码

| 硬件 | 系统或通信协议 | 可调用的功能 | 当前边界 |
| --- | --- | --- | --- |
| 得力 DL-320 PRO 等系统标签机 | [CUPS](https://openprinting.github.io/cups/doc/man-lp.html)、IPP，macOS / Linux | 按纸宽与走纸长度选机、打印二维码和文字、查任务号及可用的 IPP 状态 | 需要系统打印队列。纸型由操作者登记。系统完成与出纸分开记录 |
| Windows 标签机 | [Win32 GDI](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-startdocw)、系统打印队列 | 同一打印工具，核对驱动纸型、获取后台任务号 | 需要厂商驱动，暂不回读 Windows 作业状态 |
| 安衡格式电子秤 | RS-232 / USB 转串口，8N1，ASCII | 连续输出或 R 应答，核验稳定净重，g / kg 转克 | 只接受约定的 ST,NT 帧。不调整秤的零点或皮重 |
| 侧拍、俯拍 USB 相机 | UVC，macOS AVFoundation、Linux V4L2、Windows DirectShow | 按实例档位拍摄 JPEG / PNG，单帧读取二维码 | 使用自动曝光，图片留在本机。无法确定唯一二维码时拒绝选择 |
| 串口扫码器 | USB CDC / RS-232，UTF-8 行协议 | 限时接收单个码 | 等待物理触发或设备自动识读。暂不含键盘模拟模式 |

查看[本机驱动指南](docs/bench.md)、[驱动源码](src/drivers)或选择配置示例 [macOS](examples/bench.json) · [Linux](examples/bench-linux.json) · [Windows](examples/bench-windows.json)。

### 3D 打印机、移动机器人与机械臂

| 硬件和接入条件 | 通信协议 | 可调用的功能 | 当前边界 |
| --- | --- | --- | --- |
| 3D 打印机，已接入 [OctoPrint](https://docs.octoprint.org/en/main/api/job.html) | HTTP(S) REST，JSON | 查询当前作业，暂停、继续、取消 | 只操作当前任务，不上传模型、不发任意 G-code |
| Klipper 3D 打印机，如配置了 [Moonraker](https://moonraker.readthedocs.io/en/latest/external_api/printer/) 的 Voron | HTTP(S) REST，JSON | 查询打印状态，暂停、继续、取消 | 需要 `print_stats` 和相应的打印控制接口 |
| AGV / AMR，如运行 Nav2 的 [TurtleBot3](https://github.com/ROBOTIS-GIT/turtlebot3/tree/main/turtlebot3_navigation2) | ROS 2 Nav2，经 rosbridge WebSocket(S) | 检查导航服务，前往登记站点，查结果，取消本会话目标 | 目标点固定在现场地图，只接受站点名 |
| 支持 [VDA 5050 2.1.0](https://github.com/VDA5050/VDA5050/blob/2.1.0/VDA5050_EN.md) 的搬运车 | MQTT 3.1.1，可用 TLS，JSON | 读取行驶、暂停、工作模式，发送 `startPause`，按动作 ID 核对 | 需调度系统授权。未实现派单、恢复行驶或交通管制 |
| [Universal Robots e-Series](https://www.universal-robots.com/manuals/EN/HTML/SW5_23/Content/prod-dashboard/Dashboard_table.htm)，如 UR5e、UR10e | Dashboard Server，TCP 29999 | 查询、暂停、停止当前程序 | 不加载或启动程序，不解锁保护停机 |
| ROS 2 机械臂，如配置了关节轨迹控制器的 [OpenArm](https://github.com/enactic/openarm_ros2/blob/main/openarm_bimanual_moveit_config/config/openarm_v1.0/ros2_controllers.yaml) | ROS 2 `FollowJointTrajectory`，经 rosbridge WebSocket(S) | 核对起始关节位置，执行预审轨迹，查结果，取消本会话目标 | 仅旋转关节。需要新鲜的 JointState、已验证的轨迹、独立限位和现场联锁 |

接入同一类新设备只需增加登记记录。两台不同品牌的 3D 打印机共用 `print3d_control_v2`。给打印台 A 只授权暂停，给打印台 B 授权暂停和继续，AI 从 `describe_device` 就能看到区别。

### 仍为离线示例

物控板的定时补光、数字输入变化和数粒机任务目前只有功能定义与模拟实现。

[全部功能定义](capabilities) · [设备和池的登记样例](examples/registrations.json) · [20 个调用样例](examples/calls.json)

## 快速上手

[Mac 客户端 1.7.0](https://github.com/xuyuan-hub/open-hardware-protocol/releases/tag/desktop-v1.7.0) 随附两个命令，支持 Apple 芯片和 Intel。下载解压后打开应用。已使用独立网关的用户请[更换一次启动路径](desktop/README.md#mac-现有工位只需更换一次路径)，之后网关就会随客户端自动更新。预编译包未经 Apple 公证。

```sh
"$HOME/.scientex-hardware/ohp/bin/open-hardware" --check
"$HOME/.scientex-hardware/ohp/bin/open-hardware-local" discover
```

**从源码安装**，需要当前稳定版 Rust、Cargo 和本机 C 编译工具链。网关、协议校验、任务记录、二维码排版和驱动调度均由 Rust 实现。运行核心程序无需 Python。Windows GDI 打印和 Linux、Windows 相机用到可选的 Python 辅助程序。macOS 相机另用 Swift，具体见[外设接入](docs/bench.md)。

```sh
git clone --branch v2.4.0 https://github.com/xuyuan-hub/open-hardware-protocol.git
cd open-hardware-protocol
cargo run --locked -- --check
cargo run --locked -- --demo
cargo install --locked --path .
```

`--demo` 执行 20 个内置调用并输出标为 `simulation: true` 的回执。省略参数时启动离线 MCP 服务。将下方 `command` 换成可执行文件的绝对路径。Windows 使用 `open-hardware.exe`。工位配置和调用请使用协议 2.0 及 `_v2` 功能名，升级步骤见[版本记录](CHANGELOG.md)。

```json
{
  "mcpServers": {
    "hardware-sim": {
      "command": "/path/to/open-hardware",
      "args": []
    }
  }
}
```

### 从一句话到一次调用

例如让 AI “查一下打印台 A，正在打印就暂停”。模型先用 `discover_devices` 按 `print3d_control_v2` 筛选，再用 `describe_device` 和 `read_device_status` 核对设备、修订号和当前状态。下面是发送给 `print3d_control_v2` 的**模拟输入**。

```json
{
  "target_id": "print-a",
  "revision": 1,
  "request_id": "3ac8ba70-10e7-46cd-b2ea-5dd78c7b20e2",
  "params": {"command": "pause"}
}
```

用 `get_device_job` 和同一个 `request_id` 查回执。每次新动作生成新 UUID。发生超时时先查原编号，避免重复下发。命令被受理和物理动作已完成分别记录。

## 接入实际设备

传感器、仪表和智能灯具见[物联网接入](docs/iot.md)。打印机、电子秤、相机和扫码器见[外设接入步骤](docs/bench.md)。接入机器人与 3D 打印机时按下列步骤配置。

1. 复制 [station.json](examples/station.json) 到版本库外，保留实际设备。填写位置、控制端地址、允许的动作和预设。示例地址使用 `.invalid`，示例坐标和轨迹只用于模拟。
2. 先执行下方第一行离线检查，再用第二行启动只读 MCP。stdio 服务由客户端启动并经标准输入输出通信。密钥通过本地环境变量提供。
3. 按[接入指南](docs/adapters.md)逐台验收。经现场授权并确认设备侧保护有效后，才在客户端启动参数中增加 `--enable-control`。只开放 `permit` 内的动作。物联网设备只读时使用 `["read"]`。

```sh
open-hardware --config /path/to/station.json --check
open-hardware --config /path/to/station.json
```

这是单工位、单操作者的参考实现。请在受管网络运行，勿向公网暴露设备端口。导航、关节轨迹、恢复打印均可能引起运动。软件暂停和取消不能替代急停。出现 `review` 时先在控制器上核实实际状态，[按原请求号处理](docs/protocol.md#结果不确定时)。

## 开发与验证

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Rust 测试使用本地回环服务、离线标签和合成图像。[验证范围](docs/validation.md)列出了覆盖路径。新增驱动时，提交功能模板、脱敏登记、状态与执行代码、正常和异常回执测试，并同步更新上表。详见[开发约定](docs/protocol.md#扩展设备)。

Open Hardware Protocol 使用 MCP 作为模型侧入口。各厂商名称和链接用于说明接口适配条件。
