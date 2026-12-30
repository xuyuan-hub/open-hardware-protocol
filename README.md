# Open Hardware Protocol

**[v2.1.0](https://github.com/xuyuan-hub/open-hardware-protocol/releases/tag/v2.1.0)** · [协议 2.0](docs/protocol.md) · [Rust 2024](Cargo.toml) · [MIT](LICENSE)

AI 应用通过同一套 MCP 工具查找设备、读数、执行授权动作并查询结果。Rust 网关负责和现场硬件通信。默认运行离线模拟。

A Rust MCP gateway for IoT devices, instruments, printers, cameras and robots. Runs offline by default.

[快速上手](#快速上手) · [支持的硬件](#支持控制哪些硬件) · [物联网接入](docs/iot.md) · [协议规范](docs/protocol.md) · [验证范围](docs/validation.md) · [版本记录](CHANGELOG.md)

## 架构图

![AI 应用经 MCP 连接 Rust 网关，网关用不同驱动访问物联网设备、本机外设和机器人](docs/architecture.svg)

### 协议如何工作

1. **登记和发现**　网关启动时读取本地配置，把每台设备的位置、用途、测点和允许的操作整理成[设备目录](src/catalog.rs)。AI 用 `discover_devices` 按位置、工位、类型或能力筛选，用 `describe_device` 取得修订号、参数范围和单位。地址、凭据、主题和寄存器映射留在本机。
2. **校验和通信**　[MCP 客户端](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) 通过标准输入输出发送 JSON-RPC。网关核对目标、修订号、授权和 JSON Schema，再把命名参数交给[设备驱动](src/drivers)。例如，读取 `temperature` 时，HTTP 驱动提取 JSON 字段，Modbus 驱动读取指定寄存器，两者都返回带单位的值。
3. **查询和控制**　读数直接返回。实际控制需要在工位配置中登记 `permit` 并用 `--enable-control` 启动。网关先把请求号和摘要写入 [SQLite](src/journal.rs)，再异步派发。用 `get_device_job` 查实际设备、状态和证据。接口受理后如需确认物理结果，还要回读设备。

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

物控板的定时补光、数字输入变化和数粒机任务目前只有功能定义与模拟实现。公共版通过本机配置登记设备，尚未实现跨网注册服务器。

[全部功能定义](capabilities) · [设备和池的登记样例](examples/registrations.json) · [20 个调用样例](examples/calls.json)

## 快速上手

**在 Apple 芯片的 Mac 上**，从 [v2.1.0 发布页](https://github.com/xuyuan-hub/open-hardware-protocol/releases/tag/v2.1.0) 下载 macOS arm64 压缩包和校验文件。在下载目录校验并解压后即可运行离线演示。预编译文件未经 Apple 公证，遇到系统拦截时可从下方源码构建。

```sh
shasum -a 256 -c SHA256SUMS
tar -xzf open-hardware-protocol-2.1.0-macos-arm64.tar.gz
cd open-hardware-protocol-2.1.0-macos-arm64
./open-hardware --check
./open-hardware --demo
./open-hardware --config examples/iot.json --check
```

**从源码安装**，需要当前稳定版 Rust、Cargo 和本机 C 编译工具链。网关、协议校验、任务记录、二维码排版和驱动调度均由 Rust 实现。运行核心程序无需 Python。Windows GDI 打印和 Linux、Windows 相机用到可选的 Python 辅助程序。macOS 相机另用 Swift，具体见[外设接入](docs/bench.md)。

```sh
git clone https://github.com/xuyuan-hub/open-hardware-protocol.git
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
