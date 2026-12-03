//! The plugin host process (see the library documentation). The browser starts it with
//! `--ipc-fd=3 --protocol=<n>`; it is not meant to be run by hand.

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    let args = match host::args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let engine = host::Engine {
        name: host::wasm::NAME,
        version: host::wasm::VERSION,
        profile: host::sandbox::Profile::Wasm,
        new: host::wasm::Wasm::new,
    };
    match host::run(args, engine) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// No sandbox has been designed for other platforms, so plugin logic does not run there
/// (`docs/plugins/process-model.md`, section 3).
#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!(
        "error: plugin logic is not supported on {}",
        std::env::consts::OS
    );
    ExitCode::FAILURE
}
