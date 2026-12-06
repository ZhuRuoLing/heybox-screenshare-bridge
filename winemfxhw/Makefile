ZIG ?= zig
BUILD_DIR ?= ../target/winemfxhw
VPL_INCLUDE_DIR ?= $(shell pkg-config --variable=includedir vpl)/vpl
CFLAGS ?= -O2 -Wall -Wextra -Werror
MFX_CFLAGS = -I"$(VPL_INCLUDE_DIR)" -DMFX_DEPRECATED_OFF

.PHONY: all

all: $(BUILD_DIR)/libmfxhw64.dll $(BUILD_DIR)/libwinemfxhw.so

$(BUILD_DIR):
	mkdir -p "$@"

$(BUILD_DIR)/libmfxhw64.dll: pe.c unsupported.c exports.def abi.h | $(BUILD_DIR)
	$(ZIG) cc -target x86_64-windows-gnu $(CFLAGS) $(MFX_CFLAGS) -shared pe.c unsupported.c exports.def -o "$@"

$(BUILD_DIR)/libwinemfxhw.so: unix.c abi.h | $(BUILD_DIR)
	$(ZIG) cc -target x86_64-linux-gnu.2.34 $(CFLAGS) $(MFX_CFLAGS) -fPIC -shared "$<" -ldl -pthread -o "$@"
