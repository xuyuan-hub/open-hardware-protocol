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

## 平台需要提供的接口

以下是[桌面服务适配层](../desktop/src/relay.rs)的网络接口，独立于[硬件协议](protocol.md)。客户端向上述服务路径下的三个子路径主动发起 HTTPS POST。请求使用 JSON、`Origin`、`X-OHP-Station` 和 `Authorization: Bearer …`。工位标识为 `relay-` 加 24 位十六进制，同一设备在新平台使用独立随机凭据。平台在登记时接收凭据，后续必须核验。请勿把凭据写入日志、返回给网页或转发给其他平台。

| 子路径 | 请求与响应 |
| --- | --- |
| `register` | 发送 `computer`、`connection`、`enroll:false`、`hardware_id` 和 `desktop_device:{kind,model}`。返回 32 位十六进制 `ticket`，待平台确认。无可靠序列号时硬件标识可为空。手动连接打印机传 `computer`、`connection` 和 `connection_code`，核对后直接返回 `number`、`paper`。 |
| `poll` | 确认前发送 `identifying`，等待时返回 `{"approved":false}`。通过后返回 `approved:true` 和外设正整数编号 `peripheral`，打印机则返回 `number` 及 `paper`。十分钟后申请过期。外设上线发送 `observed`，响应 `{"accepted":true}`。识别和在线值为硬件标识或 null，手动登记的串口为布尔值。打印机发送 `shared_ready` 和 `hardware_id`，无任务时返回 `{}`，有任务时返回 `job`。解绑可返回 `{"detached":true}`。 |
| `receipt` | 提交 `shared_job` 和 `receipt`，其中含 `queue`、`claim`、`status` 及 `spool_job` 或 `detail`。平台按任务和领取凭证去重，持久保存后才返回 `{"accepted":true}`。 |

打印任务需要 UUID 格式的 `id`、领取凭证 `claim`、Base64 编码的 `pdf`、原始 PDF 的小写 SHA-256 摘要 `digest` 和 `paper`。纸张尺寸用毫米表示，例如 `{"width_mm":30,"feed_mm":20}`。只向就绪的对应设备派单。`submitted` 表示已交给系统打印队列，`review` 表示需要核对现场情况。未确认的回执保留在原平台目录，不能据此重复派单。相机和串口在该接口上提供登记与在线状态。

## 独立发行

未指定发行配置的 Rust 构建默认仅本机。编译时可把 `OHP_DISTRIBUTION` 指向可信 JSON 文件。下面的配置会预选一个平台。

```json
{"platform":{"page":"https://lab.example.org/devices","api":"/api/v1/hardware/v2"}}
```

网站版使用[独立发行配置](../desktop/distributions/scientex.json)保留原用户目录、旧网页请求头和升级路径。添加业务平台不会授予它发布客户端更新的权限。更新源和验证公钥由发行方随程序提供。切换业务平台不会更换软件发行方。
