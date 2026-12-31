## 设备发现

没有可靠 USB 序列号的转接器现在也能在本机发现。系统显示实际的串口名称，不会根据端口号自动认领其他电脑上的设备。发现设备不占用串口。

## Mac 网关自动更新

[Scientex OHP 1.3.0 通用版](https://github.com/xuyuan-hub/open-hardware-protocol/releases/tag/desktop-v1.3.0) 包含 OHP 2.3.2 网关和本机工具。1.2.0 及以上版本的客户端运行时会自动检查签名更新，空闲时切换。Mac 软件包未经 Apple 公证。

已单独安装网关的用户只需[更换一次 MCP 启动路径](https://github.com/xuyuan-hub/open-hardware-protocol/blob/v2.3.2/desktop/README.md#mac-现有工位只需更换一次路径)。保留原有配置和参数，当前会话可以继续使用。下次连接时加载新版本。
