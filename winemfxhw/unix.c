#include "abi.h"

#include <stdbool.h>
#include <dlfcn.h>
#include <pthread.h>

#define RUNTIME_FUNCTIONS(BIND) \
    BIND(MFXInitEx) \
    BIND(MFXClose) \
    BIND(MFXQueryIMPL) \
    BIND(MFXQueryVersion) \
    BIND(MFXVideoENCODE_Query) \
    BIND(MFXVideoENCODE_QueryIOSurf) \
    BIND(MFXVideoENCODE_Init) \
    BIND(MFXVideoENCODE_Reset) \
    BIND(MFXVideoENCODE_Close) \
    BIND(MFXVideoENCODE_GetVideoParam) \
    BIND(MFXVideoENCODE_GetEncodeStat) \
    BIND(MFXVideoENCODE_EncodeFrameAsync) \
    BIND(MFXVideoCORE_SyncOperation)

#define DECLARE_FUNCTION(name) __typeof__(name) *name;
static struct {
    RUNTIME_FUNCTIONS(DECLARE_FUNCTION)
} runtime;
#undef DECLARE_FUNCTION

static pthread_once_t runtime_once = PTHREAD_ONCE_INIT;
static bool runtime_available;

static void load_runtime(void) {
    void *library = dlopen("libmfx-gen.so.1.2", RTLD_NOW | RTLD_LOCAL);
    if (!library) {
        return;
    }
#define LOAD_FUNCTION(name)                                      \
    runtime.name = (__typeof__(name) *)dlsym(library, #name);      \
    if (!runtime.name) {                                         \
        dlclose(library);                                        \
        return;                                                  \
    }
    RUNTIME_FUNCTIONS(LOAD_FUNCTION)
#undef LOAD_FUNCTION
    runtime_available = true;
}

static mfxStatus initialize(struct winemfxhw_call *call) {
    mfxU32 requested = (mfxU32)call->arguments[0];
    mfxU32 implementation = requested & 0xff;
    mfxU32 backend = requested & 0xf00;
    if ((requested & ~0xfffu) || (implementation != MFX_IMPL_HARDWARE && implementation != MFX_IMPL_HARDWARE_ANY) ||
        (backend && backend != MFX_IMPL_VIA_ANY && backend != MFX_IMPL_VIA_D3D11)) {
        return MFX_ERR_UNSUPPORTED;
    }
    mfxInitParam parameters = {.Implementation = implementation | MFX_IMPL_VIA_VAAPI};
    parameters.Version.Version = (mfxU32)call->arguments[1];
    if (!parameters.Version.Version) {
        parameters.Version.Major = 1;
    }
    if (parameters.Version.Major != 1) {
        return MFX_ERR_UNSUPPORTED;
    }
    mfxSession session = NULL;
    mfxStatus status = runtime.MFXInitEx(parameters, &session);
    if (status < 0) {
        return status;
    }
    if (!session) {
        return MFX_ERR_UNKNOWN;
    }
    mfxIMPL actual = 0;
    if (status == MFX_WRN_PARTIAL_ACCELERATION || runtime.MFXQueryIMPL(session, &actual) != MFX_ERR_NONE ||
        (actual & 0xf00) != MFX_IMPL_VIA_VAAPI || MFX_IMPL_BASETYPE(actual) == MFX_IMPL_SOFTWARE) {
        runtime.MFXClose(session);
        return MFX_ERR_UNSUPPORTED;
    }
    call->session = (uintptr_t)session;
    return status;
}

static mfxStatus query_implementation(mfxSession session, mfxIMPL *output) {
    if (!output) {
        return MFX_ERR_NULL_PTR;
    }
    mfxIMPL implementation = 0;
    mfxStatus status = runtime.MFXQueryIMPL(session, &implementation);
    if (status == MFX_ERR_NONE) {
        *output = MFX_IMPL_BASETYPE(implementation) | MFX_IMPL_VIA_D3D11;
    }
    return status;
}

static bool coding_options_supported(const mfxVideoParam *parameters) {
    enum { CODING_OPTION = 1, CODING_OPTION2 = 2, CODING_OPTION3 = 4 };
    if (parameters->NumExtParam > 3 || (parameters->NumExtParam && !parameters->ExtParam)) {
        return false;
    }
    unsigned seen = 0;
    for (mfxU16 index = 0; index < parameters->NumExtParam; index++) {
        const mfxExtBuffer *option = parameters->ExtParam[index];
        if (!option) {
            return false;
        }
        unsigned kind;
        size_t size;
        switch (option->BufferId) {
            case MFX_EXTBUFF_CODING_OPTION:
                kind = CODING_OPTION;
                size = sizeof(mfxExtCodingOption);
                break;
            case MFX_EXTBUFF_CODING_OPTION2:
                kind = CODING_OPTION2;
                size = sizeof(mfxExtCodingOption2);
                break;
            case MFX_EXTBUFF_CODING_OPTION3:
                kind = CODING_OPTION3;
                size = sizeof(mfxExtCodingOption3);
                break;
            default:
                return false;
        }
        if ((seen & kind) || option->BufferSz != size) {
            return false;
        }
        seen |= kind;
    }
    return true;
}

static bool encode_parameters_supported(const mfxVideoParam *parameters, bool query) {
    return !parameters->Protected &&
           (parameters->mfx.CodecId == MFX_CODEC_AVC || (query && !parameters->mfx.CodecId)) &&
           (parameters->IOPattern == MFX_IOPATTERN_IN_SYSTEM_MEMORY || (query && !parameters->IOPattern)) &&
           coding_options_supported(parameters);
}

static mfxStatus query_encode(mfxSession session, mfxVideoParam *input, mfxVideoParam *output) {
    if (!output) {
        return MFX_ERR_NULL_PTR;
    }
    if (!encode_parameters_supported(output, true) || (input && !encode_parameters_supported(input, true)) ||
        (!input && !output->mfx.CodecId)) {
        return MFX_ERR_UNSUPPORTED;
    }
    mfxStatus status = runtime.MFXVideoENCODE_Query(session, input, output);
    return status == MFX_WRN_PARTIAL_ACCELERATION ? MFX_ERR_UNSUPPORTED : status;
}

static bool bitstream_options_supported(const mfxBitstream *bitstream) {
    if (!bitstream->NumExtParam) {
        return true;
    }
    if (bitstream->NumExtParam != 1 || !bitstream->ExtParam) {
        return false;
    }
    const mfxExtBuffer *option = bitstream->ExtParam[0];
    return option && option->BufferId == MFX_EXTBUFF_ENCODED_FRAME_INFO && option->BufferSz == sizeof(mfxExtAVCEncodedFrameInfo);
}

static mfxStatus encode_frame(mfxSession session, const uint64_t arguments[4]) {
    mfxEncodeCtrl *control = (mfxEncodeCtrl *)(uintptr_t)arguments[0];
    mfxFrameSurface1 *surface = (mfxFrameSurface1 *)(uintptr_t)arguments[1];
    mfxBitstream *bitstream = (mfxBitstream *)(uintptr_t)arguments[2];
    mfxSyncPoint *sync_point = (mfxSyncPoint *)(uintptr_t)arguments[3];
    if (!bitstream || !sync_point) {
        return MFX_ERR_NULL_PTR;
    }
    *sync_point = NULL;
    if ((control && (control->NumExtParam || control->NumPayload)) || !bitstream_options_supported(bitstream) ||
        bitstream->EncryptedData ||
        (surface && (surface->FrameInterface || surface->Data.MemId || surface->Data.NumExtParam ||
                     surface->Info.FourCC != MFX_FOURCC_NV12 || !surface->Data.Y || !surface->Data.UV))) {
        return MFX_ERR_UNSUPPORTED;
    }
    return runtime.MFXVideoENCODE_EncodeFrameAsync(session, control, surface, bitstream, sync_point);
}

static mfxStatus invoke(struct winemfxhw_call *call) {
    if (call->operation == WINEMFXHW_INIT) {
        return initialize(call);
    }
    mfxSession session = (mfxSession)(uintptr_t)call->session;
    if (!session) {
        return MFX_ERR_INVALID_HANDLE;
    }
    void *first = (void *)(uintptr_t)call->arguments[0];
    void *second = (void *)(uintptr_t)call->arguments[1];
    switch (call->operation) {
        case WINEMFXHW_CLOSE:
            return runtime.MFXClose(session);
        case WINEMFXHW_QUERY_IMPL:
            return query_implementation(session, first);
        case WINEMFXHW_QUERY_VERSION:
            return runtime.MFXQueryVersion(session, first);
        case WINEMFXHW_ENCODE_QUERY:
            return query_encode(session, first, second);
        case WINEMFXHW_ENCODE_QUERY_SURFACES:
        case WINEMFXHW_ENCODE_INIT:
        case WINEMFXHW_ENCODE_RESET: {
            mfxVideoParam *parameters = first;
            if (!parameters) {
                return MFX_ERR_NULL_PTR;
            }
            if (!encode_parameters_supported(parameters, false)) {
                return MFX_ERR_UNSUPPORTED;
            }
            mfxStatus status;
            if (call->operation == WINEMFXHW_ENCODE_QUERY_SURFACES) {
                status = runtime.MFXVideoENCODE_QueryIOSurf(session, parameters, second);
            } else if (call->operation == WINEMFXHW_ENCODE_INIT) {
                status = runtime.MFXVideoENCODE_Init(session, parameters);
                if (status == MFX_WRN_PARTIAL_ACCELERATION) {
                    runtime.MFXVideoENCODE_Close(session);
                }
            } else {
                status = runtime.MFXVideoENCODE_Reset(session, parameters);
            }
            return status == MFX_WRN_PARTIAL_ACCELERATION ? MFX_ERR_UNSUPPORTED : status;
        }
        case WINEMFXHW_ENCODE_CLOSE:
            return runtime.MFXVideoENCODE_Close(session);
        case WINEMFXHW_ENCODE_GET_PARAMETERS: {
            mfxVideoParam *parameters = first;
            if (parameters && !coding_options_supported(parameters)) {
                return MFX_ERR_UNSUPPORTED;
            }
            return runtime.MFXVideoENCODE_GetVideoParam(session, parameters);
        }
        case WINEMFXHW_ENCODE_GET_STATS:
            return runtime.MFXVideoENCODE_GetEncodeStat(session, first);
        case WINEMFXHW_ENCODE_FRAME:
            return encode_frame(session, call->arguments);
        case WINEMFXHW_SYNC:
            return runtime.MFXVideoCORE_SyncOperation(session, first, (mfxU32)call->arguments[1]);
        default:
            return MFX_ERR_UNSUPPORTED;
    }
}

static int32_t dispatch(void *argument) {
    struct winemfxhw_call *call = argument;
    if (!call) {
        return (int32_t)0xc000000d;
    }
    pthread_once(&runtime_once, load_runtime);
    call->status = runtime_available ? invoke(call) : MFX_ERR_NOT_FOUND;
    return 0;
}

int32_t (*const __wine_unix_call_funcs[])(void *) = {dispatch};
