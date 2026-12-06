#define WIN32_LEAN_AND_MEAN
#define NAPI_VERSION 6
#include <windows.h>
#include <node_api.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <wchar.h>

#define NODE_APIS(X) \
    X(napi_throw_error) \
    X(napi_define_properties) \
    X(napi_get_cb_info) \
    X(napi_get_null) \
    X(napi_get_undefined) \
    X(napi_get_value_string_utf8) \
    X(napi_create_string_utf8) \
    X(napi_get_value_bigint_uint64) \
    X(napi_create_bigint_uint64) \
    X(napi_create_object) \
    X(napi_create_function) \
    X(napi_add_finalizer) \
    X(napi_create_uint32) \
    X(napi_set_named_property) \
    X(napi_create_error) \
    X(napi_create_promise) \
    X(napi_resolve_deferred) \
    X(napi_reject_deferred) \
    X(napi_create_async_work) \
    X(napi_queue_async_work) \
    X(napi_cancel_async_work) \
    X(napi_delete_async_work)

#define DECLARE_API(name) static __typeof__(name) *api_##name;
NODE_APIS(DECLARE_API)

enum { CAPTURE_OK = 0, CAPTURE_ALREADY_RUNNING = 3, CAPTURE_CANCELLED = 5 };
enum { PREPARE_PENDING, PREPARE_CANCELLED, PREPARE_FINISHED };

typedef struct {
    uint32_t width;
    uint32_t height;
    uint64_t token;
} prepared_window;

typedef struct {
    int32_t (WINAPI *open)(const wchar_t *, uint32_t);
    int32_t (WINAPI *close)(void);
    int32_t (WINAPI *init)(void);
    uintptr_t (WINAPI *hwnd)(void);
    int32_t (WINAPI *prepare)(uintptr_t, prepared_window *, const _Atomic(uint32_t) *);
    int32_t (WINAPI *release)(uint64_t);
} bridge_api;

static bridge_api bridge;
static INIT_ONCE api_once = INIT_ONCE_STATIC_INIT;
static INIT_ONCE bridge_once = INIT_ONCE_STATIC_INIT;

static BOOL CALLBACK bind_node_api(PINIT_ONCE once, PVOID argument, PVOID *context) {
    HMODULE host = GetModuleHandleW(NULL);
#define BIND_API(name) \
    api_##name = (__typeof__(api_##name))GetProcAddress(host, #name); \
    if (!api_##name) return FALSE;
    NODE_APIS(BIND_API)
#undef BIND_API
    return TRUE;
}

static BOOL CALLBACK load_bridge(PINIT_ONCE once, PVOID argument, PVOID *context) {
    wchar_t path[32768];
    wchar_t nt_path[32768];
    HMODULE addon;
    DWORD flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if (!GetModuleHandleExW(flags, (LPCWSTR)&bridge, &addon)) return FALSE;
    DWORD size = GetModuleFileNameW(addon, path, ARRAYSIZE(path));
    if (size < 4 || size >= ARRAYSIZE(path) || path[1] != L':' || path[2] != L'\\') return FALSE;
    wchar_t *leaf = wcsrchr(path, L'\\') + 1;
    if ((size_t)(leaf - path) + ARRAYSIZE(L"libbridge_linux.so") + 4 > ARRAYSIZE(path)) return FALSE;

    wcscpy(leaf, L"bridge_windows.dll");
    HMODULE previous = GetModuleHandleW(leaf);
    HMODULE module = LoadLibraryExW(path, NULL, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!module) {
        fprintf(stderr, "[bridge] Cannot load sibling bridge_windows.dll (Win32 error %lu)\n", (unsigned long)GetLastError());
        return FALSE;
    }
    const char *load_error;
    if ((previous && previous != module) || GetModuleHandleW(leaf) != module) {
        load_error = "Another bridge_windows.dll is already loaded in this renderer";
        goto failed;
    }

    load_error = "bridge_windows.dll does not provide the picker API";
#define BIND_BRIDGE(field, name) \
    bridge.field = (__typeof__(bridge.field))GetProcAddress(module, name); \
    if (!bridge.field) goto failed;
    BIND_BRIDGE(open, "bridge_open")
    BIND_BRIDGE(close, "bridge_close")
    BIND_BRIDGE(init, "bridge_picker_init")
    BIND_BRIDGE(hwnd, "bridge_picker_hwnd")
    BIND_BRIDGE(prepare, "bridge_picker_prepare_cancellable")
    BIND_BRIDGE(release, "bridge_picker_release")
#undef BIND_BRIDGE

    wcscpy(leaf, L"libbridge_linux.so");
    wcscpy(nt_path, L"\\??\\");
    wcscpy(nt_path + 4, path);
    int32_t status = bridge.open(nt_path, (uint32_t)wcslen(nt_path));
    load_error = "Cannot open sibling libbridge_linux.so; check the Wine build and Unix dependencies";
    if (status != CAPTURE_OK && status != CAPTURE_ALREADY_RUNNING) {
        fprintf(stderr, "[bridge] bridge_open status 0x%08" PRIx32 "\n", (uint32_t)status);
        goto failed;
    }

    load_error = "Cannot create the Wayland share picker window";
    if (bridge.init() != CAPTURE_OK) {
        if (status == CAPTURE_OK) bridge.close();
        goto failed;
    }
    return TRUE;

failed:
    fprintf(stderr, "[bridge] %s\n", load_error);
    FreeLibrary(module);
    return FALSE;
}

static napi_value error(napi_env env, const char *message) {
    api_napi_throw_error(env, NULL, message);
    return NULL;
}

static napi_value target_hwnd(napi_env env, napi_callback_info info) {
    napi_value result;
    uintptr_t hwnd = bridge.hwnd();
    if (!hwnd && api_napi_get_null(env, &result) == napi_ok) return result;
    if (hwnd) {
        char text[21];
        int length = snprintf(text, sizeof(text), "%" PRIuPTR, hwnd);
        if (api_napi_create_string_utf8(env, text, length, &result) == napi_ok) return result;
    }
    return error(env, "Cannot report bridge window handle");
}

typedef struct {
    napi_async_work work;
    napi_deferred deferred;
    uintptr_t hwnd;
    uint64_t release_token;
    prepared_window prepared;
    int32_t status;
    _Atomic(uint32_t) prepare_state;
    _Atomic(unsigned) refs;
} request;

static void drop_request(request *job) {
    if (atomic_fetch_sub(&job->refs, 1) == 1) free(job);
}

static void finalize_cancel(napi_env env, void *data, void *hint) {
    drop_request(data);
}

static napi_value cancel_prepare(napi_env env, napi_callback_info info) {
    void *data;
    napi_value undefined;
    if (api_napi_get_cb_info(env, info, NULL, NULL, NULL, &data) != napi_ok
        || api_napi_get_undefined(env, &undefined) != napi_ok) {
        return error(env, "Cannot cancel Wayland bridge request");
    }
    request *job = data;
    uint32_t expected = PREPARE_PENDING;
    if (atomic_compare_exchange_strong(&job->prepare_state, &expected, PREPARE_CANCELLED)) {
        api_napi_cancel_async_work(env, job->work);
    }
    return undefined;
}

static void execute(napi_env env, void *data) {
    request *job = data;
    if (job->hwnd) {
        if (atomic_load(&job->prepare_state) == PREPARE_PENDING) {
            job->status = bridge.prepare(job->hwnd, &job->prepared, &job->prepare_state);
        }
        uint32_t expected = PREPARE_PENDING;
        if (!atomic_compare_exchange_strong(&job->prepare_state, &expected, PREPARE_FINISHED)) {
            job->status = job->prepared.token ? bridge.release(job->prepared.token) : CAPTURE_OK;
            job->prepared.token = 0;
            if (job->status == CAPTURE_OK) job->status = CAPTURE_CANCELLED;
        }
    } else {
        job->status = bridge.release(job->release_token);
    }
}

static napi_status prepare_result(napi_env env, prepared_window prepared, napi_value *result) {
    napi_value width;
    napi_value height;
    napi_value token;
    if (api_napi_create_object(env, result) != napi_ok
        || api_napi_create_uint32(env, prepared.width, &width) != napi_ok
        || api_napi_create_uint32(env, prepared.height, &height) != napi_ok
        || api_napi_create_bigint_uint64(env, prepared.token, &token) != napi_ok
        || api_napi_set_named_property(env, *result, "width", width) != napi_ok
        || api_napi_set_named_property(env, *result, "height", height) != napi_ok
        || api_napi_set_named_property(env, *result, "token", token) != napi_ok) {
        return napi_generic_failure;
    }
    return napi_ok;
}

static void complete(napi_env env, napi_status completion, void *data) {
    request *job = data;
    atomic_store(&job->prepare_state, PREPARE_FINISHED);
    napi_value result;
    napi_status status = napi_generic_failure;
    if (job->hwnd && (completion == napi_cancelled || (completion == napi_ok && job->status == CAPTURE_CANCELLED))) {
        status = api_napi_get_null(env, &result);
    } else if (completion == napi_ok && job->status == CAPTURE_OK) {
        if (job->hwnd) {
            status = prepare_result(env, job->prepared, &result);
        } else {
            status = api_napi_get_undefined(env, &result);
        }
    }
    if (status != napi_ok || api_napi_resolve_deferred(env, job->deferred, result) != napi_ok) {
        if (job->prepared.token) bridge.release(job->prepared.token);
        char message[112];
        snprintf(message, sizeof(message), "Wayland bridge %s failed (bridge status 0x%08" PRIx32 ", Node-API status %d)",
            job->hwnd ? "prepare" : "release", (uint32_t)job->status, (int)completion);
        napi_value text;
        if (api_napi_create_string_utf8(env, message, NAPI_AUTO_LENGTH, &text) == napi_ok
            && api_napi_create_error(env, NULL, text, &result) == napi_ok) {
            api_napi_reject_deferred(env, job->deferred, result);
        }
    }
    api_napi_delete_async_work(env, job->work);
    drop_request(job);
}

static napi_status prepare_handle(napi_env env, request *job, napi_value promise, napi_value *handle) {
    napi_value cancel;
    if (api_napi_create_object(env, handle) != napi_ok
        || api_napi_create_function(env, "cancel", NAPI_AUTO_LENGTH, cancel_prepare, job, &cancel) != napi_ok
        || api_napi_add_finalizer(env, cancel, job, finalize_cancel, NULL, NULL) != napi_ok) {
        return napi_generic_failure;
    }
    atomic_fetch_add(&job->refs, 1);
    if (api_napi_set_named_property(env, *handle, "promise", promise) != napi_ok) return napi_generic_failure;
    return api_napi_set_named_property(env, *handle, "cancel", cancel);
}

static napi_value queue(napi_env env, uintptr_t hwnd, uint64_t token) {
    request *job = calloc(1, sizeof(*job));
    if (!job) return error(env, "Cannot allocate Wayland bridge request");
    job->hwnd = hwnd;
    job->release_token = token;
    atomic_init(&job->prepare_state, PREPARE_PENDING);
    atomic_init(&job->refs, 1);
    const char *name = hwnd ? "Wayland bridge prepare" : "Wayland bridge release";
    napi_value resource;
    napi_value promise;
    napi_value handle;
    if (api_napi_create_string_utf8(env, name, NAPI_AUTO_LENGTH, &resource) == napi_ok
        && api_napi_create_promise(env, &job->deferred, &promise) == napi_ok
        && (!hwnd || prepare_handle(env, job, promise, &handle) == napi_ok)
        && api_napi_create_async_work(env, NULL, resource, execute, complete, job, &job->work) == napi_ok
        && api_napi_queue_async_work(env, job->work) == napi_ok) {
        return hwnd ? handle : promise;
    }
    if (job->work) api_napi_delete_async_work(env, job->work);
    drop_request(job);
    return error(env, "Cannot queue Wayland bridge request");
}

static napi_value prepare(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argument;
    char text[21];
    size_t length;
    uintptr_t hwnd = 0;
    if (api_napi_get_cb_info(env, info, &argc, &argument, NULL, NULL) != napi_ok || argc != 1
        || api_napi_get_value_string_utf8(env, argument, NULL, 0, &length) != napi_ok
        || length == 0 || length >= sizeof(text)
        || api_napi_get_value_string_utf8(env, argument, text, sizeof(text), &length) != napi_ok) {
        return error(env, "Expected a nonzero decimal HWND string");
    }
    for (size_t index = 0; index < length; ++index) {
        if (text[index] < '0' || text[index] > '9') return error(env, "Invalid decimal HWND");
        unsigned digit = text[index] - '0';
        if (hwnd > (UINTPTR_MAX - digit) / 10) return error(env, "HWND out of range");
        hwnd = hwnd * 10 + digit;
    }
    return hwnd ? queue(env, hwnd, 0) : error(env, "Expected a nonzero HWND");
}

static napi_value release(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argument;
    uint64_t token;
    bool lossless;
    if (api_napi_get_cb_info(env, info, &argc, &argument, NULL, NULL) != napi_ok || argc != 1
        || api_napi_get_value_bigint_uint64(env, argument, &token, &lossless) != napi_ok || !lossless || !token) {
        return error(env, "Expected a Wayland bridge session token");
    }
    return queue(env, 0, token);
}

NAPI_MODULE_INIT() {
    if (!InitOnceExecuteOnce(&api_once, bind_node_api, NULL, NULL)) {
        return api_napi_throw_error ? error(env, "Node-API 6 is unavailable in this process") : NULL;
    }
    if (!InitOnceExecuteOnce(&bridge_once, load_bridge, NULL, NULL)) {
        return error(env, "Wayland bridge initialization failed; see stderr for details");
    }
    const napi_property_descriptor properties[] = {
        { .utf8name = "getTargetHwnd", .method = target_hwnd },
        { .utf8name = "prepare", .method = prepare },
        { .utf8name = "release", .method = release },
    };
    if (api_napi_define_properties(env, exports, ARRAYSIZE(properties), properties) != napi_ok) {
        return error(env, "Cannot export the Wayland bridge API");
    }
    return exports;
}
