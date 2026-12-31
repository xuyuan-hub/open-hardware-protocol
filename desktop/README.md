# OHP 桌面服务

[设备管理](https://tslab.sjtu.edu.cn/inventory/lab?tab=devices)中的「安装 OHP」提供 Windows x64、macOS 通用版（Apple 芯片和 Intel）、Debian / Ubuntu amd64 安装包。先安装设备的系统驱动，再打开 Scientex OHP。客户端直接使用 [OHP 设备发现库](../crates/ohp-discovery)，无需另外安装 MCP 网关或 Python。

1. 在本机设置中选择平台，点击「打开设备管理」。在网页上点击「发现本机设备」。选择设备后，客户端才向服务器发起接入申请。新标签机需核对纸张尺寸，已有打印机换电脑时由管理员核对原编号。等待确认期间保持客户端运行。
2. 只登记原设备标识时，选择「只登记硬件标识，保留当前连接」。未登记标识、无法自动识别的队列可由管理员在原设备详情中用一次性连接码手动接入。
3. 需要自动运行时，在 OHP 设置中点击「开启自启」并确认系统提示。下次开机生效。更换平台和离线使用见[连接指南](../docs/desktop-bridge.md)。

直接打开应用即可进入本机设置，设置页十分钟后过期。旧版自动更新后，如快捷方式仍打开网站，可在当前电脑浏览器中打开 [OHP](http://127.0.0.1:18764/) 选择「打开 OHP 设置」，或运行新版的 `--settings`。后台服务没有可用桌面时，请从桌面打开新版应用。Windows 升级安装会保留运行中的进程，请等队列清空后重启。

Windows 使用系统 PowerShell 读取在线 PnP 设备和队列映射，使用 WinRT PDF 和 GDI 打印。macOS 和 Linux 使用 CUPS。USB 端口只帮助用户区分同型号设备，身份来自[硬件标识](../docs/protocol.md#跨工位硬件标识)。缺少标识、关联冲突或重复时，不按型号或端口猜测。不选择读取功能时，相机和串口设备只报告连接状态。

没有出厂序列号的 USB 串口也可接入。选择系统已分配的串口，点击「手动登记」。管理员填写设备名称，或在原设备离线后选中它并确认更换。更换串口或电脑需再次登记并选择原设备，编号与历史保留。在线仅表示已检测到绑定的串口和相符的转接器。若同型号转接线接到同一个端口，程序无法辨别线后面的仪器，请在现场核对。

## 允许平台使用设备

从 1.7.0 起，在网页「发现本机设备」中接入串口时就能选择设备用途。核对平台、设备和串口，直接选择「电子秤 · 连续输出」或「电子秤 · 指令读取」。登记通过后即可读取重量。也可选择「扫码器」或「仅登记设备」。已接入的串口可点击「设置用途」直接修改，选择「仅显示连接状态」即可停止读取。

也可打开 OHP 设置，在「允许当前平台使用的功能」中找到对应的设备编号，按设备选择功能，点击「保存权限」。

- 电子秤要先核对串口和通信模式。每次自动发送重量的秤选「电子秤 · 连续输出（9600）」，收到 R 命令才返回重量的秤选「电子秤 · 发送 R 读取（9600）」。两种模式都要求波特率为 9600。
- 串口扫码器选「扫码器（9600）」。
- 相机选「允许拍照和扫码」，填写本机相机标识或视频设备路径。照片保存在本机。

要撤回授权，改选「只报告连接状态」并点击「保存权限」。每个平台的权限单独保存。平台接入方法见[通用调用](../docs/exchange.md)。

## 自动更新

客户端 1.7.0 使用 OHP 2.4.0。三个安装包都包含同一版网关。Mac 和 Linux 同时提供本机辅助工具。随附的网关和工具跟随客户端更新、校验和切换，无需单独下载。

1.2.0 起，桌面客户端启动时检查新版，运行期间每 6 小时检查一次。网络出错时 30 分钟后重试。1.1.0 及更早版本需要手动升级一次。请等打印结束后退出旧程序，安装并启动新版。打开「发现本机设备」，看到「已开启自动更新」即已生效。

客户端通过 HTTPS 获取校园站的签名清单。程序使用内置公钥验证 Ed25519 签名，按平台选择文件并核对 SHA-256。只接受更高的正式版本。新程序放在当前用户登记目录的 `updates` 子目录，不覆盖系统安装文件。每次启动都会重新验证缓存。

设备选择码有效期间、接入申请待确认、打印任务执行中或还有回执未提交时，客户端会等到空闲再切换。启动器确认新进程能监听本机接口且版本正确后才允许领取任务。启动失败时会跳过该版本并尝试上次可用的程序。断网时可继续使用本机版本。系统打印驱动仍由操作系统管理。

### Mac 现有工位只需更换一次路径

打开客户端，等「发现本机设备」显示「MCP 网关随客户端更新」。在终端运行以下命令，第一行检查版本，第二行复制网关的绝对路径。

```sh
"$HOME/.scientex-hardware/ohp/bin/open-hardware" --version
printf '%s' "$HOME/.scientex-hardware/ohp/bin/open-hardware" | pbcopy
```

把 MCP 配置里的 `command` 换成复制的路径。命令行打印工位使用同一路径作为 `--gateway`。保留原有参数、环境变量、配置文件和任务记录，等当前工作完成后重新连接一次。请保留上面的固定路径，不要将链接展开为以 `.mcp-` 开头的目录。原来单独安装的程序不会被覆盖。

网站发行版连接平台时会检查签名更新。「仅本机」暂停检查。客户端先检查两个程序的版本和网关的离线配置，再同时切换。正在使用的会话继续运行，新会话加载更新后的网关。没有网络时，可使用上次已安装的版本。

运行 `"$HOME/.scientex-hardware/ohp/bin/open-hardware-local" discover` 可核对本机设备。没有可靠 USB 序列号的电子秤转接线也会列出系统端口。本机端口可用于工位配置，不能证明换电脑后还是同一台设备。

## 网页接口

设备发现接口只监听 `127.0.0.1:18764`。网页不传登录凭据。所选平台使用 `X-OHP: 1`。网站发行版兼容来自 `https://scientex.cn` 的 POST 请求及旧请求头 `X-Scientex-OHP: 1`，请求体为空。校园站 `https://tslab.sjtu.edu.cn` 由用户点击打开本机 `GET /` 窗口，双方检查来源和窗口，通过 [bridge.html](src/bridge.html) 完成一次请求。

| 接口 | 用途和响应 |
| --- | --- |
| `POST /v1/discover` | `devices` 为可申请接入的设备。`localSerial` 为无可靠序列号的串口，可用端口带有手动登记的选择码。可选的 `manualUsb` 是需手动连接的 USB 队列数量。 |
| `POST /v1/printers` | 返回需要手动配对的打印队列。 |
| `POST /v1/connect/{token}` | 重新核对选中设备。自动接入返回 `ticket`，浏览器登录后提交申请。手动配对须加 `X-OHP-Pair` 一次性码，成功返回 `{"paired":true}`。 |

列表包含客户端版本 `version`、发现库版本 `ohpVersion`、自动更新状态 `autoUpdate` 和 `devices`。每个条目有 `kind`、`model`、`connected`、五分钟有效的 `token`，Windows 打印机还可有 `port`，串口可有 `serialPort`。支持[登记时选择用途](../docs/desktop-bridge.md#登记时选择串口用途)的条目带有 `serialAccess:true`。`managedGateway` 表示客户端已安装并管理两个网关命令。扫描失败时 `issue` 为 `scan_failed`，重复身份会被排除并返回 `identity_conflict`。原始 USB 序列号留在电脑上。

在 Mac 上直接打开 `http://127.0.0.1:18764/`，点击「检查本机 USB 串口」。发现过程不会打开串口，无法据此判断转接器另一端是否接了电子秤。

`localSerial` 沿用客户端 1.3.0 的对象数组。每项包含 `kind` 和 `model`，另有本机端口 `serialPort` 或厂商和产品代码 `usbId`，例如 `067b:2303`。系统尚未提供串口时也会列出转接器。两个同型号转接器可以共用一个代码。有可用端口时才返回 `token` 和 `connected`。选择码绑定到本机端口、型号与可用的厂商产品代码。用户选取后，客户端再次核对所选设备，以 `hardware_id: null` 和 `desktop_device.kind: "serial"` 提交。串口路径和本机匹配信息保留在本地。申请和接入后的轮询分别使用布尔值 `identifying` 和 `observed` 表示端口是否匹配。

## 接入和打印

[客户端](src/relay.rs)使用系统 curl 向当前平台发起请求。网站发行版默认向校园站的 `/inventory/api/v1/hardware/v2/` 发起 HTTPS 请求。每个设备使用独立工位凭据。`register` 提交所选设备，`poll` 报告实际连接，`receipt` 返回打印结果。服务器负责申请人身份、管理员审批、设备编号和派单。十分钟内未确认的申请会失效，授权前不能领任务。

登记保存在当前用户的 `.scientex-hardware/ohp` 或 Windows 的 `%LOCALAPPDATA%\Scientex\OHP`。请勿复制该目录。重启客户端后自动恢复已确认的连接。提交打印前重新检查设备、纸型和文件摘要，重连时优先补送待确认的回执。遇到未知结果请先检查系统队列和实际出纸。

## macOS 构建

下列打包命令用于网站发行版。在 Mac 上用稳定版 Rust 安装两个目标后执行以下命令。每个架构嵌入对应的命令。合并前的切片和更新包均在同一构建目录。

```sh
export OHP_DISTRIBUTION="$PWD/desktop/distributions/scientex.json"
rustup target add aarch64-apple-darwin x86_64-apple-darwin
bash desktop/build-macos.sh aarch64
bash desktop/build-macos.sh x86_64
mkdir -p dist
CARGO_TARGET_DIR="$PWD/target/mac-desktop" bash desktop/package.sh "$PWD/dist" --mac-only
```

跨平台发布时设置 `OHP_MAC_ZIP` 为已验证的 Mac 安装包绝对路径。打包程序会校验版本、网关标记和旧启动器的 16 MiB 下载上限。

## 独立构建

在 OHP 仓库的 `desktop/` 执行以下命令。不指定 `OHP_DISTRIBUTION` 时默认仅本机，无发行平台或更新地址。桌面端有自己的 Cargo.lock 和发布配置，通过相对路径使用同一仓库的发现库。使用 Rust 1.90 及相应的目标工具链。

```sh
cargo test --locked
cargo build --release --locked
```

在具备四个目标及链接器、NSIS、zip、dpkg-deb 的打包机上执行以下命令。PowerShell 用例使用模拟设备。路径映射可避免把本机仓库和 Cargo 缓存的绝对路径写入程序。

```sh
pwsh -NoProfile -File ../crates/ohp-discovery/tests/windows-discovery.ps1
export OHP_DISTRIBUTION="$PWD/distributions/scientex.json"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$(realpath ..)=/ohp --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
export CARGO_TARGET_DIR="$PWD/target"
bash build-client.sh x86_64-unknown-linux-gnu
bash build-client.sh x86_64-pc-windows-gnu
export OHP_MAC_ZIP=/absolute/path/to/Scientex-OHP-macOS.zip
mkdir -p dist
bash package.sh dist
```

打包生成 `Scientex-OHP-Setup-x64.exe`、`Scientex-OHP-macOS.zip` 和 `scientex-ohp-amd64.deb`。macOS 使用 [mac-fat.rs](mac-fat.rs) 合并两个架构。可在 macOS 签名机上设置 `MAC_SIGN_IDENTITY`。脚本不会自动办理公证或 Windows 发行商签名。分发前分别检查程序架构、安装权限和浏览器接入。独立工位还可使用[命令行连接程序](legacy/README.md)。

## 发布桌面更新

每次向用户分发新的 OHP 发现库时，同时递增 `desktop/Cargo.toml` 中的客户端版本并更新锁文件。完成四个目标的构建和测试后，在发布机上设置 `OHP_UPDATE_SIGNING_KEY`，指向仓库以外的 Ed25519 私钥文件。使用 OpenSSL 3 和上述打包命令生成安装包及 `dist/ohp/`。私钥必须匹配 `update-key.b64`，缺省时仅生成安装包。妥善备份签名密钥，禁止将其提交到仓库或部署到下载目录。

核对签名和安装包中的可执行文件，先发布三个平台的版本文件，再发布 `stable.json`，也可以将整套文件原子发布到校园站 `/inventory/downloads/`。客户端从 `ohp/stable.json` 读取清单。已发布的版本号不得复用。修复故障版本时发布更高版本并验证自动切换。Mac 网关和桌面端必须一起构建和签名发布。
