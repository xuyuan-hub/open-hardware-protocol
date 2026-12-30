# 物联网设备接入

同一台设备可以提供多个**测点**，例如温度、湿度和开关状态。允许修改的设置单独登记为**属性**，例如亮度。AI 通过 `telemetry_read_v2` 读取一个测点，通过 `property_set_v2` 设置一个属性。驱动负责解析设备报文，使用者无需知道设备地址或寄存器编号。

## 先跑通示例

在仓库根目录执行。前两条命令只检查配置，第三条运行内置模拟，均不连接实际设备。

```sh
cargo run --locked -- --config examples/iot.json --check
cargo run --locked -- --config examples/connected-devices.json --check
cargo run --locked -- --demo
```

[通用配置](../examples/iot.json)列出四种接法。模拟读数来自[本地样本](../examples/iot-samples.json)，写操作仅生成模拟回执，样本保持原值。下表列出预期读数。

| 设备 | 测点 | 报文映射 | 模拟值 |
| --- | --- | --- | --- |
| `room-climate` | `temperature` | HTTP 字段 `/sensors/temperature_tenths` 乘 0.1 | 23.5 °C |
| `work-light` | `power` | MQTT 消息中的 `/state` | OFF |
| `meter-a` | `voltage` | TCP 单元 1 的输入寄存器 0 乘 0.1 | 230.5 V |
| `door-a` | `open` | RTU 从站 7 的离散输入 0 | false |

## 换成自己的设备

1. 把示例复制到仓库外。保留所需的 `devices` 条目，各设备使用唯一的 `target_id`。设置 `station_id`、`title`、`location.label` 和 `category`。厂商型号未知时填 `null`。位置、名称和功能会对 AI 可见。
2. 根据厂商手册填写连接和测点，先用 `"permit":["read"]`。按示例把密码、令牌或串口路径交给启动进程的本地环境变量。配置中写变量名。`.invalid` 域名是占位符。
3. 执行 `open-hardware --config /path/to/devices.json --check`。通过后，将 [MCP 启动配置](../README.md#快速上手)的 `args` 改为 `["--config","/path/to/devices.json"]` 并重启客户端。核对设备位置、读数、符号和单位。
4. 需要写入时先配置属性和写入地址或主题，给指定设备增加 `set` 权限，并在启动参数中增加 `--enable-control`。每次修改映射、位置或权限都要递增 `revision`，检查后重启网关，再由客户端重新发现。

**可复用的型号配置**见 [connected-devices.json](../examples/connected-devices.json)。已用模拟对端核对下列报文。请对照实际固件和接入方式验收。

| 设备 | 使用的公开接口 | 部署时需要核对 |
| --- | --- | --- |
| [Shelly Plus 1PM](https://shelly-api-docs.shelly.cloud/gen2/Devices/Gen2/ShellyPlus1PM/) | GET [Shelly.GetStatus](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Shelly/) 后读取 [switch:0](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Switch/) 的 `apower`、`voltage` 和 `output` | 只读。当前 HTTP 驱动支持免认证或 Bearer。需要其他认证时使用受管代理，不要关闭设备认证 |
| [小米 WSDCGQ01LM](https://www.zigbee2mqtt.io/devices/WSDCGQ01LM.html) | Zigbee2MQTT 转发 `temperature` 与 `humidity` | 依赖设备主动上报。低频设备可能在 30 秒内没有新样本 |
| [宜家 LED2103G5](https://www.zigbee2mqtt.io/devices/LED2103G5.html) | 经 Zigbee2MQTT 的 [状态和设置主题](https://www.zigbee2mqtt.io/guide/usage/mqtt_topics_and_messages.html) 读写 `state`、`brightness` | 主题名按本地友好名称调整。开关只允许 ON 或 OFF，亮度是 0–254 的整数级别 |

Zigbee 设备需要已有的协调器和 Zigbee2MQTT 服务。网关连接 MQTT 代理。标有 `set` 的配置一旦启用控制，就允许相应属性写入。

## 从发现到核对结果

[MCP 初始化](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)后先用 `tools/list` 查看当前会话允许的工具。以下为通用配置中的工作灯，表中是传给 `tools/call` 的工具名和 `arguments`。示例请求号仅供演示，每个新动作生成新 UUID。

| 工具名 | 参数 | 检查内容 |
| --- | --- | --- |
| `discover_devices` | `{"location":"操作台","device_type":"light","capability":"telemetry_read_v2"}` | 位置、工位和设备编号 |
| `describe_device` | `{"target_id":"work-light"}` | 取得当前 `revision`、`facts` 和 `effectiveInputSchema` |
| `telemetry_read_v2` | `{"target_id":"work-light","revision":1,"params":{"point":"power"}}` | 最近一次调用期间收到的状态 |
| `property_set_v2` | `{"target_id":"work-light","revision":1,"request_id":"f602d101-2153-4c92-9c50-475e6de2db11","params":{"property":"power","value":"ON"}}` | 首次提交实际动作后返回 `running` |
| `get_device_job` | `{"request_id":"f602d101-2153-4c92-9c50-475e6de2db11"}` | 轮询原请求号，看 `actual_device_id`、`state` 和 `evidence` |
| `telemetry_read_v2` | `{"target_id":"work-light","revision":1,"params":{"point":"power"}}` | 单独核对下一条状态。没有新的上报时保持未确认 |

`read_device_status` 可选。它按测点名排序，尝试读取首个测点。成功时返回 `details.checked_point` 和 `write_verified: false`。此检查会产生一次读取，无法证明其他测点均正常。MQTT 设备若只上报一次，宜直接读取所需测点。

## 协议实现

### 测点和属性

[配置解析](../src/drivers/iot/profile.rs)在启动时完成。每台设备可声明 1–256 个测点、最多 64 个属性。名称由小写字母、数字与下划线组成，以字母开头，最长 48 个字符。超时 `timeout_ms` 范围为 100–30000 毫秒。

- `points` 的值为数字、布尔值或最长 256 字符的非空字符串。数字按 `原始值 × scale + offset` 换算，默认系数 1、偏移 0。仅数字可带单位。`received_at` 表示网关收到并解析数据的时间，设备采样时间可能更早。
- `properties` 的 `field` 指定一个 JSON 顶层字段。布尔属性接受 `true` 或 `false`。数值和整数须给出上下限。字符串必须列出 `choices`。网关把每项限制编译成 JSON Schema，再按属性名称和值成对校验。写入使用登记的单位和原值，读取时的比例换算不会反向用于写入。
- 测点与属性分别授权。相同名字也须分别声明。客户端不能提供 URL、任意主题、寄存器或原始报文。设备返回的字符串应作为数据处理。

### HTTP JSON

[HTTP 驱动](../src/drivers/iot/mod.rs)复用连接池，向固定 `endpoint` 发送 [GET](https://www.rfc-editor.org/rfc/rfc9110)，按 [JSON Pointer](https://www.rfc-editor.org/rfc/rfc6901) 提取结果。例如 `/channels/0/value` 选择第一个通道。只处理成功状态和最多 1 MiB 的响应。禁用重定向和自动重试。

可选 `token_env` 指向 Bearer 令牌。写入使用同源的 `write_endpoint`，POST 一个 JSON 对象并将 `request_id` 放入 `Idempotency-Key` 请求头。目标服务是否支持该头由服务端决定。亮度 35 映射为 `{"led":35}`。HTTP 2xx 记为 `submitted / http_accepted`。

### MQTT JSON

[MQTT 驱动](../src/drivers/iot/mod.rs)使用 [MQTT 3.1.1](https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html)，每次调用新建干净会话。`mqtts` 默认端口 8883，`mqtt` 默认 1883。用户名和密码通过 `user_env`、`password_env` 成对指定。状态主题与命令主题必须不同，禁止通配符。

读取时按 QoS 0 订阅 `topic`，等订阅成功后取第一条主题匹配且未标记保留的 JSON 消息。驱动不常驻订阅，不自动发送 `/get`。只在变化时发布的设备可能错过回读窗口。等待超时不能据此判定设备离线。

写入时向 `command_topic` 发布非保留的 QoS 1 消息，例如 `{"state":"ON"}`。收到匹配包编号的 PUBACK 才记为 `submitted / mqtt_puback`。代理可能重复投递，优先使用明确的目标值。两种 JSON 驱动都返回 `confirmed: false`。中断后若结果不明，按[原请求号核对](protocol.md#结果不确定时)。

### Modbus TCP 与 RTU

[Modbus 驱动](../src/drivers/iot/modbus.rs)按[应用协议](https://www.modbus.org/file/secure/modbusprotocolspecification.pdf)选择下列只读功能码。`address` 填零基协议地址，须核对厂商寄存器表的编号基准。

| `table` | 功能码 | `format` |
| --- | --- | --- |
| `coil` | 01 读线圈 | `bool` |
| `discrete` | 02 读离散输入 | `bool` |
| `holding` | 03 读保持寄存器 | `u16`、`i16`、`u32`、`i32`、`f32` |
| `input` | 04 读输入寄存器 | 同上 |

每次读一个位或一个测点所需的一到两个寄存器。单个寄存器按高字节在前处理。双寄存器低字在前时使用 `swap_words: true`。例如示例电表读取单元 1、功能码 04、地址 0、数量 1。返回数据 `09 01` 表示 2305，按 0.1 换算得到 230.5 V。

- [TCP](https://www.modbus.org/file/secure/messagingimplementationguide.pdf) 默认端口 502。检查 MBAP 事务号、协议号、长度、单元号和响应内容。`unit_id` 允许 0–255。
- [RTU](https://www.modbus.org/file/secure/modbusoverserial.pdf) 支持 8 数据位、奇校验、偶校验或无校验、1 或 2 个停止位。检查帧间静默、从站地址与 CRC。`unit_id` 允许 1–247。同一条总线共用同名 `port_env` 和相同串口设置，每台从站各占一个地址。请由一个网关进程管理同一物理总线。

## 验收

本机模拟测试见 [tests/iot.rs](../tests/iot.rs) 和 [虚拟串口测试](../tests/serial_stdio.rs)。现场先与设备面板或厂商软件对照读数，再用可逆的单个属性验证控制，记录请求号、设备编号和回读结果。明文 HTTP、MQTT 和 Modbus TCP 仅用于隔离的受管网络。
