## 兼容性和可靠性更新

- 同一任务 UUID 即使变换大小写，也只执行一次。兼容旧版回执，存在历史冲突时停止派发。
- MCP 会话按协商版本返回工具目录和消息，支持 2025-03-26 批量请求。错误输入不再中断后续通信。
- Windows 打印服务故障时仍可发现 USB 串口和相机。无序列号的 USB 转串口可在 Scientex 手动登记。
- [测试范围](https://github.com/xuyuan-hub/open-hardware-protocol/blob/v2.3.5/docs/validation.md) · [macOS 客户端与网关](https://github.com/xuyuan-hub/open-hardware-protocol/releases/tag/desktop-v1.4.1) · [Scientex 设备管理](https://tslab.sjtu.edu.cn/inventory/lab?tab=devices)
