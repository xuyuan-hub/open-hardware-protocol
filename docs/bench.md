# 接入标签打印机、电子秤、相机和扫码器

同一台主机上的 MCP 网关统一读取工位配置。模型能看到设备编号、位置、功能和允许的输入。队列名称、系统端口和相机标识只由工位进程通过环境变量读取。这里的共享队列由同一工位的 MCP 客户端共用，直接调用系统打印服务。任务记录保存在本机 SQLite 文件中，无需外部网站或配对服务。

## 1. 安装并预览

先按[快速上手](../README.md#快速上手)安装两个 Rust 命令。下文假设命令已在 PATH 内。如果直接使用 Mac 发布包，请在解压目录运行，在命令前加 `./`。

```sh
open-hardware --config examples/bench.json --check
open-hardware-local preview examples/label.json sample.pdf
```

最后一行只生成一页预览。它不会联系打印队列，也不会覆盖已有文件。实际打印请求由驱动在内存里排版，无需手动导出 PDF。

macOS、Linux 上的 CUPS 和各平台的串口驱动由 Rust 直接调用。macOS 相机的编译步骤见下文。其他可选辅助程序从网关内置的源码启动。运行网关的 PATH 要能找到装有下列依赖的 Python 3，建议使用独立虚拟环境。

| 需要的功能 | 安装命令 |
| --- | --- |
| Windows 标签打印 | `python -m pip install pywin32 Pillow pypdfium2` |
| Windows 相机 | `python -m pip install opencv-python-headless` |
| Linux 相机 | `python3 -m pip install opencv-python-headless` |

## 2. 绑定本机设备

按系统把一份示例复制到版本库外的个人配置目录，命名为 `bench.local.json`。目录只允许工位账号访问。

| 系统 | 登记样例 | 相机绑定 | 打印后端 |
| --- | --- | --- | --- |
| macOS 14+ | [bench.json](../examples/bench.json) | 外置相机 AVFoundation uniqueID | CUPS，示例含两个得力驱动纸型 |
| Linux | [bench-linux.json](../examples/bench-linux.json) | V4L2 设备节点，优先使用 /dev/v4l/by-id 下的链接 | CUPS，示例使用自定义纸型 |
| Windows | [bench-windows.json](../examples/bench-windows.json) | DirectShow 数字索引，换 USB 口后复核 | Windows GDI，系统队列需先设好纸型 |

保留实际使用的条目。没有独立扫码枪就移除 `scanner-1`，相机仍能扫码。没有打印机就同时移除 `label-pool` 和所有成员。增加设备时复制同类条目，更换 `target_id`、`title`、`location` 和环境变量名。打印机还需要唯一的 `printer_number`。变更配置后调高受影响设备和池的 `revision`，重启客户端加载。不要把同一物理设备的两个别名分别登记。

### 本机发现

请在本地终端查看。设备名称可能带有序列号，请勿将输出提交到仓库。

`open-hardware-local discover` 输出 JSON，包含 `version`、`devices` 和 `identity_conflict`。命令只读取当前电脑上的 USB 设备和打印队列，不会打开相机、写串口、打印或登记设备。Windows 使用系统 PowerShell 查询 PnP，macOS 和 Linux 使用 CUPS 及本机 USB 信息。

- 每项包含 `kind`、`model`、`ready`、`hardware_id`、`queue` 和 `port`。同型号打印机可按当前 USB 端口区分。更换接口后，身份仍取决于可验证的硬件序列号。
- `hardware_id` 为空的队列需要手动确认。重复的标识会从清单中排除，并设置 `identity_conflict`。读取失败时命令以非零状态退出。
- USB 串口没有可靠序列号时也会列出，`hardware_id` 为空，`port` 只表示本机端口。macOS 只列出 `cu.` 端口，避免 `tty.` 别名重复。识别到串口不能证明所接仪器的型号或读数正常。
- 端口有 USB 厂商和产品代码时，`usb_id` 会显示该型号代码。macOS 检测到缺少有效序列号的 USB 串口转接器时，另列 `local_serial`，例如 `["067b:2303"]`。每项只含厂商和产品代码，同型号可以重复。通过 `open-hardware-local ports` 核对实际端口。Rust 可调用 `ohp_discovery::discover_with_local_serial()?` 同时取得设备清单和这组提示。
- 清单仅供本机使用。对外只提交用户选中的必要字段。工位 MCP 的 `discover_devices` 仍只查询配置中的设备。

Rust 客户端可直接依赖同一仓库的库。应用无需启动网关进程或安装 Python 即可发现设备。

```toml
[dependencies]
ohp-discovery = { git = "https://github.com/xuyuan-hub/open-hardware-protocol.git", tag = "v2.3.5" }
```

```rust
let inventory = ohp_discovery::discover()?;
for device in inventory.devices {
    println!("{} {} {}", device.kind, device.model, device.ready);
}
```

也可以单独列出打印队列和串口。

```sh
open-hardware-local queues
open-hardware-local ports
```

在 macOS 上，同一根 USB 转串口线通常会列出一对 `/dev/cu.*` 和 `/dev/tty.*` 设备名。电子秤优先选用 `/dev/cu.*`。换 USB 口后重新运行 `ports`，核对转接线并更新工位配置引用的环境变量。没有 USB 序列号的转接线也能在本机绑定，此时状态中会省略 `hardware_id`。连接器可将这类端口列为本机候选，交由操作者确认。仅凭型号或端口无法跨工位识别同一台秤。

macOS 安装 Xcode 命令行工具后，先执行 `open-hardware-local build-camera`。命令会从[随包 Swift 源码](../native/uvc.swift)编译到用户目录下的 `~/.open-hardware-protocol/uvc-v2`。macOS 可用 `open-hardware-local cameras` 检查相机。Windows 需从本地采集软件核对 DirectShow 索引。工具不会为枚举设备逐个试拍。

在启动 MCP 的**同一宿主进程环境**里填入真实值。以下是占位符。图形客户端若不继承终端变量，应在其私有启动配置里指定。

```sh
export EXAMPLE_QUEUE_1='<30x20 队列名>'
export EXAMPLE_QUEUE_2='<20x10 队列名>'
export EXAMPLE_SCALE='<本机串口>'
export EXAMPLE_CAMERA='<本机相机标识>'
export EXAMPLE_SCANNER='<另一个串口，仅有扫码器时填写>'
```

Windows PowerShell 使用 `$env:EXAMPLE_SCALE = 'COM5'` 这样的写法。只配置安装的设备。设备名、序列号、地址、路径、业务编号和密钥都不应写在公开说明字段中。

## 3. 从只读查询开始

```sh
open-hardware --config /path/to/bench.local.json --check
open-hardware --config /path/to/bench.local.json
```

第一行只检查登记结构和绑定冲突。第二行由 MCP 客户端启动，使用 stdio 通信。默认仅开放查询，包含已登记并授权的 `weight_read_v2`。先检查 `discover_devices`、`describe_device` 和 `read_device_status`。端口存在或队列可用不能证明设备已正确出数、出纸或曝光。

需要拍照、扫码或打印时，在本机客户端为此配置追加 `--enable-control`，并检查对应实例的 `permit`。下方 JSON 为只读配置。Windows 路径指向 `open-hardware.exe`。

```json
{
  "mcpServers": {
    "workbench": {
      "command": "/path/to/open-hardware",
      "args": ["--config", "/path/to/bench.local.json"]
    }
  }
}
```

### 标签打印

用 `describe_device` 查询 `label-pool`，成员列表包含编号、纸型与授权。实体打印机只供查询，驱动按配置顺序选择第一台可用且宽度、走纸长度分别匹配的设备。纸型来自人工登记，换纸时务必同步调整。池的 `max_labels` 限制单次张数。单台打印机 `permit: []` 会把它退出派单范围。

`label_print_v2` 的调用参数如下。**在真实控制模式调用会消耗标签。** 每个新任务都要生成新的 UUID，示例的编码和请求号均为演示值。

```json
{
  "target_id": "label-pool",
  "revision": 1,
  "request_id": "be12a947-a301-48f9-9300-418e8ffb6064",
  "params": {
    "paper": {"width_mm": 30, "feed_mm": 20},
    "codes": ["EXAMPLE-01"]
  }
}
```

- 每个可打印 ASCII 编码生成一张含二维码和编号的标签。默认横向标签把文字放在二维码右边，方形和竖向标签把文字放在下方。重复编码会出多张。
- 设备可选 `layout`，调用中的完整 `layout` 优先。示例为 `{"angle":-90,"qr":16,"gap":2.8,"x":0,"y":0,"font_pt":7}`。角度单位为度。二维码边长包含白边，间距从黑色码面算起。横向正数右移，纵向正数下移，单位毫米。文字超出、白边不足或单模块小于 0.18 mm 时会拒绝排版。
- [CUPS 后端](../src/drivers/labels.rs)使用 [lpoptions](https://openprinting.github.io/cups/doc/man-lpoptions.html) 探测队列，调用 [lp](https://openprinting.github.io/cups/doc/man-lp.html) 提交已排版的 PDF。示例中的 `w85h57`、`w57h29` 只适用于有这些纸型的驱动。用 `lpoptions -p 队列名 -l` 核对。没有对应名称可移除 `media` 使用自定义点数纸型，前提是驱动支持。可加 `device_uri_env` 指定存放绑定 URI 的环境变量名，避免队列被改绑。USB URI 带序列号时还会检查本机是否唯一匹配。
- [Windows 后端](../crates/ohp-winprint/src/lib.rs)通过 [GetDeviceCaps](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-getdevicecaps) 校验物理纸张，任一方向相差超过 0.6 mm 则拒绝。使用系统 PDF 组件逐页栅格化，队列任务号来自 [StartDoc](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-startdocw)。必须配置一份，核对驱动的自动缩放、旋转及边距。
- 用 `get_device_job` 和原 `request_id` 查 `actual_device_id`、`printer_number`、`spool_job`。队列和任务号以公开设备别名表示，末尾数字是系统任务号。CUPS 若有 [ipptool](https://openprinting.github.io/cups/doc/man-ipptool.html)，会按请求号、队列及任务号核对 `cups_state`。Windows 此字段为空。两个后端都只确认系统受理，`physical_output` 保持 `unknown`。
- 无匹配机器时保留 `queued`。网关仅保存请求摘要，恢复后需由调用方以**相同请求号、相同参数**再次匹配。查询或重启不会自动补打。发送后回执不明时进入 `review`，按[人工核对流程](protocol.md#结果不确定时)处理。禁止换号猜测重发。

### 电子秤与扫码器

在 macOS 上使用 PL2303（`067b:2303`）接入 9600 波特的电子秤时，驱动会通过系统标准串口接口设置速率。连续模式在采样前先排出启动时积存的数据。空秤返回 `WAIT_EMPTY`，表示还需放上待称物品才能取得正净重。

`weight_read_v2` 查询示例为 `{"target_id":"scale-1","revision":1,"params":{"max_age_ms":500}}`。单位固定为克的十进制字符串，四位小数表示存储精度。每次有效采样有独立的 `reading_id`。重复读取同一物体会生成新的采样号。

[串口驱动](../src/drivers/serial.rs)使用 [serialport](https://docs.rs/serialport/)。样例为 9600 波特、8N1。连续模式 `continuous` 只监听新帧。仅在说明书明确支持时使用 `answer`，它逐次发送 ASCII 字符 R。两种模式都不发清零或去皮指令。示例要求两个相同的稳定正净重帧，如 `ST,NT,+  12.3400 g\r\n`。支持 g 和 kg。读数过期、不稳、过载、毛重、皮重、负值、空秤、残帧和精度超限均不出有效读数。时间窗从最后一帧接收时刻计算。其他秤的指令和帧格式需要独立实现。

串口扫码器调用 `scan_once_v2`，目标为 `scanner-1`。清空旧输入后读取 UTF-8 文本，以 LF 或 CRLF 结束。不会向扫码器写命令。扫码文本只作为数据处理。

### 相机拍照和识码

`camera_capture_v2` 请求示例如下。

```json
{
  "target_id": "camera-1",
  "revision": 1,
  "request_id": "c300946d-46d6-4085-8ded-7a6e925752ec",
  "params": {"preset":"standard","exposure":{"mode":"auto"},"format":"jpeg"}
}
```

[相机驱动](../src/drivers/camera.rs)通过 macOS [AVFoundation uniqueID](https://developer.apple.com/documentation/avfoundation/avcapturedevice/uniqueid) 或 Linux / Windows [OpenCV VideoCapture](https://docs.opencv.org/4.x/d8/dfe/classcv_1_1VideoCapture.html) 绑定设备。首次使用可能需要系统相机许可。未授权、设备缺失、分辨率不符或画面过暗时不交付图像。相机档位只指定分辨率，曝光由硬件自动控制，驱动没有保证帧率和曝光时长。Windows 只读检查不打开镜头，可能显示 `CAPTURE_NOT_VERIFIED`。

通过 `get_device_job` 取得 `artifact_id`。照片位于配置文件旁同名的 `.ohp2.artifacts` 目录，如 `bench.local.ohp2.artifacts/img-<UUID>.jpeg`。照片不会放进工具响应。若只要二维码，调用 `scan_once_v2` 并传相机编号、修订号、新请求号和 `{"timeout_ms":5000}`。用 [quircs](https://docs.rs/quircs/) 读取一帧，未发现码或不同码不唯一则失败，不保存图像。

## 本地信息的保管

真实配置、系统标识、任务库、预览和照片都应留在受控目录。工位账号负责本地留存和清理。扫码文本会进入动作回执，称重结果返回客户端，打印内容会送交系统队列。向远程模型开放工具前，应核对客户端的数据去向和操作者权限。
