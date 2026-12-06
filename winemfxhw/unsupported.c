#include <mfxdefs.h>

#if !defined(_WIN64) || (!defined(_M_X64) && !defined(__x86_64__))
#error The shared Media SDK stub requires the Windows x64 ABI.
#endif

mfxStatus MFX_CDECL winemfxhw_unsupported(void) {
    return MFX_ERR_UNSUPPORTED;
}
