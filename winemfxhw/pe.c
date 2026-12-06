#include "abi.h"

#include <stdbool.h>
#include <windows.h>
#include <winternl.h>
#include <wchar.h>

enum {
    WINE_LOAD_UNIX_LIB_BY_NAME = 1002,
};

typedef NTSTATUS (WINAPI *query_memory_fn)(HANDLE, const void *, int, void *, SIZE_T, SIZE_T *);
typedef NTSTATUS (WINAPI *unix_call_fn)(uint64_t, uint32_t, void *);

struct wine_unixlib {
    uintptr_t module;
    uint64_t handle;
};

static const wchar_t unixlib_name[] = L"libwinemfxhw.so";
static INIT_ONCE unixlib_once = INIT_ONCE_STATIC_INIT;
static struct wine_unixlib unixlib;
static unix_call_fn wine_unix_call;

static bool unixlib_path(wchar_t *path, DWORD capacity) {
    HMODULE self;
    DWORD flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if (!GetModuleHandleExW(flags, unixlib_name, &self)) {
        return false;
    }
    wcscpy(path, L"\\??\\");
    DWORD length = GetModuleFileNameW(self, path + 4, capacity - 4);
    if (!length || length >= capacity - 4) {
        return false;
    }
    wchar_t *basename = wcsrchr(path + 4, L'\\');
    if (!basename || (size_t)(basename + 1 - path) + ARRAYSIZE(unixlib_name) > capacity) {
        return false;
    }
    wcscpy(basename + 1, unixlib_name);
    return true;
}

static BOOL CALLBACK load_unixlib(PINIT_ONCE once, PVOID parameter, PVOID *context) {
    (void)once;
    (void)parameter;
    (void)context;
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    query_memory_fn query_memory = (query_memory_fn)GetProcAddress(ntdll, "NtQueryVirtualMemory");
    unix_call_fn unix_call = (unix_call_fn)GetProcAddress(ntdll, "__wine_unix_call");
    if (!query_memory || !unix_call) {
        return FALSE;
    }
    wchar_t path[1024];
    if (!unixlib_path(path, ARRAYSIZE(path))) {
        return FALSE;
    }
    USHORT length = (USHORT)(wcslen(path) * sizeof(wchar_t));
    UNICODE_STRING name = {length, length, path};
    NTSTATUS status = query_memory(
        GetCurrentProcess(), &name, WINE_LOAD_UNIX_LIB_BY_NAME, &unixlib, sizeof(unixlib), NULL);
    if (status) {
        return FALSE;
    }
    wine_unix_call = unix_call;
    return TRUE;
}

static mfxStatus dispatch(struct winemfxhw_call *call) {
    if (!InitOnceExecuteOnce(&unixlib_once, load_unixlib, NULL, NULL)) {
        return MFX_ERR_NOT_FOUND;
    }
    call->status = MFX_ERR_UNKNOWN;
    if (wine_unix_call(unixlib.handle, 0, call)) {
        return MFX_ERR_UNKNOWN;
    }
    return call->status;
}

static mfxStatus session_call(mfxSession session, enum winemfxhw_operation operation,
                              uintptr_t first, uintptr_t second, uintptr_t third, uintptr_t fourth) {
    if (!session) {
        return MFX_ERR_INVALID_HANDLE;
    }
    struct winemfxhw_call call = {
        .operation = operation,
        .session = (uintptr_t)session,
        .arguments = {first, second, third, fourth},
    };
    return dispatch(&call);
}

mfxStatus MFX_CDECL MFXInit(mfxIMPL implementation, mfxVersion *version, mfxSession *session) {
    mfxInitParam parameters = {.Implementation = implementation};
    if (version) {
        parameters.Version = *version;
    }
    return MFXInitEx(parameters, session);
}

mfxStatus MFX_CDECL MFXInitEx(mfxInitParam parameters, mfxSession *session) {
    if (!session) {
        return MFX_ERR_NULL_PTR;
    }
    *session = NULL;
    if (parameters.ExternalThreads || parameters.NumExtParam || parameters.GPUCopy) {
        return MFX_ERR_UNSUPPORTED;
    }
    struct winemfxhw_call call = {
        .operation = WINEMFXHW_INIT,
        .arguments = {(mfxU32)parameters.Implementation, parameters.Version.Version},
    };
    mfxStatus status = dispatch(&call);
    if (status >= 0) {
        *session = (mfxSession)(uintptr_t)call.session;
    }
    return status;
}

mfxStatus MFX_CDECL MFXClose(mfxSession session) {
    return session_call(session, WINEMFXHW_CLOSE, 0, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXQueryIMPL(mfxSession session, mfxIMPL *implementation) {
    return session_call(session, WINEMFXHW_QUERY_IMPL, (uintptr_t)implementation, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXQueryVersion(mfxSession session, mfxVersion *version) {
    return session_call(session, WINEMFXHW_QUERY_VERSION, (uintptr_t)version, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_Query(mfxSession session, mfxVideoParam *input, mfxVideoParam *output) {
    return session_call(session, WINEMFXHW_ENCODE_QUERY, (uintptr_t)input, (uintptr_t)output, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_QueryIOSurf(mfxSession session, mfxVideoParam *parameters,
                                             mfxFrameAllocRequest *request) {
    return session_call(session, WINEMFXHW_ENCODE_QUERY_SURFACES, (uintptr_t)parameters, (uintptr_t)request, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_Init(mfxSession session, mfxVideoParam *parameters) {
    return session_call(session, WINEMFXHW_ENCODE_INIT, (uintptr_t)parameters, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_Reset(mfxSession session, mfxVideoParam *parameters) {
    return session_call(session, WINEMFXHW_ENCODE_RESET, (uintptr_t)parameters, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_Close(mfxSession session) {
    return session_call(session, WINEMFXHW_ENCODE_CLOSE, 0, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_GetVideoParam(mfxSession session, mfxVideoParam *parameters) {
    return session_call(session, WINEMFXHW_ENCODE_GET_PARAMETERS, (uintptr_t)parameters, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_GetEncodeStat(mfxSession session, mfxEncodeStat *statistics) {
    return session_call(session, WINEMFXHW_ENCODE_GET_STATS, (uintptr_t)statistics, 0, 0, 0);
}

mfxStatus MFX_CDECL MFXVideoENCODE_EncodeFrameAsync(mfxSession session, mfxEncodeCtrl *control, mfxFrameSurface1 *surface,
                                                  mfxBitstream *bitstream, mfxSyncPoint *sync_point) {
    return session_call(session, WINEMFXHW_ENCODE_FRAME, (uintptr_t)control, (uintptr_t)surface,
                        (uintptr_t)bitstream, (uintptr_t)sync_point);
}

mfxStatus MFX_CDECL MFXVideoCORE_SyncOperation(mfxSession session, mfxSyncPoint sync_point, mfxU32 wait) {
    return session_call(session, WINEMFXHW_SYNC, (uintptr_t)sync_point, wait, 0, 0);
}
