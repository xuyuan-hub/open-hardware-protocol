# OHP 桌面服务接入指南

## 在电脑上切换平台

1. 打开 OHP 应用。选择「连接平台」下的「添加平台」。
2. 输入平台提供的 HTTPS 设备管理页和同一网站下的设备服务路径。例如 `https://lab.example.org/devices` 和 `/api/v1/hardware/v2`。内网也可以使用，电脑要能访问该地址并信任它的证书。请勿在地址中放口令、登录令牌或一次性链接。
3. 点击「保存并连接」，再打开设备管理页。登录该平台，选择要登记的设备。平台自行授权和审批。保存地址只选择服务，连接是否可用以实际接入结果为准。
4. 之后可直接选择已保存的平台。切换会等待正在处理的申请或任务结束。之前的网页无法继续调用本机设备。切回后沿用原登记，待确认的回执只发往原平台。

一次只连接一个平台。平台按 HTTPS 来源和接口路径区分。不要把同一来源下的不同网页当作彼此隔离的安全区域，互不信任的系统应使用不同来源。设备管理页、路径都保存在本机。

选择「仅本机」会停止平台请求和自动更新。可继续在[本机页面](http://127.0.0.1:18764/)检查设备，也可使用已安装的本机工具和 MCP 网关。网页设置会话十分钟后失效。管理电脑时请使用本机账户，勿分享设置链接。

## 开机自启

打开应用，点击「开启自启」，在操作系统中确认一次。下次启动时以本机用户身份在后台运行。关闭自启不打断当前任务。部署前检查系统的设备访问权限、用户目录可用性和磁盘解锁要求。

| 系统 | 启动方式 |
| --- | --- |
| macOS | [LaunchDaemon](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html) 以指定用户运行 |
| Linux | systemd 系统服务，启用和关闭时需要 pkexec |
| Windows | 开机触发的计划任务，使用[受限的 S4U 登录](https://learn.microsoft.com/en-us/windows/win32/taskschd/principal-logontype)，请使用本机设备，避免依赖需要用户凭据的网络共享或加密文件 |

同一台电脑只启用一个用户的服务。命令行可使用 `--enable-autostart`、`--disable-autostart`、`--background`、`--settings`、`--version`。不要同时设置第二个自启任务。卸载前先关闭自启。

## 网页发现设备

平台开发者需要提供网页和 HTTPS 服务。用户浏览器只调用本机 `http://127.0.0.1:18764`，不向本机传递网页登录信息。只允许当前平台来源和发行配置中的该平台别名。推荐从用户点击事件打开此地址，验证收到的每个消息的 `origin` 和 `source`。收到 `{ready:true}` 时向指定本机来源发送 `{path:"discover"}`，接收 `{ok,data}` 后关闭窗口并清理监听器。每个窗口响应一次。

也可直接向本机发送空正文的 POST 请求，使用 `X-OHP: 1`，省略凭据。浏览器可能要求用户允许访问本机网络。

| 本机路径 | 含义 |
| --- | --- |
| `/v1/discover` | 返回版本、设备及有效期五分钟的选择码。字段见[网页接口](../desktop/README.md#网页接口)。 |
| `/v1/printers` | 手动配对的打印队列。 |
| `/v1/connect/{token}` | 用户选择后再次核对设备，并向所选平台登记。返回 `ticket` 交给已登录的网页确认。手动配对传 `X-OHP-Pair`，内容为 16 位十六进制一次性码。弹窗模式下使用 `path:"connect/{token}"` 和可选的 `code`。 |

### 登记时选择串口用途

桌面服务 1.7 起，已识别的串口和手动登记的串口都可带有 `serialAccess:true`。在用户点击时打开本机窗口，建议内容区宽 480、高 460 像素。按上文校验窗口和来源，收到 `ready` 后发送 `{"path":"serial/选择码"}`，给用户留出选择时间。未声明此能力时沿用原连接流程。

本机窗口展示平台、设备及系统串口。用户选择连续称重、发送 R 读取、扫码或只显示连接状态。网页不能替用户指定用途。只接收本机窗口发出的 `{ok:true,data}`，按下面的结果处理。

- 新登记返回 `ticket` 和 `serialMode`。继续原有申请和审批流程。审批前不会使用该功能。已有待批申请只返回原 `ticket`，不会重新申请或修改原选择。
- 已登记设备返回 `updated:true` 和 `serialMode`，无需提交申请。功能随下一次设备声明更新。
- `serialMode` 取值为 `continuous`、`answer`、`scanner` 或 `status`。取消返回 `cancelled:true`。关闭窗口、出错或超时不要重发登记。
- 本机窗口只允许本人操作。请勿调用窗口内部的串口权限接口。切换平台后重新发现设备。当前平台的权限不会授予其他平台。

## 平台需要提供的接口

以下是[桌面服务适配层](../desktop/src/relay.rs)的网络接口，独立于[硬件协议](protocol.md)。客户端向上述服务路径下的三个子路径主动发起 HTTPS POST。请求使用 JSON、`Origin`、`X-OHP-Station` 和 `Authorization: Bearer …`。工位标识为 `relay-` 加 24 位十六进制，同一设备在新平台使用独立随机凭据。平台在登记时接收凭据，后续必须核验。请勿把凭据写入日志、返回给网页或转发给其他平台。

| 子路径 | 请求与响应 |
| --- | --- |
| `register` | 发送 `computer`、`connection`、`enroll:false`、`hardware_id` 和 `desktop_device:{kind,model}`。返回 32 位十六进制 `ticket`，待平台确认。无可靠序列号时硬件标识可为空。手动连接打印机传 `computer`、`connection` 和 `connection_code`，核对后直接返回 `number`、`paper`。 |
| `poll` | 审批前发送 `identifying`，等待时返回 `{"approved":false}`。通过后返回 `approved:true` 和外设正整数编号 `peripheral`，打印机返回 `number` 及 `paper`。十分钟后申请过期。之后通过[通用调用](exchange.md)提供可用功能并获取任务。 |
| `receipt` | 原样转交网关的 OHP 响应。服务端持久保存后返回 `{"accepted":true}`。 |

桌面端 1.6 起，服务端先升级，再分发客户端。旧客户端的未提交回执仍按原格式交回原平台。服务端可以在独立适配层接收旧格式。新版客户端只执行 OHP 调用，遇到不支持的服务端不会降级到直接操作硬件。

## 独立发行

未指定发行配置的 Rust 构建默认仅本机。编译时可把 `OHP_DISTRIBUTION` 指向可信 JSON 文件。下面的配置会预选一个平台。

```json
{"platform":{"page":"https://lab.example.org/devices","api":"/api/v1/hardware/v2"}}
```

网站版使用[独立发行配置](../desktop/distributions/scientex.json)保留原用户目录、旧网页请求头和升级路径。添加业务平台不会授予它发布客户端更新的权限。更新源和验证公钥由发行方随程序提供。切换业务平台不会更换软件发行方。
