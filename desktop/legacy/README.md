# 命令行工位连接程序

此目录用于保留已有 Python 工位的换机和配对流程。网页上的 [Scientex OHP](../README.md) 可独立安装运行。服务器的审批、配对码和共享打印队列由 Scientex 管理。

使用 Python 3.11 及以上版本。在 OHP 仓库根目录构建网关、运行测试并生成可分发的压缩包。

```sh
cargo build --locked --release --bins
PATH="$PWD/target/release:$PATH" python3 -m unittest discover -s desktop/legacy
mkdir -p desktop/dist
python3 desktop/legacy/package_connector.py desktop/dist/Scientex-Printer.zip
```

解压后按[换机说明](换机说明.txt)操作。使用 OHP 2.3 及以上版本，确保 `open-hardware` 和 `open-hardware-local` 在同一目录。可用 `--gateway` 指定网关完整路径。连接程序调用 `open-hardware-local discover` 查询可识别的打印机。Windows 打印另需安装 pywin32、Pillow 和 pypdfium2。

## 独立打印工位

1. 选择 [cups.json](cups.json) 或 [windows.json](windows.json)，复制为 `bench.local.json`。调整工位、打印机和设备池编号、地点及纸张尺寸。通过环境变量 `OHP_OFFICE_QUEUE` 指定本机系统队列。检查[网关配置](../../docs/bench.md)。
2. 请管理员为该工位创建一次性配对码。运行 `pair`，在密码提示处输入。凭据保存在用户目录下的 `.scientex-hardware`。
3. `run --once` 只上报一次状态，持续运行时仅在授权打印后添加 `--enable-control`。

```sh
open-hardware --config bench.local.json --check
python3 station.py pair --config bench.local.json --pool office-labels
python3 station.py run --config bench.local.json --pool office-labels --once
python3 station.py run --config bench.local.json --pool office-labels --enable-control
```

已安装的旧版命令行程序可继续使用原来的登记和回执接口。更换配置前先核对未完成的任务和未送达的回执。
