# 黑盒选源弹窗补丁

对已校验的黑盒 x64 1.64.0 前端产物生成补丁副本，不需要下载 npm 依赖：

```bash
app=/path/to/1.64.0/resources/versions/1.64.0/app
npm --prefix node run patch -- "$app" /path/to/new-staging-directory
HEYBOX_APP_DIR="$app" npm --prefix node test
```

输出目录必须不存在。补丁器校验五份源文件的 SHA-256 和编辑锚点，检查生成文件的 JS 语法，只写输出目录，不修改安装树或启动客户端。
输出包括选源弹窗、共用 RTC 路径、TRTC 窗口音频分支、ByteRTC 采集区域、preload 和 preload 辅助模块。

## 原生模块

从项目根目录构建（需要 Zig、`cargo-zigbuild` 和 Node-API 头文件；头文件默认在 `/usr/include/node`，可用 `NODE_INCLUDE_DIR` 覆盖）：

```bash
npm --prefix node run addon:build
cargo zigbuild -p bridge-windows --target x86_64-pc-windows-gnu --locked
cargo build -p bridge-linux --locked
```

部署时，将 `target/node-addon/heybox_screenshare_bridge.node`、匹配的 `bridge_windows.dll` 和 `libbridge_linux.so` 放进补丁前端的 `APP_DIR/addon/`。Windows x64 主 frame 的 preload 显式加载 `.node`；模块按自身目录的绝对路径载入桥接 DLL，不通过当前工作目录搜索，也不会自动修改 SDK。两条线路仍需用 `scripts/patch_bridge.py` 重定向导入；不要部署第二份同名 DLL。模块不存在或初始化失败时不干预普通选源，加载失败会记录错误。发布构建和诊断开关见 [安装与配置](../INSTALLATION.MD)。

- `getTargetHwnd()`：返回空闲或已注册的转接 HWND（十进制字符串），未就绪时返回 `null`。加载模块时创建真实的无边框顶层窗口，从不显示。
- `prepare(hwnd)`：接受十进制字符串，返回 `{ promise, cancel }`。工作线程等待 Portal 授权和首帧，成功时
  `promise` 给出 `{ width, height, token }`，其中 `token` 是 BigInt。可在任务开始前调用 `cancel()`。
  取消生效时，`promise` 等到清理完成才给出 `null`。如果工作线程已提交成功结果，调用方仍须释放收到的 token。
- `release(token)`：异步释放对应会话。停止后即使该会话已经被 Portal 撤销，也应可安全调用；旧 token 不得影响新会话。

选源列表为这个真实 HWND 添加「共享 Wayland 窗口…」卡片，不依赖 SDK 枚举，不请求 Windows 窗口预览。点选后先等待 Portal，再沿原路径登记和启动共享。转接会话只走 TRTC 或 ByteRTC，不走 Chromium P2P 本地抓屏，且不共享窗口音频、不支持在共享中切换进出转接源。取消、弹窗关闭或 RTC 启动失败时不应留存桥接会话。

共享中退出语音时，TRTC 先停止共享子流，ByteRTC 沿用 SDK 的退出清理；随后释放桥接会话，即使 RTC 退出报错也会尝试释放。
关闭选源弹窗会取消其待处理的 Portal 授权。退出语音会取消并等待待处理的原生请求，迟到的会话也会先释放，再继续 RTC 退出和刷新。

窗口尺寸变动时，转接线程调整同一个 HWND，客户区与窗口外框都按帧尺寸更新。ByteRTC 请求整个桥接窗口，TRTC 不绘制高亮边框。只有经桥接 DLL 转发的 SDK `IsWindowVisible` 对已注册目标返回真；系统查询仍返回假，其他 HWND 仍用系统行为。

独立验证可将 `addon/smoke.cjs` 与三份构建产物放在同一个临时目录，用隔离 Wine 前缀的 Windows x64 Node 执行。
默认测试入队时立即取消。加 `--cancel-pending` 测等待 Portal 时的原生取消，保持授权弹窗打开即可。
加 `--cancel` 测 Portal 界面取消，加 `--portal` 测选窗、保持原 HWND、释放和重建。
