#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod smoke;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    match smoke::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Bridge smoke test failed: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    eprintln!("Build bridge-smoke for Windows x86-64.");
    ExitCode::FAILURE
}
