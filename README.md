# LDACBridge-Win（公开版）

Windows 上的用户态蓝牙音频发射器：不打内核驱动、不依赖付费驱动，用一支
WinUSB 独占的蓝牙棒自建 HCI/L2CAP/SDP/AVDTP 协议栈，把系统声音编码后直接
发给 A2DP 耳机。

## 当前能力

- USB HCI（WinUSB / nusb），Realtek RTL8761B 固件加载
- SDP / L2CAP / AVDTP / A2DP 信令与媒体通道
- **LDAC**（libldac，990 kbps）
- **SBC**（纯 Rust，Bluedroid port，bitpool 53）
- **AAC**（Fraunhofer FDK AAC，AAC-LC 256 kbps）
- WASAPI loopback 采集默认输出设备，线性重采样到 96 kHz 立体声
- 440 Hz 测试音与系统声音实时推流
- LDAC 可选 HQ 990 / SQ 660 / MQ 330 kbps（`--ldac-quality`）

公开版不包含 aptX、LHDC V5、aptX Adaptive 等私有/受限组件；这些只存在于
私有仓的 full 版本。

## 构建

```powershell
cargo build --release
```

产物在 `target/release/ldacbridge.exe`。

依赖：Rust 1.80+、Windows 10/11、MSVC 工具链。LDAC/AAC 的 C 源码已随仓库
vendor 在 `third_party/`，不需要联网下载。

## 使用

先让蓝牙适配器处于 WinUSB 模式（可用 BlueCaster 的 `bluecaster-driver` 工具
切换，切换前记录原驱动以便恢复），然后：

```powershell
# 探测适配器
ldacbridge adapters
ldacbridge probe

# 连接耳机并推 3 秒 LDAC 测试音
ldacbridge stream 01:42:AE:54:8D:CB --codec ldac --seconds 3

# 采集系统声音并持续推送（Ctrl+C 结束）
ldacbridge stream 01:42:AE:54:8D:CB --codec ldac --source system --seconds 0

# SBC / AAC
ldacbridge stream 01:42:AE:54:8D:CB --codec sbc --seconds 3
ldacbridge stream 01:42:AE:54:8D:CB --codec aac --seconds 3

# 自动码率：按耳机地址读取已保存档位（未保存时默认 HQ）
ldacbridge stream 01:42:AE:54:8D:CB --codec ldac --ldac-quality auto --seconds 10

# 手动指定并记住该耳机的档位（之后 auto 会使用）
ldacbridge stream 01:42:AE:54:8D:CB --codec ldac --ldac-quality sq --remember-quality --seconds 10
```

注意：WinUSB 独占期间 Windows 自带蓝牙栈不可用；恢复原驱动后 Windows
蓝牙恢复正常。

## 许可

本项目代码 Apache-2.0。第三方组件与许可见 `docs/ATTRIBUTION.md`、
`NOTICE` 以及 `third_party/` 内各许可证文件。