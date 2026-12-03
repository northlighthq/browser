//! The JavaScript plugin host process: the same host as `plugin-host` (see the library
//! documentation) with QuickJS-ng in place of wasmi, one process per JavaScript plugin
//! (`docs/plugins/process-model.md`, section 4). The browser starts it with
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
        name: host::js::NAME,
        version: host::js::VERSION,
        profile: host::sandbox::Profile::JavaScript,
        new: host::js::Js::new,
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
