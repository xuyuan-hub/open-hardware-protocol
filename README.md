# STX2 Hardware Protocol

**v1.0.0** · `stx2.hardware/1.0` · Python 3.11+ · [MIT](LICENSE)

通过一个 MCP 服务发现硬件，读取位置和能力，校验参数，提交任务，再用请求号查看结果。设备协议留在工位侧，模型只看得到现场允许的动作和参数。

One MCP endpoint for 3D printers, mobile robots and robot arms. Six local adapters, a simulator and versioned JSON Schemas. **Simulation by default.** Hardware control requires both a station allowlist and an explicit startup flag.

[快速上手](#快速上手) · [协议规范](docs/protocol.md) · [设备接入与资料](docs/adapters.md) · [验证范围](docs/validation.md) · [版本记录](CHANGELOG.md)

## 支持控制哪些硬件

下表的六个适配器都包含实际通信代码，并通过了本机模拟设备的收发测试。**尚未逐款实机验收。** 型号举例表示可以据此检查接入条件。是否兼容取决于控制器实际开放的接口、固件版本和现场配置。

| 硬件和接入条件 | 通信协议 | 可调用的功能 | 当前边界 |
| --- | --- | --- | --- |
| 3D 打印机，已接入 [OctoPrint](https://docs.octoprint.org/en/main/api/job.html) | HTTP(S) REST，JSON | 查询当前作业，暂停、继续、取消 | 只操作当前任务，不上传模型、不发任意 G-code |
| Klipper 3D 打印机，如配置了 [Moonraker](https://moonraker.readthedocs.io/en/latest/external_api/printer/) 的 Voron | HTTP(S) REST，JSON | 查询打印状态，暂停、继续、取消 | 需要 `print_stats` 和相应的打印控制接口 |
| AGV / AMR，如运行 Nav2 的 [TurtleBot3](https://github.com/ROBOTIS-GIT/turtlebot3/tree/main/turtlebot3_navigation2) | ROS 2 Nav2，经 rosbridge WebSocket(S) | 检查导航服务，前往登记站点，查结果，取消本会话目标 | 目标点固定在现场地图，只接受站点名 |
| 支持 [VDA 5050 2.1.0](https://github.com/VDA5050/VDA5050/blob/2.1.0/VDA5050_EN.md) 的搬运车 | MQTT 3.1.1，可用 TLS，JSON | 读取行驶、暂停、工作模式，发送 `startPause`，按动作 ID 核对 | 需调度系统授权。未实现派单、恢复行驶或交通管制 |
| [Universal Robots e-Series](https://www.universal-robots.com/manuals/EN/HTML/SW5_23/Content/prod-dashboard/Dashboard_table.htm)，如 UR5e、UR10e | Dashboard Server，TCP 29999 | 查询、暂停、停止当前程序 | 不加载或启动程序，不解锁保护停机 |
| ROS 2 机械臂，如配置了关节轨迹控制器的 [OpenArm](https://github.com/enactic/openarm_ros2/blob/main/openarm_bimanual_moveit_config/config/openarm_v1.0/ros2_controllers.yaml) | ROS 2 `FollowJointTrajectory`，经 rosbridge WebSocket(S) | 核对起始关节位置，执行预审轨迹，查结果，取消本会话目标 | 仅旋转关节。需要新鲜的 JointState、已验证的轨迹、独立限位和现场联锁 |

接入同一类新设备只需增加登记记录。两台不同品牌的 3D 打印机共用 `print3d_control_v1`。给打印台 A 只授权暂停，给打印台 B 授权暂停和继续，AI 从 `describe_device` 就能看到区别。

### 已定义的其他设备能力

下列是第一版同步发布的协议模板和离线示例。**公共网关没有打包这些设备的现场驱动**，安装后不能直接控制它们。已有工位可以对照模板实现连接，或继续使用原有服务。

| 设备 | 对应接口或传输 | 模板能力 |
| --- | --- | --- |
| 标签打印机，如得力 DL-320 PRO | 共享打印队列，工位侧可用 CUPS / IPP | 按纸宽和走纸长度分配、查实际设备和系统回执 |
| 电子秤、扫码器 | USB 转 RS-232、USB CDC | 读取稳定净重、单次扫码 |
| 相机 | USB UVC | 选择实例支持的拍摄档位，返回图像引用 |
| 控制板、传感器 | Modbus RTU 示例 | 定时补光、读取输入变化 |
| 数粒机 | 模拟任务 | 目标值、容差、进度和取消 |

[全部功能定义](stx2_hw/capabilities) · [设备和池的登记样例](stx2_hw/examples/registrations.json) · [14 个调用样例](stx2_hw/examples/calls.json)

## 快速上手

无需设备即可运行。下列命令在项目根目录执行。Windows PowerShell 使用 `.venv\Scripts\Activate.ps1` 激活环境。

```sh
git clone https://github.com/xuyuan-hub/stx2-hardware-protocol.git
cd stx2-hardware-protocol
python3 -m venv .venv
source .venv/bin/activate
python -m pip install .
python -m stx2_hw.demo
python verify.py
```

演示通过进程内 MCP 客户端执行示例，输出都标记为 `simulation: true`。如要从自己的 MCP 客户端体验，添加以下 stdio 配置，把解释器换成上面虚拟环境的绝对路径。

```json
{
  "mcpServers": {
    "stx2-sim": {
      "command": "/path/to/.venv/bin/python",
      "args": ["-m", "stx2_hw"]
    }
  }
}
```

### 从一句话到一次调用

例如让 AI “查一下打印台 A，正在打印就暂停”。模型先用 `discover_devices` 按 `print3d_control_v1` 筛选，再用 `describe_device` 和 `read_device_status` 核对设备、修订号和当前状态。下面是发送给 `print3d_control_v1` 的**模拟输入**。

```json
{
  "target_id": "print-a",
  "revision": 1,
  "request_id": "3ac8ba70-10e7-46cd-b2ea-5dd78c7b20e2",
  "params": {"command": "pause"}
}
```

用 `get_device_job` 和同一个 `request_id` 查回执。每次新动作生成新 UUID。发生超时时先查原编号，避免重复下发。命令被受理和物理动作已完成分别记录。

## 接入实际设备

1. 复制 [station.json](stx2_hw/examples/station.json) 到版本库外，保留实际设备。填写位置、控制端地址、允许的动作和预设。示例地址使用 `.invalid`，示例坐标和轨迹只用于模拟。
2. 先执行下方第一行离线检查，再用第二行启动只读 MCP。stdio 服务由客户端启动并经标准输入输出通信。密钥通过本地环境变量提供。
3. 按[接入指南](docs/adapters.md)逐台验收。经现场授权并确认设备侧保护有效后，才在客户端启动参数中增加 `--enable-control`。只开放 `permit` 内的动作。设为 `[]` 可保持单台设备只读。

```sh
python -m stx2_hw --config /path/to/station.json --check
python -m stx2_hw --config /path/to/station.json
```

这是单工位、单操作者的参考实现。请在受管网络运行，勿向公网暴露设备端口。导航、关节轨迹、恢复打印均可能引起运动。软件暂停和取消不能替代急停。出现 `review` 时先在控制器上核实实际状态，[按原请求号处理](docs/protocol.md#结果不确定时)。

## 开发与验证

```sh
python -m unittest discover -s tests -v
```

该命令仅在本地回环地址启动临时协议模拟器。新增驱动时，提交功能模板、脱敏登记、状态与执行代码、正常和异常回执测试，并同步更新上表。详见[开发约定](docs/protocol.md#扩展设备)。

STX2 是独立的应用层协议。MCP 是模型侧入口。各厂商名称和链接用于说明接口兼容条件。
