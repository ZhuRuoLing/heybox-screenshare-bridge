#![cfg(target_os = "windows")]

#[cfg(target_arch = "x86_64")]
pub mod wine;

#[cfg(target_arch = "x86_64")]
mod capture;

#[cfg(target_arch = "x86_64")]
mod print_window;

#[cfg(target_arch = "x86_64")]
mod user32;

#[cfg(target_arch = "x86_64")]
mod window;

#[cfg(target_arch = "x86_64")]
#[unsafe(no_mangle)]
pub extern "system" fn bridge_wine_available() -> i32 {
    i32::from(wine::WineImports::resolve().is_some())
}
