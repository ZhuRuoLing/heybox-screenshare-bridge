#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || ! -t 0 ]]; then
    printf 'Usage (in a graphical terminal): bash %s OLD_PLUGIN_DIR EXPERIMENTAL_PLUGIN_DIR\n' "$0" >&2
    exit 2
fi

old_plugins=$(realpath -e -- "$1")
new_plugins=$(realpath -e -- "$2")
repo=$(dirname -- "$(dirname -- "$(realpath -e -- "$0")")")
target=$(realpath -e -- "${CARGO_TARGET_DIR:-$repo/target}")
steam=${STEAM_ROOT:-"$HOME/.local/share/Steam"}
tools="$steam/steamapps/common"
proton="$tools/Proton - Experimental"
winebin="$proton/files/bin"
runtime="$tools/SteamLinuxRuntime_4/run"
windows="$target/x86_64-pc-windows-gnu/debug"

for program in "$winebin/wine" "$winebin/wineserver" "$proton/proton" "$runtime" /usr/bin/python; do
    if [[ ! -x $program ]]; then
        printf 'Missing executable: %s\n' "$program" >&2
        exit 2
    fi
done
for artifact in "$windows/bridge-smoke.exe" "$windows/bridge_windows.dll" "$target/debug/libbridge_linux.so" \
    "$old_plugins/libgstpipewire.so" "$new_plugins/libgstpipewire.so"; do
    if [[ ! -f $artifact ]]; then
        printf 'Missing artifact: %s\n' "$artifact" >&2
        exit 2
    fi
done

scratch=$(mktemp -d "${TMPDIR:-/tmp}/heybox-motion.XXXXXX")
mkdir -- "$scratch/compat"
cp -- "$windows/bridge-smoke.exe" "$windows/bridge_windows.dll" "$target/debug/libbridge_linux.so" "$scratch/"
printf '本轮日志：%s\n' "$scratch"

unset LD_LIBRARY_PATH WINEDLLPATH WINEPREFIX WINESERVER GST_PLUGIN_PATH GST_PLUGIN_PATH_1_0
unset GST_PLUGIN_SYSTEM_PATH GST_PLUGIN_SYSTEM_PATH_1_0 GST_PLUGIN_SCANNER GST_PLUGIN_SCANNER_1_0 GST_REGISTRY_FORK
export WINEDEBUG=-all HEYBOX_BRIDGE_DIAGNOSTICS=1 GST_DEBUG_NO_COLOR=1
export GST_DEBUG='2,pipewiresrc:6,GST_CAPS:5,appsink:5'

GDK_BACKEND=wayland /usr/bin/python "$repo/scripts/motion_source.py" > "$scratch/gtk.log" 2>&1 &
source_pid=$!
trap 'kill "$source_pid" 2>/dev/null || true' EXIT

gate() {
    printf '\n[%s] 保持 Wayland Motion Source 窗口未最小化，在 Portal 中选它。\n' "$1"
    read -r -p '按 Enter 打开选择器（输入 q 退出）：' answer || exit 0
    [[ $answer != q ]] || exit 0
    if ! kill -0 "$source_pid" 2>/dev/null; then
        printf '动态测试窗口已退出；检查 %s/gtk.log。\n' "$scratch" >&2
        exit 1
    fi
}

run_host() (
    export WINEPREFIX="$scratch/host-pfx" WINESERVER="$winebin/wineserver"
    export GST_REGISTRY="$scratch/host-registry.bin" GST_DEBUG_FILE="$scratch/host-gst.log"
    "$winebin/wine" wineboot -u > "$scratch/host-boot.log" 2>&1 || return
    "$winebin/wine" "$scratch/bridge-smoke.exe" "\??\Z:${scratch//\//\\}\\libbridge_linux.so" --portal --motion
)

run_steam() {
    local mode=$1 plugins=$2
    printf '%s\r\n' '@echo off' \
        "\"%~dp0bridge-smoke.exe\" \"\\??\\%~dp0libbridge_linux.so\" --portal --motion > \"%~dp0$mode-pe.log\" 2>&1" \
        'exit /b %errorlevel%' > "$scratch/$mode.cmd"
    env STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam" STEAM_COMPAT_DATA_PATH="$scratch/compat" \
        GST_PLUGIN_PATH_1_0="$plugins" GST_REGISTRY_FORK=no \
        GST_REGISTRY="$scratch/$mode-registry.bin" GST_DEBUG_FILE="$scratch/$mode-gst.log" \
        "$runtime" -- "$proton/proton" waitforexitandrun cmd.exe /c "Z:${scratch//\//\\}\\$mode.cmd"
}

gate '宿主 GStreamer'
printf '正在启动宿主测试，请等待 Portal 选择器。\n'
host_status=0
run_host > "$scratch/host-pe.log" 2>&1 || host_status=$?
cat -- "$scratch/host-pe.log"
printf '宿主退出码：%s\n' "$host_status"

for mode in steam-old steam-new; do
    plugins=$old_plugins
    if [[ $mode == steam-new ]]; then
        plugins=$new_plugins
    fi
    gate "$mode"
    printf '正在启动 %s，请等待 Portal 选择器。\n' "$mode"
    steam_status=0
    run_steam "$mode" "$plugins" > "$scratch/$mode-launcher.log" 2>&1 || steam_status=$?
    if [[ -f $scratch/$mode-pe.log ]]; then
        cat -- "$scratch/$mode-pe.log"
    else
        tail -n 10 -- "$scratch/$mode-launcher.log"
    fi
    printf '%s 退出码：%s；详细日志：%s/%s-*.log\n' "$mode" "$steam_status" "$scratch" "$mode"
done
