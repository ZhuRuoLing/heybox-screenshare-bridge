#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    printf 'Usage: bash %s PIPEWIRE_0.3.65_SOURCE_ARCHIVE DEBIAN_HEADERS_ROOT\n' "$0" >&2
    exit 2
fi

archive=$(realpath -e -- "$1")
headers=$(realpath -e -- "$2")/usr/include
repo=$(dirname -- "$(dirname -- "$(realpath -e -- "$0")")")
steam=${STEAM_ROOT:-"$HOME/.local/share/Steam"}
proton_libs="$steam/steamapps/common/Proton - Experimental/files/lib/x86_64-linux-gnu"

for header in gstreamer-1.0/gst/gstversion.h gstreamer-1.0/gst/video/gstvideometa.h \
    pipewire-0.3/pipewire/version.h spa-0.2/spa/buffer/meta.h; do
    if [[ ! -f $headers/$header ]]; then
        printf 'Missing header: %s\n' "$headers/$header" >&2
        exit 2
    fi
done

printf '%s  %s\n' c78c95cdff2774418f0a9468e94a1b2800761d322f13104df6501e1a0dc92558 "$archive" | sha256sum --check --status
mkdir -p -- "$repo/target"
scratch=$(mktemp -d "$repo/target/pipewire-crop.XXXXXX")
tar -xf "$archive" -C "$scratch"
patch --directory="$scratch/pipewire-0.3.65" --strip=1 < "$repo/scripts/pipewire-0.3.65-crop.patch"
patch --directory="$scratch/pipewire-0.3.65" --strip=1 < "$repo/scripts/pipewire-0.3.65-resume.patch"
printf '%s\n' '#define PACKAGE "pipewire"' '#define PACKAGE_VERSION "0.3.65+crop-resume"' \
    '#define HAVE_GSTREAMER_DEVICE_PROVIDER 1' > "$scratch/config.h"

glib_libs=$(pkg-config --variable=libdir glib-2.0)
pipewire_libs=$(pkg-config --variable=libdir libpipewire-0.3)
glib_flags=$(pkg-config --cflags glib-2.0 gobject-2.0)
read -r -a glib_includes <<< "$glib_flags"
mkdir -- "$scratch/plugins"
zig cc -target x86_64-linux-gnu.2.36 -std=gnu11 -D_GNU_SOURCE -O2 -fPIC -shared -pthread -Wl,-z,defs \
    -I"$scratch" -I"$scratch/pipewire-0.3.65/src" \
    -I"$headers/gstreamer-1.0" -I"$headers/pipewire-0.3" -I"$headers/spa-0.2" "${glib_includes[@]}" \
    "$scratch/pipewire-0.3.65/src/gst/"*.c \
    "$proton_libs/"libgst{base,video,audio,allocators}-1.0.so "$proton_libs/libgstreamer-1.0.so" \
    "$pipewire_libs/libpipewire-0.3.so" "$glib_libs/libglib-2.0.so" "$glib_libs/libgobject-2.0.so" \
    -o "$scratch/plugins/libgstpipewire.so"

printf 'Plugin directory: %s\n' "$scratch/plugins"
