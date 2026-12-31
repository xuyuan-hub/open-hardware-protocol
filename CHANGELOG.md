# 版本记录

## 桌面客户端 1.7.0

- 登记串口时直接选择电子秤的读数方式、扫码或仅登记。管理员通过后才启用，平台不能代替用户选择。
- 已接入的串口可以从网页修改用途或停止读取，保留原编号和历史。旧登记与旧网页继续可用。
- 随附 OHP 网关 2.4.0。公开接口见 [桌面接入指南](https://github.com/xuyuan-hub/open-hardware-protocol/blob/desktop-v1.7.0/docs/desktop-bridge.md)。

## OHP 2.4.0 和桌面客户端 1.6.0

- 桌面服务用随附网关执行本机和远程请求。新增 PDF 打印，保留模板标签打印，Windows 使用系统 PDF 和 GDI 组件。
- 在 OHP 设置中按平台和设备授权串口及相机。更换平台后凭据、授权、回执和任务记录分开保存。
- 发布[调用规范、扩展驱动和独立互操作测试](docs/exchange.md)。协议标识仍为 2.0，已配对设备无需重新登记。服务端须先支持新版轮询。

## OHP 桌面客户端 1.5.0

- 可在本机开启或关闭开机自启。后台进程以设备使用者身份运行。
- 可添加兼容平台、切换平台或选择「仅本机」。各平台独立保存登记和回执，保留旧版已有登记。
- 通用构建默认离线。网站通过发行配置提供初始平台和更新源。网关及设备发现库仍为 2.3.5。

## v2.3.5 和 Scientex OHP 桌面客户端 1.4.1

- 同一任务 UUID 的大小写变化不再产生第二项任务。保留旧回执，遇到历史重复编号时停止执行并报告冲突。
- 按协商的 MCP 版本提供工具信息和调用结果。损坏的输入行不再打断后续消息，输出断开时等待在途任务写完回执。
- Windows 打印服务异常时仍可发现串口和相机。统一处理 COM 端口名称的大小写。

## v2.3.4 和 Scientex OHP 桌面客户端 1.4.0

- 支持为没有出厂序列号的 USB 串口发起手动登记，核对所选端口后只报告连接状态。
- 修正 Windows 发现脚本中 COM 端口的判断，增加两台同型号转接器的模拟测试。

## v2.3.3 和 Scientex OHP 桌面客户端 1.3.1

- 合并 [PR #2](https://github.com/xuyuan-hub/open-hardware-protocol/pull/2)。macOS 读取 USB 接口类型，能够发现没有出厂序列号的 PL2303 转接器。系统尚未提供串口时，可查看 USB 型号代码。
- 本机工具显示 `local_serial`。Mac 用户也可以在浏览器直接打开 `http://127.0.0.1:18764/` 检查串口。同型号的多根转接线分别列出。

## v2.3.2 和 Scientex OHP 桌面客户端 1.3.0

- USB 串口不再因缺少可验证的序列号被忽略。此类端口仅供本机选择，不参与跨电脑匹配。
- macOS 客户端内置网关与本机工具，沿用同一份签名更新。已配置的工位只需[更换一次启动路径](desktop/README.md#mac-现有工位只需更换一次路径)。

## v2.3.1 和 Scientex OHP 桌面客户端 1.2.1

- [PR #1](https://github.com/xuyuan-hub/open-hardware-protocol/pull/1) 修复 macOS 下使用 PL2303 转接线、9600 波特率的电子秤可能只返回空字节的问题。连续读取会先清除启动时积存的旧数据，再恢复配置的读取超时。
- 桌面客户端 1.2.1 使用 OHP 2.3.1 的发现库。1.2.0 可通过签名更新升级。独立网关的串口驱动需随网关单独升级，协议版本仍为 2.0。

## Scientex OHP 桌面客户端 1.2.0

- Windows、macOS 和 Linux 客户端支持[签名自动更新](desktop/README.md#自动更新)。首次安装 1.2.0 后，程序在空闲时自动切换到新版，启动失败可退回原版本。
- 本机设备列表新增 `autoUpdate` 字段。OHP 发现库仍为 2.3.0，设备标识和授权保持不变。

## v2.3.0

- 新增 [ohp-discovery](crates/ohp-discovery/src/lib.rs) Rust 库和 `open-hardware-local discover` 命令，网关与桌面应用共用本机 USB 发现、打印队列关联、硬件标识和冲突判断。
- Windows 在 WMI 缺少队列标识时核对当前在线的 USBPRINT 节点和系统保存的关联。无需修改注册表。macOS 与 Linux 将 CUPS 记录和已连接的 USB 设备核对。
- 本机发现不再使用 Python 脚本。协议仍为 `open-hardware-protocol/2.0`，既有硬件标识和 MCP 设备目录的权限范围保持不变。

## v2.2.0

- 在设备状态中增加可选的 [硬件标识](docs/protocol.md#跨工位硬件标识)。标签机和 USB 串口设备可在更换电脑后保留同一标识。原始序列号留在本机。
- 沿用 `open-hardware-protocol/2.0`、原有设备配置和动作格式。旧网关和无法确认设备身份的驱动可以省略该字段。

## v2.1.0

- 增加 [HTTP JSON、MQTT JSON、Modbus TCP 和 Modbus RTU](docs/iot.md) 四种接入方式。`telemetry_read_v2` 统一读取测点，`property_set_v2` 支持授权的 JSON 属性写入。Modbus 只读。
- 增加[设备配置](examples/connected-devices.json)和[架构图](README.md#架构图)。模型可以按位置、工位、设备类型和能力组合筛选，再查看每台设备的参数约束。
- 网关按目标和工具建立索引，启动时编译参数与回执校验规则，HTTP 驱动共享连接池。写入结果区分接口受理与现场核实。
- 沿用 `open-hardware-protocol/2.0` 和既有设备登记格式。新能力按 `2.1.0` 版本登记。离线演示提供 18 个设备和设备池、14 种能力、19 个 MCP 工具及 20 条调用样例。
- 安装时先核对未完成的任务，再替换程序并对原配置运行 `--check`。登记新设备可从[通用配置](examples/iot.json)复制条目。更新已有设备的映射或权限时增加 `revision`。

## v2.0.0

- 主语言改为 Rust。入口位于 [src/main.rs](src/main.rs)，网关和任务管理位于 [src/gateway.rs](src/gateway.rs) 与 [src/journal.rs](src/journal.rs)。本地系统接口辅助代码集中在 [native](native)。
- 配置使用 `open-hardware-protocol/2.0`，12 个功能名统一以 `_v2` 结尾。MCP 工具、驱动和示例仅接受当前主版本。
- 升级前先核对旧版尚未完成的动作并停用旧进程。使用 [examples](examples) 重建私有配置，重新绑定设备，运行 `open-hardware --config <配置文件> --check`。在客户端改用新二进制，重新发现能力后再授权控制。
- 历史数据库保留作核对。新版单独创建 `.ohp2.sqlite3` 和 `.ohp2.artifacts`，不会导入或重放旧任务。禁止把已执行任务作为新任务重复提交。
- [验证范围](docs/validation.md)区分了模拟、回环、离线文件测试与实机验收。

## v1.1.0

项目更名为 Open Hardware Protocol，增加了命令 `open-hardware` 和 `open-hardware-local`。

- 新增 CUPS 和 Windows GDI 标签驱动、共享纸型路由、同号去重与 IPP 任务核对。
- 新增安衡格式串口秤、连续和应答模式、稳定净重检查以及独立的串口扫码适配器。
- 新增外置 UVC 相机的拍照与单帧二维码识别。照片留在本地。
- 发布 macOS、Linux 和 Windows 脱敏配置及离线标签预览命令。
- 运行 25 项自动化测试。系统接口部分使用模拟实现，未进行实机验收。

## v1.0.0

首个公开版本。

- 统一设备和设备池登记、位置、功能模板、实例约束、状态快照、请求追踪和回执。
- 提供 12 份功能定义、5 个公共 MCP 工具，以及 14 个模拟目标和调用样例。
- 实现 OctoPrint、Moonraker、Nav2、VDA 5050 2.1.0、UR Dashboard 和 ROS 2 关节轨迹适配器。
- 默认模拟。真实配置默认只读，动作按设备授权。SQLite 保存本地动作记录并阻止不确定任务被静默重发。
- 公开版本没有包含业务数据库、真实工位配置、打印凭据或现场照片。
