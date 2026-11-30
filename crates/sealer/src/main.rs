//! The TPM helper process (see the library documentation). The browser starts it from
//! its own directory for each TPM operation; it is not meant to be run by hand.

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    if let Err(message) = sealer::harden() {
        eprintln!("error: {message}");
        return ExitCode::FAILURE;
    }
    let open = || -> Box<dyn vault::Tpm2> { Box::new(sealer::Esapi::kernel()) };
    match sealer::run(
        &mut std::io::stdin().lock(),
        &mut std::io::stdout().lock(),
        open,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!(
        "error: the TPM helper is not supported on {}",
        std::env::consts::OS
    );
    ExitCode::FAILURE
}
