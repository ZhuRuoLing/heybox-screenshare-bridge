#ifndef WINEMFXHW_ABI_H
#define WINEMFXHW_ABI_H

#include <mfxvideo.h>
#include <stddef.h>
#include <stdint.h>

enum winemfxhw_operation {
    WINEMFXHW_INIT,
    WINEMFXHW_CLOSE,
    WINEMFXHW_QUERY_IMPL,
    WINEMFXHW_QUERY_VERSION,
    WINEMFXHW_ENCODE_QUERY,
    WINEMFXHW_ENCODE_QUERY_SURFACES,
    WINEMFXHW_ENCODE_INIT,
    WINEMFXHW_ENCODE_RESET,
    WINEMFXHW_ENCODE_CLOSE,
    WINEMFXHW_ENCODE_GET_PARAMETERS,
    WINEMFXHW_ENCODE_GET_STATS,
    WINEMFXHW_ENCODE_FRAME,
    WINEMFXHW_SYNC,
};

struct winemfxhw_call {
    uint32_t operation;
    int32_t status;
    uint64_t session;
    uint64_t arguments[4];
};

_Static_assert(sizeof(void *) == 8, "winemfxhw requires 64-bit pointers");
_Static_assert(sizeof(struct winemfxhw_call) == 48, "winemfxhw unixcall ABI");
_Static_assert(sizeof(mfxInitParam) == 80 && sizeof(mfxVersion) == 4, "legacy MFX session ABI");
_Static_assert(sizeof(mfxVideoParam) == 208 && offsetof(mfxVideoParam, ExtParam) == 192, "legacy encoder ABI");
_Static_assert(sizeof(mfxExtBuffer) == 8 && offsetof(mfxExtBuffer, BufferSz) == 4, "legacy extension header ABI");
_Static_assert(sizeof(mfxExtCodingOption) == 64 && offsetof(mfxExtCodingOption, Header) == 0, "CDOP ABI");
_Static_assert(sizeof(mfxExtCodingOption2) == 68 && offsetof(mfxExtCodingOption2, Header) == 0, "CDO2 ABI");
_Static_assert(sizeof(mfxExtCodingOption3) == 512 && offsetof(mfxExtCodingOption3, Header) == 0, "CDO3 ABI");
_Static_assert(sizeof(mfxFrameAllocRequest) == 92 && sizeof(mfxEncodeStat) == 88, "legacy encoder output ABI");
_Static_assert(sizeof(mfxFrameSurface1) == 184 && offsetof(mfxFrameSurface1, Data) == 88, "legacy surface ABI");
_Static_assert(offsetof(mfxFrameData, Y) == 48 && offsetof(mfxFrameData, MemId) == 80, "legacy surface data ABI");
_Static_assert(sizeof(mfxBitstream) == 72 && offsetof(mfxBitstream, Data) == 40, "legacy bitstream ABI");
_Static_assert(sizeof(mfxExtAVCEncodedFrameInfo) == 1056 && offsetof(mfxExtAVCEncodedFrameInfo, UsedRefListL0) == 32,
               "ENFI ABI");
_Static_assert(sizeof(mfxEncodeCtrl) == 56 && offsetof(mfxEncodeCtrl, ExtParam) == 40, "legacy encode control ABI");

#endif
