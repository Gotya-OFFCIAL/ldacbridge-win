# 参考实现与硬件核实（2026-12-13）

## 1. BlueCaster

- 仓库：<https://github.com/SeiyaFunaokaJP/BlueCaster>
- 默认分支：`develop-v3.x`，本地核对提交 `222abc4b66bdc0ee909bd01cc9a900e34ae999d2`（2026-12-13）
- 许可：源码 **Apache-2.0 OR MIT**。注意：官方发行二进制内含 BTstack，BTstack 许可仅允许个人、非商业使用；所以发行版整体只能个人非商业使用。
- 实现方式：Rust + BTstack（C，FFI）。`hci-transport` 是自研 Rust crate，用 `nusb 0.2.8` 走 WinUSB；HCI/L2CAP/AVDTP/A2DP 由 BTstack 完成。
- 对本项目价值：
  - `app/src/crates/hci-transport/src/usb.rs`：WinUSB 枚举、claim interface、event/ACL 端点、命令控制传输、复位和错误恢复的完整参考。
  - `app/src/crates/win-sys/src/driver.rs`：用 Windows 自带 `winusb.inf` 把蓝牙棒切到 WinUSB 的完整 SetupAPI 实现（含恢复原驱动）。
  - `app/src/crates/bt-host/src/chips.rs`：`0BDA:A728 -> RTL8761B` 的映射（注释标明 issue #808 实测）。
  - `app/src/crates/bt-host/src/realtek_btnic.rs`：Realtek Windows 驱动固件文件格式与 RTL8761B 项目号 14。
- 结论：可作为**架构/协议参考**；不能把 BTstack 部分当作可自由再分发的依赖。本项目坚持纯 Rust，不链接 BTstack。

## 2. OpenLDAC-Windows

- 仓库：<https://github.com/shubhamkjha369/OpenLDAC-Windows>
- 提交：`6b1d22b2d332771adeb2cbe5ef4c839e73c66a4a`（2026-10-27），Apache-2.0
- **关键核实结果：没有 HCI 传输层。**
  - `src/bluetooth/avdtp_streamer.py` 的 `packetize_frames()` 只构造 RTP/AVDTP 包并累计统计，返回值无人发送；全仓库没有 socket、AF_BTH、WinUSB、libusb、L2CAP 或 HCI 代码。
  - `device_manager.py` 只读 Windows 注册表里的已配对设备。
  - 因此它无法真正发射 LDAC；只能作为 RTP 打包格式的参考，AVDTP 信令也缺失。
- 结论：不作为传输层参考；后续若参考其 RTP 打包，需自行按 A2DP/LDAC 规范复核。

## 3. 硬件核实

`Get-PnpDevice` / `nusb` 枚举结果：

```
FriendlyName : Realtek Bluetooth 5.4 Adapter
InstanceId   : USB\VID_0BDA&PID_A728\00E04C239987
Manufacturer : Realtek Semiconductor Corp.
Driver       : oem29.inf / RtkBtFilter 1.9.1051.3013 (BTHUSB)
Location     : Port_#0012.Hub_#0001
```

- `0BDA:A728` 在 BlueCaster 的 OEM 表中明确映射为 **RTL8761B**（issue #808）。
- 安装的 Realtek 驱动 INF（`C:\Windows\INF\oem29.inf`）同时安装
  `rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new.dat`，确认是 RTL8761B 系。
- 切换前 Windows 没有任何已配对蓝牙设备（`bluecaster-core --cli -l` 输出 `No paired Bluetooth devices found`），切换不影响现有外设。

## 4. WinUSB 切换记录

使用 BlueCaster 3.1.4 官方发布的 `bluecaster-driver.exe` 作为开发期工具（仅切换驱动，不参与产品运行）：

```
bluecaster-driver.exe assign "USB\VID_0BDA&PID_A728\00E04C239987" --out docs/driver-assign.json
```

结果：`kind=winusb`，服务 `WINUSB`，INF `winusb.inf`，class `USBDevice`，`reboot_required=false`，无断开设备。
原驱动记录（`previous`，含 `oem29.inf / RsBthFilter.NT / BTHUSB`）保存在 `docs/driver-assign.json`，用于恢复：

```
bluecaster-driver.exe restore "USB\VID_0BDA&PID_A728\00E04C239987" --previous @docs/driver-assign.json
```
