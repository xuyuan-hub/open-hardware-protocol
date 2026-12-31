# OHP 2.0 通用调用

网关 2.4 和桌面服务 1.6 实现同一套设备调用。[设备协议](protocol.md)定义功能、参数和状态。平台管理成员权限、登记审批、任务排队及路由。已配对的电脑只向当前授权平台发起 HTTPS 请求。切换平台保留各自的登记、授权、任务日志和待交回执。仅本机时不轮询平台。

## 一次调用

运行 `open-hardware --catalog` 导出目录。添加 `--config station.json` 使用实际配置。默认模拟，控制动作还需本机配置允许并显式启用 `--enable-control`。MCP 的 `tools/call` 与下面的 `name`、`arguments` 完全相同。可在本机用 `open-hardware --call` 从标准输入读取一个 UTF-8 JSON 请求，标准输出返回一个 JSON 响应。输入上限 64 MiB。调用网关进程失败时不得推断执行结果。

```sh
python3 -c 'import json,time,uuid
print(json.dumps(dict(protocol="open-hardware-protocol/2.0", id=str(uuid.uuid4()), deadline_ms=int(time.time()*1000)+30000, name="discover_devices", arguments={})))' | open-hardware --call
```

- [请求](../schemas/call.schema.json)的 `id` 是本次传输的 UUID。平台使用规范小写形式。动作另有业务生成的 `arguments.request_id`，重查或重试时必须不变。查询没有动作编号。
- `deadline_ms` 为 UTC Unix 毫秒，必须晚于网关当前时刻，最多提前五分钟。它限制开始执行的时间。已开始的操作依照驱动超时与设备状态完成。一次调用等待本次执行线程结束，收到的状态仍可能是已提交或待核对。长任务和取消使用常驻 MCP 会话。
- [响应](../schemas/reply.schema.json)带同一个 `id`，含 `result` 或 `error`。前者结构由相同工具的 `outputSchema` 定义。实际操作成功与否还须检查 `state`、`evidence` 和具体结果。MCP 保留原错误文本并在 `_meta["ohp/error"]` 提供相同的错误对象。
- 网关按本机工位配置的路径保存日志。需要跨入口防重时，多个调用方须使用同一份工位文件和同一任务号。仅模拟时日志限于当前进程。

## 平台接入

按[配对接口](desktop-bridge.md)建立连接。每次 POST `poll` 发送一条[设备声明](../schemas/offer.schema.json)。`target_id` 沿用登记编号，打印机为 `label-N`，其他设备为 `device-N`。有可靠标识时 `observed` 为设备标识或 null，手动串口为布尔值，手动打印队列用 null。空能力列表表示当前无授权或设备不可用。平台核对凭据、已批准登记、标识和修订号后，仅能请求双方共同支持的版本。协议标识应完全一致，能力名包含主版本，精确版本未知时停用该能力，等待兼容的声明。未知协议禁止派发。

```json
{"protocol":"open-hardware-protocol/2.0","target_id":"device-1","revision":2,"observed":true,"capabilities":[{"name":"weight_read_v2","version":"2.0.0"}]}
```

平台无任务时回 `{"protocol":"open-hardware-protocol/2.0","accepted":true}`，有任务时添加 `call` 字段，值为上述请求。解绑返回 `{"detached":true}`。平台须先记录已领取，再返回任务。每个连接对应一台设备，先读 `describe_device` 取得参数限制，再发起匹配的调用。登记和看见 USB 转接器都不构成串口读取授权。

桌面端在调用前先保存结果不确定的回执，完成后替换为网关响应。随后向原平台 POST `receipt`，服务端按连接、调用编号、目标和任务号核验并持久化，回复 `{"accepted":true}`。网络故障只重交回执，重复内容应得到相同确认，不同内容拒收。平台不得在未确认结果时创建新动作。打印 `submitted` 只表示系统受理。模板标签使用 `label_print_v2`，已排版的文档使用 [document_print_v2](../capabilities/document_print_v2.json)。后者按本机登记的纸型打印一份，原始 PDF 上限 24 MiB。

| 错误举例 | recovery | 处理 |
| --- | --- | --- |
| PROTOCOL_MISMATCH | negotiate | 仅使用双方支持的协议 |
| REVISION_CHANGED、NOT_BOUND、NOT_FOUND、UNKNOWN_TOOL | rediscover | 更新目录，核对设备与输入限制 |
| UNSTABLE、SAMPLE_STALE、WAIT_EMPTY、QUEUE_NOT_READY | check_device | 检查现场后重新读取状态 |
| BACKEND_TIMEOUT、OUTCOME_UNKNOWN、DEVICE_HELD、JOURNAL_WRITE_FAILED | check_job | 先按原号查回执。无法确认时现场核对 |
| INVALID_ARGUMENT、REQUEST_CONFLICT、EXPIRED、INVALID_DEADLINE、CONTROL_DISABLED 和未知错误 | stop | 停止，修正原因。不能自动重发动作 |

## 扩展设备

从桌面端 1.7 起，可在[登记时选择串口用途](desktop-bridge.md#登记时选择串口用途)，也可以在本机设置里修改。相机须在本机明确授权并绑定操作系统相机标识，使用本机相机后端。照片留在工位，返回文件引用。修改授权会递增修订号。

第三方本地驱动可用 `driver: "adapter"`。在设备的本地配置中提供 `program_env`（值为存放绝对程序路径的环境变量名）、`timeout_ms`（100 至 30000）、完整 [capability](../schemas/capability.schema.json) 和 `permit`。查询用 `query/read` 和 `["read"]`，动作使用 `action`、非只读副作用和 `["execute"]`。仅支持单设备、不可取消的功能，禁止覆盖内置名称。扩展程序由工位所有者安装和信任，以相同用户运行，路径与参数不能由平台指定。程序从标准输入读取 `protocol,target_id,revision,name,request_id,params` 组成的 JSON 对象，只向标准输出写符合 outputSchema 的结果对象，最多 64 KiB。返回非零退出码或超时后按不确定结果处理动作。不要输出主机路径或凭据。

要对已批准外设使用自定义驱动，在当前平台的本机目录内为该连接设置 `<agent>.access`，含本机记录内的 agent、uid、递增的 revision 和 driver_config。后者为设备驱动配置。桌面端固定登记编号和工位信息，并用 OHP_LOCAL_DEVICE 提供当前串口。保护好配置权限。禁止将此文件或登记记录上传到平台。

## 独立实现验证

```sh
python3 tests/conformance.py open-hardware --call
python3 tests/conformance.py python3 examples/independent_scale.py
```

两个命令使用同一套公开请求和断言，覆盖模拟秤的发现、描述、状态、读数、版本不匹配、过期与多余参数。第二个实现只依赖标准库和公开功能定义。它是互操作示例，未实现完整硬件驱动。任务去重、进程重启与错误回执见 [exchange.rs](../tests/exchange.rs)。
