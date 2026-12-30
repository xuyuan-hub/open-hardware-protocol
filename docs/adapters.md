# 设备接入与公开资料

这份清单按控制接口选型。相同品牌的不同固件可能需要不同适配器。下面列出的硬件是候选配置，测试边界见[验证范围](validation.md)。

## 物联网与工业仪表

[接入指南](iot.md)说明 HTTP JSON、MQTT JSON、Modbus TCP、Modbus RTU 的设备配置和报文处理。可直接试用[通用示例](../examples/iot.json)或[型号示例](../examples/connected-devices.json)。Modbus 只读，JSON 写操作限于已登记的属性和取值。

## 本地外设

标签打印、串口秤、扫码器与 UVC 相机请使用[外设驱动与配置指南](bench.md)。这些设备与下面的六个网络适配器可以放在同一配置的 `devices` 数组中。不能复用已登记的目标编号。

## 机器人与 3D 打印工位配置

[示例配置](../examples/station.json) 包含六个设备。真实使用时在版本库外建立单独的 JSON 文件，先只留一个设备。所有示例网络地址和运动数据都需要替换。只有现场管理员可以调整 `permit`、地址和预设。实际密钥由启动网关的受信任宿主注入。不要把带密码的地址放进配置文件，也不要把配置文件提交到 Git。

| 配置项 | 含义 |
| --- | --- |
| `target_id`、`station_id` | 稳定的设备编号与工位编号，使用小写字母、数字、连字符 |
| `title`、`location` | 人能识别的名称和位置，至少给出 `location.label` |
| `revision`、`manufacturer`、`model` | 配置修订号、厂商及型号。VDA 车的制造商还参与主题生成 |
| `driver`、`endpoint` | 本地通信适配器和控制端地址。只允许该驱动适用的 URL 协议 |
| `permit` | 可执行的命令或预设名。空数组表示本实例没有控制动作 |
| `key_env` | HTTP 适配器读取 API Key 的环境变量名。WebSocket 适配器可用于上游代理要求的 Bearer 令牌。没有使用此认证时去掉字段 |

**开机顺序**　先在控制器上验证设备状态、停止能力和现场保护，再检查工位配置和只读结果。在隔离测试环境确认允许动作，逐台开放控制。对正在运行的机器，先向现场负责人确认作业归属。公开例程未实现用户登录和操作员权限管理。只允许受信任的本地客户端调用。TCP、明文 HTTP / MQTT / WebSocket 只能在受保护的隔离网络使用。

## 3D 打印台

[Voron 的软件选型](https://docs.vorondesign.com/build/software/)列出了 Klipper 生态的前端及 OctoPrint。请核对打印机背后的实际服务，配置其 API 根地址。两个适配器都实现 `print3d_control_v2`，命令为 `pause`、`resume`、`cancel`。每次先读当前作业状态，再判断命令是否合法。操作影响届时的当前作业，未实现文件上传、切片、选择文件或新建打印。

| 驱动及公开实现 | 状态与动作 |
| --- | --- |
| [OctoPrint](https://github.com/OctoPrint/OctoPrint) · [Job API](https://docs.octoprint.org/en/main/api/job.html) | `GET /api/job` 查看状态。暂停和继续都向 `POST /api/job` 传 `command=pause` 和明确的 action，避免切换语义。取消传 `command=cancel`。预期 HTTP 204 |
| [Moonraker](https://github.com/Arksine/moonraker) · [Printer API](https://moonraker.readthedocs.io/en/latest/external_api/printer/) | `GET /printer/objects/query?print_stats=state`。动作映射到 `POST /printer/print/{pause,resume,cancel}`，确认响应中的 result 为 ok |

使用最小权限的 [OctoPrint API Key](https://docs.octoprint.org/en/main/api/general.html) 或 [Moonraker API Key](https://moonraker.readthedocs.io/en/latest/external_api/authorization/)。当前支持 `X-Api-Key`。这两类请求只确认受理，之后重新读取当前状态。

## 移动机器人

**Nav2。** [TurtleBot3 Navigation2](https://github.com/ROBOTIS-GIT/turtlebot3/tree/main/turtlebot3_navigation2) 可作为参考平台。工位还需要支持 ROS 2 Action 的 [rosbridge_suite](https://github.com/RobotWebTools/rosbridge_suite/blob/ros2/ROSBRIDGE_PROTOCOL.md) 及 rosapi。仅安装导航包不会自动提供 WebSocket。先确认 `/rosapi/action_servers` 和 `/rosapi/action_type` 对目标名称返回正确的服务和类型。

`nav2` 把 `mobile_navigate_v2` 的 `destination` 映射为本地 `presets` 中的 `x_m`、`y_m` 和 `yaw_rad`，在 map 坐标系生成 [NavigateToPose](https://github.com/ros-navigation/navigation2/blob/jazzy/nav2_msgs/action/NavigateToPose.action) 目标。定位、避障、地图版本和目标可达性由现场导航系统验证。网关不发送速度指令。

**VDA 5050。** 依据 [2.1.0 版规范](https://github.com/VDA5050/VDA5050/blob/2.1.0/VDA5050_EN.md) 的 MQTT 主题、即时动作和状态定义实现。可参考 [VDA 5050 官方仓库](https://github.com/VDA5050/VDA5050) 和 [开源库 vda-5050-lib.js](https://github.com/coatyio/vda-5050-lib.js)。没有宣称与其他主版本或完整车队调度兼容。

- `vda5050` 使用 `mqtts://` 或 `mqtt://`。可设置成对的 `user_env` 和 `password_env`。代理 ACL 只授权指定车辆的 state 订阅和 instantActions 发布。只有获得主控授权且不会与既有调度器争用主题与序号时才可启用写入。
- 使用 `uagv/v2/{manufacturer}/{serial}/state`。忽略 retained、身份不符、版本不符和超出时间窗的状态。时钟需同步，状态等待与动作回执等待各为 35 秒。
- 仅支持 `vehicle_pause_v2` 的 `{"command":"pause"}`。车辆必须支持 startPause，处于自动模式、未暂停，且报告的急停及保护区状态正常。按主题持久化 headerId，用请求号做 actionId，以 QoS 0 非保留方式发布到 instantActions。匹配 actionId 且报告 FINISHED、paused 为真、driving 为假，才返回完成。未实现恢复行驶。

## 机械臂

**UR Dashboard。** [UR e-Series Dashboard Server](https://www.universal-robots.com/articles/ur/dashboard-server-e-series-port-29999/) 使用 TCP 29999 和换行分隔的命令。按[控制器命令表](https://www.universal-robots.com/manuals/EN/HTML/SW5_23/Content/prod-dashboard/Dashboard_table.htm)查询 programState。仅在 PLAYING 时暂停，在 PLAYING 或 PAUSED 时停止。配置需符合设备远程控制模式。此驱动不提供上电、解锁、加载、启动或运动脚本。

**ROS 2 轨迹控制。** 可参考 [OpenArm 控制器](https://github.com/enactic/openarm_ros2/blob/main/openarm_bimanual_moveit_config/config/openarm_v1.0/ros2_controllers.yaml) 和 [UR ROS 2 驱动](https://github.com/UniversalRobots/Universal_Robots_ROS2_Driver/blob/jazzy/ur_robot_driver/config/ur_controllers.yaml)。现场必须已验证 [Joint Trajectory Controller](https://control.ros.org/jazzy/doc/ros2_controllers/joint_trajectory_controller/doc/userdoc.html) 和 [FollowJointTrajectory](https://github.com/ros-controls/control_msgs/blob/master/control_msgs/action/FollowJointTrajectory.action)，同时准备好 rosbridge 与 rosapi。

- `ros_arm` 按 `trajectory` 名称选取预设，`joints` 固定关节顺序。预设有 `start_rad` 和目标点数组。每点的 `positions_rad` 是绝对角，`after_ms` 是相对整段轨迹起点的累计时间，严格递增。
- 下发前核对 `joint_topic` 中的 JointState 名称、时间和起点。参考实现只处理旋转关节，对比容差为 0.02 rad，状态最多早 1 秒或晚 0.1 秒。这些是软件拒绝条件，不能证明轨迹安全。仿真时钟与主机不一致时会被拒绝。
- 部署方必须在设备侧校验关节软硬限位、速度、加速度、负载、夹具、碰撞和工作区，并提供独立联锁与急停。示例轨迹只用于回环测试。

两个 ROS 驱动均按动作名和请求号匹配反馈。只允许在创建目标的会话内请求取消。按照 [GoalStatus](https://github.com/ros2/rcl_interfaces/blob/jazzy/action_msgs/msg/GoalStatus.msg) 和动作结果判定终态。300 秒未取得最终结果则进入待核对状态。断开 WebSocket 不保证设备停止。

## 未覆盖的协议

直连 Marlin 串口 G-code、厂商私有云、PROFINET、EtherCAT、通用 Modbus 寄存器写入、CANopen、OPC UA 及原生 ROS 2 DDS 均未作为公共驱动发布。新增适配请从[开发约定](protocol.md#扩展设备)开始。
