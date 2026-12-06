# 安装与配置

本教程针对 **Linux x86_64 / GNOME Wayland / 黑盒语音 Windows x64 1.64.0**。在图形会话中打开终端，从仓库根目录用 Bash 操作。
建议使用黑盒专用的 Proton 前缀；不要用 Steam 游戏的现有前缀做实验。部署和回滚前都要从托盘**完全退出黑盒**。

## 1. 准备依赖与前缀

- 桌面：PipeWire、会话 D-Bus、`xdg-desktop-portal` 及 GNOME 后端 `xdg-desktop-portal-gnome`。以当前桌面用户运行，不用 `sudo`。
- 运行容器：在 Steam 中安装 **Steam Linux Runtime 4** 和 **Proton Experimental**。本教程使用 Proton 内置 GStreamer 1.22 的已验证组合。
- 构建：近期稳定 Rust（至少 1.92）、Zig、`cargo-zigbuild`、Node.js/npm、Node-API 开发头文件、Python 3、`pkg-config`、`patch`、`ar` 和 `tar`。
- Linux 开发库：GStreamer ≥ 1.22（含 App、Video 开发文件）、GLib/GObject 和 PipeWire 开发文件。
  `pkg-config --modversion gstreamer-1.0 gstreamer-app-1.0 gstreamer-video-1.0 glib-2.0 libpipewire-0.3` 应能找到它们。

配置路径。已有兼容前缀的话，把 `compat` 改成其**包含 `pfx/` 的父目录**。若 Steam 安装在其他位置，调整 `steam`。
插件构建脚本在该目录的 `steamapps/common/` 下查找 Proton Experimental。

```bash
repo=$PWD
steam="$HOME/.local/share/Steam"
tools="$steam/steamapps/common"
runtime="$tools/SteamLinuxRuntime_4/run"
proton="$tools/Proton - Experimental/proton"
state="${XDG_DATA_HOME:-$HOME/.local/share}/heybox-screenshare"
compat="$state/compat"
umask 077
mkdir -p -- "$state" "$compat"
```

如果前缀还没安装黑盒，使用本教程验证的 `chat_installer_x64_new_1.64.0.1602.exe`（173,599,704 字节）。
`x64` 指安装后的客户端；安装器外壳被 `file` 识别为 32 位 `PE32` 是正常的。下方命令先校验安装器的 SHA-256，
匹配才启动安装。若不匹配，不要使用该文件；已装好兼容客户端则跳过这一步。

```bash
installer="$HOME/Downloads/chat_installer_x64_new_1.64.0.1602.exe"
installer_sha256=1e6b653a2016bc12f8596fae2e56b7c277af5cae48c436046d373c3578a0372c
printf '%s  %s\n' "$installer_sha256" "$installer" | sha256sum --check - &&
  STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam" STEAM_COMPAT_DATA_PATH="$compat" \
    "$runtime" -- "$proton" waitforexitandrun "$installer"
```

按提示完成安装后，从托盘完全退出客户端。默认安装布局如下；若选择了其它安装位置，调整 `app` 和第 5 节的 Windows 路径。

```bash
client="$compat/pfx/drive_c/users/steamuser/AppData/Local/Qingfeng/HeyboxChat/1.64.0"
app="$client/resources/versions/1.64.0/app"
test -f "$client/HeyboxChat.exe" && test -f "$app/source/preload/index.js"
```

## 2. 构建桥接

从仓库根目录构建发布版，默认不写桥接诊断流水。不需要 `npm install`；若 `node_api.h` 不在 `/usr/include/node`，
设置 `NODE_INCLUDE_DIR` 为头文件所在目录。已装 `cargo-zigbuild` 可跳过安装命令。

```bash
rustup target add x86_64-pc-windows-gnu
cargo install --locked cargo-zigbuild
cargo build -p bridge-linux --locked --release
cargo zigbuild -p bridge-windows --target x86_64-pc-windows-gnu --locked --release
npm --prefix node run addon:build
```

## 3. 构建 Proton 用的 PipeWire 插件

使用修复裁剪和恢复取帧的 `0.3.65+crop-resume` 插件。不要把宿主的整套 GStreamer 插件目录加进 Proton 1.22。
从 [Debian 软件包归档](https://snapshot.debian.org/) 取得 `pipewire_0.3.65.orig.tar.bz2` 和以下 `amd64` 开发包；
这里仅解包头文件，不需要把旧库安装到宿主系统。

| Debian 包 | 已验证版本 |
| --- | --- |
| `libgstreamer1.0-dev` | `1.22.0-2+deb12u1` |
| `libgstreamer-plugins-base1.0-dev` | `1.22.0-3+deb12u6` |
| `libpipewire-0.3-dev` | `0.3.65-3+deb12u1` |
| `libspa-0.2-dev` | `0.3.65-3+deb12u1` |

把上述五个文件单独放到 `downloads`。保留解包后的 `usr/include/` 层级；脚本会校验源归档 SHA-256。

```bash
downloads="$HOME/Downloads/heybox-pipewire"
headers=$(mktemp -d "$state/headers.XXXXXX")
for package in "$downloads"/*.deb; do
  ar p "$package" data.tar.xz | tar -xJf - -C "$headers"
done
STEAM_ROOT="$steam" bash scripts/build_crop_plugin.sh "$downloads/pipewire_0.3.65.orig.tar.bz2" "$headers"
```

把脚本最后打印的 `Plugin directory:` 路径填入 `built_plugins`。部署时将插件复制进同一个私有部署目录，
避免清理仓库 `target/` 后破坏已启动的配置。

## 4. 备份并部署

以下命令在客户端完全退出后运行。用同一个 Bash 会话继续，保留前面设置的路径变量，并将 `built_plugins` 换成上一步的实际输出。
补丁器会校验原件，遇到未知版本应停止，不要跳过检查。脚本只在暂存目录处理 SDK，确认所有步骤都成功后才复制到安装目录。

```bash
set -euo pipefail
built_plugins="$repo/target/pipewire-crop.REPLACE_ME/plugins"
test -s "$built_plugins/libgstpipewire.so"
work=$(mktemp -d "$state/deploy.XXXXXX")
stage="$work/staged"
trtc='node_modules/trtc-electron-sdk/build/Release/liteav.dll'
volc='node_modules/@volcengine/vertc-electron-sdk/build/Release/VolcEngineRTC.dll'
added=(addon/heybox_screenshare_bridge.node addon/bridge_windows.dll addon/libbridge_linux.so
  source/preload/heybox-wayland-bridge.cjs)

for file in "${added[@]}"; do
  test ! -e "$app/$file" && test ! -L "$app/$file" || exit 1
done

npm --prefix node run patch -- "$app" "$stage"
mapfile -t replaced < <(cd "$stage" && find webapp source -type f ! -name heybox-wayland-bridge.cjs | sort)
replaced+=("$trtc" "$volc")
mkdir -p -- "$work/original" "$work/plugins" "$stage/addon"
(cd "$app" && cp -a --parents "${replaced[@]}" "$work/original/")
(cd "$work/original" && sha256sum "${replaced[@]}") > "$work/original.sha256"
(cd "$app" && cp -a --parents "$trtc" "$volc" "$stage/")

python3 scripts/disable_magnifier.py "$stage/$trtc" "$stage/$volc"
python3 scripts/patch_bridge.py "$stage/$trtc" "$stage/$volc"
cp -- target/node-addon/heybox_screenshare_bridge.node \
  target/x86_64-pc-windows-gnu/release/bridge_windows.dll target/release/libbridge_linux.so "$stage/addon/"
cp -- "$built_plugins/libgstpipewire.so" "$work/plugins/"
(cd "$stage" && sha256sum "${replaced[@]}" "${added[@]}") > "$work/deployed.sha256"
printf '%s\n' "${added[@]}" > "$work/added-files.list"
printf '请保存回滚目录：%s\n' "$work"

(cd "$app" && sha256sum -c "$work/original.sha256")
(cd "$stage" && cp -a --parents "${replaced[@]}" "${added[@]}" "$app/")
(cd "$app" && sha256sum -c "$work/deployed.sha256")
```

保留打印出的 `work` 路径。`original/` 是未修改的原件，SDK 脚本产生的中间备份不等同于恢复原版用的备份。
三个桥接二进制应来自同一次构建组合，只在 `app/addon/` 部署一套。

## 5. 启动与验证

每次启动用一个新的日志目录。重新打开终端时，先重新设置第 1 节变量和上一步得到的 `work`；不要再次启动已有的黑盒实例。

```bash
umask 077
run_dir=$(mktemp -d "$work/run.XXXXXX")
printf '%s\r\n' '@echo off' \
  'cd /d C:\users\steamuser\AppData\Local\Qingfeng\HeyboxChat\1.64.0' \
  'HeyboxChat.exe > "%~dp0client.log" 2>&1' \
  'exit /b %errorlevel%' > "$run_dir/launch.cmd"
cmd_path="Z:${run_dir//\//\\}\\launch.cmd"
printf '本次日志目录：%s\n' "$run_dir"
STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam" STEAM_COMPAT_DATA_PATH="$compat" \
  GST_PLUGIN_PATH_1_0="$work/plugins" GST_REGISTRY_FORK=no GST_REGISTRY="$run_dir/gst-registry.bin" \
  "$runtime" -- "$proton" waitforexitandrun cmd.exe /c "$cmd_path" > "$run_dir/launcher.log" 2>&1
```

这里的 `cmd.exe` 负责运行启动批处理和重定向日志，可以最小化，但不要直接关掉。它不是共享的转接窗口。

1. 加入语音频道，选择线路 1 或线路 2。打开共享列表，在窗口分类点击「共享 Wayland 窗口…」。
2. 在 GNOME 的授权弹窗里选择要共享的真实窗口。保持该源未最小化；取消授权不应开始共享。
3. 让接收端确认画面持续更新。可在共享时调整源窗口大小，确认桌面不出现转接窗口，并检查远端画面比例。
4. 从黑盒停止共享，或从 GNOME 共享指示器撤销；重新打开选源列表应能再次共享。

没有卡片时检查线路、`app/addon/` 的三个文件和 `client.log` 的 preload 错误。需要诊断时，在上面启动命令前设置环境变量，
用新日志目录重跑，不用覆盖上一次的日志：

- `export HEYBOX_BRIDGE_DIAGNOSTICS=1`：开启尺寸变化、`client.log` 的 `fresh/cached/failed`、`launcher.log` 的 `source/empty` 等摘要。
  调试构建默认开启摘要，发布构建默认关闭；设为 `0` 可关闭摘要。真正的加载和采集错误始终保留。
- `export HEYBOX_BRIDGE_TRACE_USER32=1`：额外逐条记录 SDK 的 USER32 调用。两种构建默认都不开，只有定位 SDK 抓取路径时才建议开启。

排查结束后用 `unset HEYBOX_BRIDGE_DIAGNOSTICS HEYBOX_BRIDGE_TRACE_USER32` 恢复默认。黑盒与 Proton 自身仍可能写日志；
原始客户端日志可能含账号或会话凭据，只分享脱敏后的必要诊断行。

## 6. 恢复原版

从托盘退出客户端后，在设置好 `app` 与原部署的 `work` 的 Bash 会话中运行。若校验失败，不要覆盖已更新或另行修改的文件。

```bash
set -euo pipefail
(cd "$app" && sha256sum -c "$work/deployed.sha256")
(cd "$work/original" && sha256sum -c "$work/original.sha256")
mapfile -t restore_files < <(cd "$work/original" && find . -type f -printf '%P\n' | sort)
archive=$(mktemp -d "$work/removed.XXXXXX")
(cd "$work/original" && cp -a --parents "${restore_files[@]}" "$app/")
while IFS= read -r file; do
  mkdir -p -- "$archive/$(dirname "$file")"
  mv -- "$app/$file" "$archive/$file"
done < "$work/added-files.list"
(cd "$app" && sha256sum -c "$work/original.sha256")
```

不需要卸载宿主组件或删除 Proton 前缀。回滚后可按安装时的方式正常启动原版客户端，不传入桥接插件路径。
