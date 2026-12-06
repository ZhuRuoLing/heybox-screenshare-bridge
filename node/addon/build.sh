#!/bin/sh
set -eu

addon=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH='' cd -- "$addon/../.." && pwd)
headers=${NODE_INCLUDE_DIR:-/usr/include/node}
output=${1:-"$root/target/node-addon"}

if [ "$#" -gt 1 ] || [ ! -r "$headers/node_api.h" ]; then
    printf '%s\n' 'Usage: NODE_INCLUDE_DIR=/path/to/node/headers npm run addon:build -- [output-directory]' >&2
    exit 1
fi

mkdir -p -- "$output"
zig cc -target x86_64-windows-gnu -std=c11 -O2 -shared -Wall -Wextra -Werror -Wno-unused-parameter \
    -I"$headers" "$addon/bridge.c" -o "$output/heybox_screenshare_bridge.node"
printf 'Built %s\n' "$output/heybox_screenshare_bridge.node"
