# Heybox Screenshare Bridge

在 Linux 的 GNOME Wayland 会话中，通过 Proton 运行黑盒语音并共享 Wayland 窗口。黑盒里选择「共享 Wayland 窗口…」，
再在系统弹窗中选择要共享的窗口；采集由 ScreenCast Portal 和 PipeWire 完成，编码和发送仍由黑盒的 RTC SDK 处理。

转接使用真实但不可见的 `HWND`。它会随输入画面调整尺寸，但不会在桌面上出现。桥接不保存帧文件，也不采集音频。

## 安装与使用

从 [安装与配置](INSTALLATION.MD) 开始。教程包含前置依赖、构建、补丁部署、启动、验证和恢复原版。项目不分发黑盒客户端或预编译补丁。

## 兼容范围

- 已实测：Linux x86_64、GNOME Wayland、Steam Linux Runtime 4、Proton Experimental、黑盒语音 Windows x64 `1.64.0`。
- 支持线路 1（TRTC / LiteAV）和线路 2（ByteRTC）。线路 3 的 Chromium 抓屏不走桥接。
- 补丁只接受已知 SHA-256 的客户端文件。客户端升级后不要强行套用旧补丁。
- 两条线路都已用隐藏窗口起播。部分采集源仍可能间歇不出新帧；显示分辨率和编码帧率由桌面与 SDK 决定。

前端补丁、Node-API 接口及开发测试见 [node/README.md](node/README.md)。
