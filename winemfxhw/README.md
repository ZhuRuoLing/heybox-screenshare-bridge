# winemfxhw

独立于屏幕采集桥的 legacy MFX x64 兼容层：Windows `libmfxhw64.dll` 经 Wine unixlib 把编码请求转给 Linux Intel VPL GPU Runtime。
导出名称和序号与 Intel Windows 驱动 `32.0.101.8993` 的 `libmfxhw64.dll` 一致。

## 当前支持

- 63 个导出中，14 个接到实际会话、版本/能力查询、H.264 编码与同步；其余 49 个返回 `MFX_ERR_UNSUPPORTED`。
- 支持 MFX 1.x 硬件会话和系统内存 NV12 输入。D3D11 会话请求在 Unix 侧使用 VA-API，不转换 D3D11 设备或纹理。
- 编码参数支持 `CDOP`、`CDO2`、`CDO3`；逐帧码流输出可带一个 `ENFI`。这些缓冲按结构大小验证后原样转给 VPL，
  其余扩展仍拒绝。
- 不接收外部分配器、显存帧、受保护内容或外部线程，不实现解码和视频处理。
  PE 和 ELF 持有库引用至进程结束；调用方仍须关闭 MFX 会话，并按 MFX 约定保持异步帧和码流缓冲存活到同步结束。
- **已通过线路 2（ByteRTC）测试。** 在 Meteor Lake Arc、Proton Experimental 的隔离客户端中，系统内存 H.264
  共享和停止后重新起播均使用 QSV；远端画面正常，Intel 视频引擎在共享期间有活动，未见软件编码回退。
- 长时共享和尺寸变化的完整回归尚未完成。线路 1（TRTC）的能力探针要求显存输入，仍被拒绝。正式客户端尚未部署。

## 构建

需要 Zig、Make 和 Intel VPL 开发头文件。默认通过 `pkg-config` 查找头文件；也可用 `VPL_INCLUDE_DIR` 指向包含
`mfxvideo.h` 的目录。构建不要求安装 Intel VPL GPU Runtime，也不需要 MinGW 或单独的交叉工具链。

```sh
make -C winemfxhw
```

生成物在 `target/winemfxhw/`：`libmfxhw64.dll`（Windows x64）和 `libwinemfxhw.so`（Linux x86-64、glibc ≥ 2.34）。
两个库应放在一起；DLL 从自身目录加载 `.so`。

## 运行条件

需要支持通过 `NtQueryVirtualMemory` 加载 unixlib 的 Wine/Proton。把可信的 Linux Intel VPL GPU Runtime
`libmfx-gen.so.1.2` 放入宿主或容器的动态库搜索路径，并确保容器能访问 Intel VA-API 驱动与 DRM render 节点。
仅在独立前缀测试；缺少运行库时，MFX 初始化返回 `MFX_ERR_NOT_FOUND`。
