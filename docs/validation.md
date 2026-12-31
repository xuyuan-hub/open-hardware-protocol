# 兼容性与可靠性检查

## v2.3.5

| 范围 | 检查方法 | 需要实机确认 |
| --- | --- | --- |
| MCP 消息 | [四个会话版本](../tests/compatibility.rs)、批量消息、坏行后继续通信、非法编号不执行 | 各宿主的进程启动与权限 |
| 设备与参数 | [全部能力和示例配置](../tests/protocol.rs)、三个系统上的 USB 发现、无序列号时手动登记、重复标识拒绝自动选择 | 串口驱动、独占权限、插拔和实物核对 |
| 执行与恢复 | 并发重试、历史回执、同号异参、失联时停止重发、离线升级和失败回退 | 设备端完成或出纸凭据 |
| 现场接口 | [模拟串口](../tests/serial_stdio.rs)、[回环对端](../tests/loopback.rs)、[物联网设备](../tests/iot.rs) | 固件、单位、校准、相机权限和现场安全条件 |

在仓库根目录运行 `cargo test --release --locked --workspace`，然后运行 `cargo test --release --locked --manifest-path desktop/Cargo.toml`。在 Windows PowerShell 运行 `./crates/ohp-discovery/tests/windows-discovery.ps1` 及 `./.github/test-windows-discovery.ps1`，覆盖打印服务不可用时的 COM 口发现。发布流程单独在 Intel 和 Apple 芯片的 Mac 上构建并检查网关。

设备分三步核对。操作系统必须能列出连接，设备目录必须登记并授权相应功能，现场验收必须有真实结果。USB 转串口在线只说明转接器连接。带有相同厂商、型号和接口信息的无序列号设备无法自动区分。无法唯一识别时由使用者核实，不能将其他设备的任务自动转交给它。

## v2.3.1 验证范围

- Linux 工作区 43 项测试和桌面客户端 10 项测试通过。macOS 的 PL2303 启动数据和超时恢复用例使用伪终端，见 [PR #1](https://github.com/xuyuan-hub/open-hardware-protocol/pull/1)。发布包由 macOS 作业运行工作区测试后构建。
- 桌面客户端按 Windows x64、macOS 通用版、Linux amd64 分发。发布前核对三个安装包与签名清单，使用 1.2.0 验证缓存损坏、启动失败回退，并在上线后验证自动升级和离线重启。

## v2.3.0 验证范围

在 Linux 上运行 `cargo test --workspace --release --locked`，覆盖共享发现库、网关状态、模拟设备和回环服务。通过 `pwsh -NoProfile -File crates/ohp-discovery/tests/windows-discovery.ps1` 模拟 Windows 的 WMI、注册表及在线 PnP 节点，检查同型号双机、换口、缺少标识、离线父设备和关联冲突。未在实体打印机上出纸。

## v2.2.0 验证记录

在 Linux 上通过 37 项 Rust 测试。另用模拟设备数据核对了当时的 Python 适配器在 CUPS 与 Windows 下的硬件标识、重复序列号和无效标识。

## v2.1.0 验证记录

本版使用 macOS arm64 与 Rust 1.96.1 构建。通过 36 项 Rust 测试。测试覆盖离线模拟、系统虚拟串口与本机回环对端。没有向真实打印队列提交作业，没有打开真实摄像头，也没有驱动机器人运动。

## 如何复现

在仓库根目录执行以下命令。测试会在本机回环地址监听临时端口，使用临时 SQLite 文件。虚拟串口测试仅在 Unix 上启用。

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- --check
cargo run --locked -- --demo
```

| 测试 | 覆盖内容 |
| --- | --- |
| [协议与配置](../tests/protocol.rs) · 10 项 | MCP 初始化、发现与状态，20 条示例调用，设备约束与版本拒绝，三平台配置，私有字段隔离，重复请求、纸型方向、重启后待匹配记录和 PDF 尺寸 |
| [物联网](../tests/iot.rs) · 11 项 | 位置和能力筛选、授权及类型约束、共享总线、100 个逻辑电表登记、HTTP 读写与断连、MQTT 保留消息及 PUBACK、Modbus TCP 错帧、探测范围、三款设备的报文映射 |
| [回环通信](../tests/loopback.rs) · 9 项 | OctoPrint、Moonraker、UR Dashboard、VDA 5050、Nav2、ROS 2 机械臂。覆盖断连待核对、禁止重发、忽略保留消息、轨迹起始位置不符、取消请求与终态 |
| [串口与 stdio](../tests/serial_stdio.rs) · 2 项 | 网关进程通过私有 PTY 核对电子秤稳定克重，检查 Modbus RTU 请求字节、负温度换算和错误 CRC 拒绝 |
| [驱动单元测试](../src/drivers) · 4 项 | Modbus 数据类型、换序、异常帧及 CRC 向量，精确换算净重并拒绝异常帧，合成二维码回读，纸型匹配和设备启停筛选 |

100 个逻辑电表仅验证同一地址下的不同单元号、目录查找与参数校验。未测 100 台设备的并发吞吐。HTTP、MQTT 使用本机模拟服务。未连接真实代理、Zigbee 协调器、RS-485 总线或具体机型，TLS 证书链、现场时序及真实负载须另行验收。

## 发布包额外核对

- 使用独立 MCP 客户端启动编译后的二进制，初始化、列出 19 个工具、按位置筛选和读取属性约束、执行 20 个示例、查询写入回执并读取模拟打印机状态。
- 用两种不同编码，分别生成 30 × 20、20 × 10、25 × 25 mm 标签。通过 PDFium 按 203 和 300 dpi 渲染，再用 ZXing-C++ 解码。12 次解码均与输入相同。
- macOS 的 AVFoundation 辅助程序仅检查编译。真实取景、权限、焦距、光照、串口秤的实际帧格式、物理打印方向与出纸均需现场核对。Windows 和 Linux 的配置已通过结构校验，尚未在这两个系统上做实机验收。

## 现场验收

先确定设备与站点、接口、版本、操作权限，再用一项可核对的最小任务验收。打印机要同时核对出纸台号、张数、纸型、方向、实际扫码结果。更换耗材后同步更新登记。机器人必须由现场负责人验证控制器与保护措施。任务已提交、控制器确认和物理结果分别记录。
