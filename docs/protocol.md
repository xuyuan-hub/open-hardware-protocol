# Open Hardware Protocol 2.0

**标识** `open-hardware-protocol/2.0`　**发行版** `v2.4.0`　**数据模型** [JSON Schema 2020-12](https://json-schema.org/draft/2020-12)

本协议定义设备对调用方提供什么信息、参数如何校验、动作如何追踪。参考网关使用 [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) 暴露这些能力。设备端保留自己的通信协议。

[架构图](../README.md#架构图)展示了 MCP、工位网关与各类设备的关系。发行版 2.1.0 增加了两种能力，沿用 `open-hardware-protocol/2.0` 的外层消息格式。每项能力单独声明版本。

[本地调用、远程传输和扩展驱动](exchange.md)规定请求、回执、出错恢复和互操作测试。可用 `open-hardware --catalog` 导出当前设备和工具的输入输出约束。

## 版本兼容

OHP 消息格式、各项能力的版本、MCP 会话版本和软件发行版分别管理。应用通过 `initialize` 确认会话版本，读取 `tools/list` 和设备描述后再决定能否调用。发现设备不代表它支持某项操作。遇到缺失的工具、未授权的动作或不匹配的修订号时，重新读取目录，不能绕过条件执行。

| MCP 会话 | 目录与响应 |
| --- | --- |
| 2024-11-05 | 输入模式和文本结果，成功时文本为 JSON |
| 2025-03-26 | 另提供工具注解，初始化后可接收批量请求 |
| 2025-06-18、2025-11-25 | 支持标题、能力输出模式和结构化结果，同时提供文本。每条消息只含一个请求或通知 |

版本差异见 [2025-03-26 变更](https://modelcontextprotocol.io/specification/2025-03-26/changelog) 和 [2025-06-18 变更](https://modelcontextprotocol.io/specification/2025-06-18/changelog)。请求 ID 只接受字符串和整数。每行 UTF-8 消息上限为 64 MiB，含换行。损坏或超长的行会单独报错。连接中断后，用原任务编号查询结果。

## 登记与标识

| 记录 | 必须保证的约束 |
| --- | --- |
| [登记记录](../schemas/registration.schema.json) | 每个目标有稳定的 `target_id`、`target_kind`、类型、名称、位置、说明、修订号与功能绑定。设备有工位 ID、连接类型、厂商及型号，未知厂商或型号填 null |
| [功能模板](../schemas/capability.schema.json) | 同类功能按名称和语义版本共享。名称以主版本结尾，例如 `mobile_navigate_v2`。标明模式、副作用、能否取消、输入、输出和错误 |
| [状态快照](../schemas/status.schema.json) | 记录工位、设备和就绪状态、采样时间、失效时间及来源。无法确定设备在线时使用 null。过期数据不能作为执行依据 |
| 动作记录 | 业务调用方生成 UUID 格式的 `request_id`。网关持久保存目标、功能、版本、状态、时间和证据。所有动作保存请求摘要以核对重放，回执可包含扫码结果或图像编号。模型的 JSON-RPC 消息编号独立于动作编号 |

一个 `device` 表示一台实物，一个 `pool` 表示一个逻辑队列。池的实体成员用 `via_pool` 指定路由。改变工位、能力限制、预设轨迹或绑定时增加 `revision`，换设备使用新 ID。状态变化不修改版本号。网关按本机配置启动时载入设备，同类新设备可以复用一个工具。

**本地配置与公开登记分离。** 参考实现用 [station.rs](../src/station.rs) 从受信任本地配置构造目录。连接地址、密钥环境变量名、真实站点坐标和关节值不会随发现结果返回。位置、用途、名称及允许的预设名会返回，避免在这些字段填写机密。配置文件只能由授权运维人员编辑。公共版未实现跨网工位注册中心、账号体系或多租户路由。

### 跨工位硬件标识

`read_device_status` 在现场能唯一识别 USB 设备时返回可选的 `details.hardware_id`。它随实物移动。换工位或系统队列后，调用方可用它查找原记录。仍使用 `target_id` 指定动作目标。设备池没有实体标识。缺失、重复或冲突时不得凭型号、端口、工位或队列名自动匹配。

本机发现与身份核对分开。发现 USB 串口时即使序列号为空，也应返回端口并将 `hardware_id` 留空。端口和型号不得用于跨电脑认领。应用可以让用户选择可用串口，手动登记到自己的设备目录。换端口或电脑时需明确选择原记录并授权新连接，保留原编号。MCP 仍只向调用者公开已配置并允许使用的设备。

USB v1 的格式为 `ohp:usb:v1:` 加 64 位小写十六进制 SHA-256 摘要。摘要输入按顺序拼接以下字节，末尾无换行。

1. ASCII 字符串 `ohp:usb:v1` 和一个零字节。
2. USB 厂商和产品编号，各用 4 位小写十六进制表示，中间用 ASCII 冒号分隔，后接一个零字节。
3. 设备序列号，去掉首尾空白并将 ASCII 字母转为大写。仅接受 4 至 126 个可打印的非空格 ASCII 字符，排除 `&`、斜线、反斜线、占位值和位置生成的实例标识。实现见 [OHP 发现库](../crates/ohp-discovery/src/identity.rs)。

示例输入为厂商 `abcd`、产品 `0102`、序列号 `ZX-1902`，结果为 `ohp:usb:v1:1de64a134a004be5606598dc1c0fa6a26844e9c53c3eed432d73d6dfeb5120b3`。

本机设备清单可通过 [Rust 库或本机命令](bench.md#本机发现)读取。队列和端口只供本机选取，不能用作跨机标识。MCP 的 `discover_devices` 仍只列出工位配置公开的目标。

标识只用于关联设备。厂商可能重复使用序列号，客户端也可伪造上报。接入方需核验工位权限、检查在线冲突并由管理员确认换机，再允许新工位取得任务。不要上传原始序列号或 USB 路径。稳定标识也应限制访问。

## 调用约定

网关使用 MCP 的 [stdio 传输](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)，一行一条 JSON-RPC 消息。客户端按[初始化流程](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)完成 `initialize` 和 `notifications/initialized` 后，再发 `tools/list` 或 `tools/call`。MCP 会话版本独立于设备协议版本。

| MCP 工具 | 参数 | 返回 |
| --- | --- | --- |
| `discover_devices` | 可选 `capability`、`station_id`、`device_type`、`location` | 目标编号、类别、位置、修订及该实例的功能名 |
| `describe_device` | `target_id` | 实例登记和各项功能的 `effectiveInputSchema`、输出模式、副作用与取消能力 |
| `read_device_status` | `target_id` | 状态快照。就绪只表明相应接口可用。还要核对当前命令、控制权限和现场条件 |
| `get_device_job` | `request_id` | 按原号查询队列、目标、实际执行设备、结果和证据 |
| `cancel_device_job` | `request_id` | 对支持取消的本会话目标提出请求。收到 `cancellation_requested` 后继续查最终结果 |

每个功能按自己的名字成为一个 MCP 工具。外层字段是 `target_id`、`revision` 和 `params`。动作与任务还需要 `request_id`，事件可传 `cursor`。所有额外字段默认拒绝。调用方先检查 `simulation`、`control_enabled` 与 `tools/list`。只读模式只发布查询工具。目录依然会描述设备支持的动作。已授权的电子秤查询可读取串口，在应答模式下发送只读的 R 指令。

| 模式 | 意义 | 示例 |
| --- | --- | --- |
| `query` | 读取目前值 | 稳定净重、测点读数 |
| `action` | 有副作用的单项请求 | 暂停打印、拍照、设置属性 |
| `job` | 可跟踪执行的任务 | 导航、执行预设轨迹、按纸型提交标签 |
| `event` | 按游标取变化 | 到位传感器 |

参数须同时满足功能的 `inputSchema` 和登记记录的 `inputConstraints`。实例只能收紧约束。绑定版本须与模板完全一致。工具输入可包含数值、数组、嵌套对象、枚举和条件组合。单位在字段名或 `x-unit` 中标出。JSON Schema 的 default 不自动填充。实例限制支持字段选择、枚举、常量、上下界、步长和长度限制。实际动作在驱动里还有设备状态检查。

例如，机械臂的对外参数是 `{"trajectory":"inspect"}`。工位把名字映射为一条已验证的轨迹。调用方不能在本次请求追加关节角、速度、文件路径或脚本。修改轨迹后应递增设备修订号。

### 物联网设备

筛选条件同时生效，均为精确匹配。位置可匹配 `location` 内的 `label`、`site`、`room` 或 `position`。发现结果只返回已登记目标。用 `read_device_status` 探测当前连接，再读取实际需要的测点。

- [telemetry_read_v2](../capabilities/telemetry_read_v2.json) 接受 `{"point":"temperature"}`。绑定中的 `facts.points` 列出名称、类型和单位，`inputConstraints` 限制可读测点。`received_at` 是网关接收时间。
- [property_set_v2](../capabilities/property_set_v2.json) 接受 `{"property":"brightness","value":35}`。`facts.properties` 逐项给出 `valueSchema`。网关从登记配置生成 `oneOf`，确保属性名和取值类型、范围或选项配套。实际发送前还要核对请求号及控制权限。
- `http_accepted` 与 `mqtt_puback` 都是 `submitted` 级别的证据。`confirmed` 为 `false`。可再次读取相应测点核对状态。无新样本时保持未确认。详见[设备协议实现与样例](iot.md)。

### 本机外设

[外设指南](bench.md)包含可直接运行的示例。打印机以实体登记并通过 `via_pool` 关联设备池，打印动作只挂在池上。称重是无任务号的即时查询。相机可以同时登记拍照和单次扫码。使用 `get_device_job` 读取照片引用或扫码结果。

### 回执示例

以下片段表示一次演示调用，打印机控制器已受理命令。实际设备当前是否暂停还需再查状态。

```json
{
  "simulation": true,
  "target_id": "print-a",
  "actual_device_id": "print-a",
  "capability": "print3d_control_v2",
  "revision": 1,
  "request_id": "3ac8ba70-10e7-46cd-b2ea-5dd78c7b20e2",
  "observed_at": "2025-01-01T00:00:08Z",
  "state": "submitted",
  "evidence": "simulated_ack",
  "result": {"command":"pause","accepted":true}
}
```

`queued` 表示网关已记录。工位领取动作时返回 `running`，随后用原请求号查询。打印队列或控制器受理后可进入 `submitted`。ROS 任务等待动作结果期间保持 `running`。终态包括成功 `completed`、明确失败 `failed`、确认取消 `cancelled`。驱动可能只提供受理级证据。尚未选出执行设备时 `actual_device_id` 可以为 null。对于共享标签，系统队列完成与物理出纸分开记录。

### 结果不确定时

任务 UUID 不区分十六进制字母的大小写。新任务使用小写，历史回执沿用原记录的写法。若旧库中已有两种写法的独立记录，网关返回 `REQUEST_CONFLICT`，请先核对历史任务，避免重复执行。

本地 SQLite 文件与工位配置同目录、同名，扩展名为 `.ohp2.sqlite3`。同一工位的调用应共用同一个记录库。模拟模式只在单个进程内保留任务。不要让多个控制系统同时管理同一设备。

- 同号同参数会返回已存记录。尚未派发的标签在 `queued` 且未占用时可用原号原参数再次匹配。查询回执不会派发。同号改内容会触发 `REQUEST_CONFLICT`。新动作如遇 `DEVICE_HELD`，先查前一个任务。已更改修订的旧任务仍可按原号查询。
- 控制器回执丢失、动作中断或超时可能留下 `review`。进程突然退出还可能留下 `queued`、`submitted` 或 `running` 的占用记录。网关不会自动重发。掉线时设备可能仍在运动。
- 先由现场人员确认设备和调度系统的实际状态，停止使用同一记录库的网关进程。只有在确定可恢复后，由运维人员执行 `open-hardware --config /path/to/station.json --release-held UUID`。该命令只解除对应本地占用，保留原号、记录人工处置，不向设备发命令。
- 设备没有提供事务保证时，协议不能保证物理操作恰好执行一次。不得通过删除数据库或更换请求号来处理回执丢失。

## 扩展设备

1. 先判断已有功能能否表达目标操作。只增加同类实例时复制配置项，填写新的编号、位置、连接和允许的参数。修改后运行 `--check` 并重启网关。
2. 新增功能时，把符合模板结构的文件放入 [capabilities](../capabilities)，并添加到 [catalog.rs](../src/catalog.rs) 的 `definitions!` 列表中。变更单位、必填字段含义或副作用时提升主版本。
3. 在 [station.rs](../src/station.rs) 登记驱动与能力的映射，限制本地配置字段。用 [catalog.rs](../src/catalog.rs) 校验绑定，按名称生成 MCP 输入与输出。
4. 在 [drivers](../src/drivers) 实现只读和执行路径，在 [mod.rs](../src/drivers/mod.rs) 明确分发。同一设备可挂多个能力，例如相机的拍照和扫码。外设登记逻辑见 [station.rs](../src/station.rs)。接入多功能驱动时按绑定名称分派，不能从设备下发任意可执行命令。
5. 添加模拟实例、成功和失败回执、断连与重复请求测试。机型验收时记录型号、固件、后端、测试动作和物理证据。通过验收后再更新支持等级。
