use core::ffi::c_void;
use core::mem::{size_of, transmute};
use core::ptr::{from_ref, null_mut, without_provenance_mut};

use bridge_common::{CaptureCall, CaptureStatus};
use windows_sys::Win32::Foundation::{
    FARPROC, HANDLE, NTSTATUS, STATUS_INVALID_PARAMETER, UNICODE_STRING,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

pub type UnixlibHandle = u64;
const MEMORY_WINE_LOAD_UNIX_LIB_BY_NAME: i32 = 1002;
const MEMORY_WINE_UNLOAD_UNIX_LIB: i32 = 1004;
const CURRENT_PROCESS: HANDLE = without_provenance_mut(usize::MAX);

pub type WineUnixCall = unsafe extern "system" fn(UnixlibHandle, u32, *mut c_void) -> NTSTATUS;
pub type NtQueryVirtualMemory = unsafe extern "system" fn(
    process: HANDLE,
    address: *const c_void,
    info_class: i32,
    output: *mut c_void,
    output_len: usize,
    return_len: *mut usize,
) -> NTSTATUS;

pub struct WineImports {
    pub unix_call: WineUnixCall,
    pub query_virtual_memory: NtQueryVirtualMemory,
}

#[repr(C)]
struct UnixlibModule {
    module: u64,
    handle: UnixlibHandle,
}

pub(crate) struct Unixlib {
    imports: WineImports,
    module: UnixlibModule,
}

impl WineImports {
    pub fn resolve() -> Option<Self> {
        let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
        if ntdll.is_null() {
            return None;
        }

        let unix_call = unsafe { GetProcAddress(ntdll, c"__wine_unix_call".as_ptr().cast()) };
        let query_virtual_memory =
            unsafe { GetProcAddress(ntdll, c"NtQueryVirtualMemory".as_ptr().cast()) };
        Some(Self {
            unix_call: unsafe { transmute::<FARPROC, Option<WineUnixCall>>(unix_call) }?,
            query_virtual_memory: unsafe {
                transmute::<FARPROC, Option<NtQueryVirtualMemory>>(query_virtual_memory)
            }?,
        })
    }
}

impl Unixlib {
    pub(crate) fn load(imports: WineImports, path: &[u16]) -> Result<Self, NTSTATUS> {
        let length = u16::try_from(size_of_val(path)).map_err(|_| STATUS_INVALID_PARAMETER)?;
        let name = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: path.as_ptr().cast_mut(),
        };
        let mut module = UnixlibModule {
            module: 0,
            handle: 0,
        };
        let status = unsafe {
            (imports.query_virtual_memory)(
                CURRENT_PROCESS,
                from_ref(&name).cast(),
                MEMORY_WINE_LOAD_UNIX_LIB_BY_NAME,
                (&raw mut module).cast(),
                size_of::<UnixlibModule>(),
                null_mut(),
            )
        };
        if status != 0 {
            return Err(status);
        }
        Ok(Self { imports, module })
    }

    pub(crate) unsafe fn call(&self, code: u32, destination: *mut u8, capacity: u32) -> i32 {
        let mut args = CaptureCall {
            destination,
            capacity,
            status: CaptureStatus::PipelineError as i32,
        };
        let status = unsafe { self.dispatch(code, &mut args) };
        if status == 0 { args.status } else { status }
    }

    pub(crate) unsafe fn dispatch<T>(&self, code: u32, args: &mut T) -> NTSTATUS {
        unsafe { (self.imports.unix_call)(self.module.handle, code, (args as *mut T).cast()) }
    }

    pub(crate) fn unload(&self) -> NTSTATUS {
        unsafe {
            (self.imports.query_virtual_memory)(
                CURRENT_PROCESS,
                from_ref(&self.module.module).cast(),
                MEMORY_WINE_UNLOAD_UNIX_LIB,
                null_mut(),
                0,
                null_mut(),
            )
        }
    }
}
