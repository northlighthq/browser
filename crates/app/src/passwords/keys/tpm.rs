//! The browser's side of the TPM helper: the vault's [`Tpm2`] calls, each carried out by
//! a fresh `sealer` process (see `crates/sealer`).
//!
//! The helper is found next to the browser's own executable, never through `PATH`,
//! started only when a TPM operation is needed, with an empty environment (so nothing
//! the user's environment says, such as `LD_PRELOAD` or a TCTI override, reaches it)
//! and tpm2-tss's own logging off. Its answer is parsed as hostile input. A helper that
//! does not answer within [`ANSWER_TIMEOUT`] is killed and the operation fails.

// Off Linux no helper is started (see `backend`); the helper code still compiles there.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use vault::tpm_wire::{self, Operation, Reply, Request};
use vault::{DictionaryAttack, Sealed, TPM_AUTH_LEN, TPM_SECRET_LEN, Tpm2, TpmError, Zeroizing};

/// File name of the helper, in the browser executable's directory.
pub const HELPER_NAME: &str = if cfg!(windows) {
    "sealer.exe"
} else {
    "sealer"
};

/// Longest wait for the helper's answer. A TPM command takes well under a second; the
/// TPM may be busy with another program's commands for a while.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// The helper next to the browser's executable.
pub struct Helper {
    path: PathBuf,
}

impl Helper {
    /// Finds the helper beside the running executable.
    ///
    /// # Errors
    /// The executable's location is unknown, or no helper is installed beside it.
    pub fn locate() -> Result<Helper, TpmError> {
        let exe = std::env::current_exe().map_err(|e| {
            TpmError::Unavailable(format!("cannot find the browser's executable: {e}"))
        })?;
        let path = exe
            .parent()
            .map(|dir| dir.join(HELPER_NAME))
            .ok_or_else(|| {
                TpmError::Unavailable("the browser's executable has no directory".into())
            })?;
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => Ok(Helper { path }),
            _ => Err(TpmError::Unavailable(format!(
                "the TPM helper is not installed next to the browser ({} is missing)",
                path.display()
            ))),
        }
    }

    fn call(&mut self, request: Request) -> Result<Reply, TpmError> {
        let operation = request.operation();
        let payload =
            tpm_wire::encode_request(&request).map_err(|e| TpmError::Failed(e.to_string()))?;
        drop(request);
        let mut child = Command::new(&self.path)
            .env_clear()
            .env("TSS2_LOG", "all+NONE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| TpmError::Failed(format!("cannot start the TPM helper: {e}")))?;
        let result = exchange(&mut child, operation, &payload);
        // Always reaped, also after a failure.
        let status = child.wait();
        let reply = result?;
        match status {
            Ok(status) if status.success() => reply,
            Ok(status) => Err(TpmError::Failed(format!(
                "the TPM helper failed ({status})"
            ))),
            Err(e) => Err(TpmError::Failed(format!(
                "cannot wait for the TPM helper: {e}"
            ))),
        }
    }
}

/// Writes the request and reads the answer, killing the helper if it takes too long.
fn exchange(
    child: &mut Child,
    operation: Operation,
    payload: &[u8],
) -> Result<Result<Reply, TpmError>, TpmError> {
    let helper_failed = |e: std::io::Error| TpmError::Failed(format!("the TPM helper failed: {e}"));
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| TpmError::Failed("no pipe to the TPM helper".into()))?;
    tpm_wire::write_frame(&mut stdin, payload).map_err(helper_failed)?;
    drop(stdin);
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| TpmError::Failed("no pipe from the TPM helper".into()))?;
    let mut stderr = child.stderr.take();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::Builder::new()
        .name("tpm-helper".into())
        .spawn(move || {
            let frame = tpm_wire::read_frame(&mut stdout);
            // Drain stderr so the helper never blocks on a full pipe; its text is not
            // shown (tpm2-tss may name devices), only that it failed.
            if let Some(err) = stderr.as_mut() {
                let mut sink = Vec::new();
                let _ = err.take(64 * 1024).read_to_end(&mut sink);
            }
            let _ = tx.send(frame);
        })
        .map_err(|e| TpmError::Failed(format!("cannot read from the TPM helper: {e}")))?;
    let frame = match rx.recv_timeout(ANSWER_TIMEOUT) {
        Ok(frame) => frame,
        Err(_) => {
            let _ = child.kill();
            let _ = reader.join();
            return Err(TpmError::Failed(format!(
                "the TPM helper did not answer within {} s",
                ANSWER_TIMEOUT.as_secs()
            )));
        }
    };
    let _ = reader.join();
    let frame = frame.map_err(helper_failed)?;
    tpm_wire::decode_response(operation, &frame).map_err(|e| TpmError::Failed(e.to_string()))
}

fn unexpected() -> TpmError {
    TpmError::Failed("the TPM helper answered another question".into())
}

impl Tpm2 for Helper {
    fn seal(
        &mut self,
        auth: &[u8; TPM_AUTH_LEN],
        secret: &[u8; TPM_SECRET_LEN],
    ) -> Result<Sealed, TpmError> {
        match self.call(Request::Seal {
            auth: Zeroizing::new(*auth),
            secret: Zeroizing::new(*secret),
        })? {
            Reply::Sealed(sealed) => Ok(sealed),
            _ => Err(unexpected()),
        }
    }

    fn check_loads(&mut self, sealed: &Sealed) -> Result<(), TpmError> {
        match self.call(Request::CheckLoads(sealed.clone()))? {
            Reply::Loads => Ok(()),
            _ => Err(unexpected()),
        }
    }

    fn unseal(
        &mut self,
        sealed: &Sealed,
        auth: &[u8; TPM_AUTH_LEN],
    ) -> Result<Zeroizing<Vec<u8>>, TpmError> {
        match self.call(Request::Unseal {
            sealed: sealed.clone(),
            auth: Zeroizing::new(*auth),
        })? {
            Reply::Unsealed(secret) => Ok(secret),
            _ => Err(unexpected()),
        }
    }

    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
        match self.call(Request::Counters)? {
            Reply::Counters(counters) => Ok(counters),
            _ => Err(unexpected()),
        }
    }
}

/// Stands in for the helper when it cannot be found: every call reports why.
pub struct Missing(pub TpmError);

impl Tpm2 for Missing {
    fn seal(
        &mut self,
        _: &[u8; TPM_AUTH_LEN],
        _: &[u8; TPM_SECRET_LEN],
    ) -> Result<Sealed, TpmError> {
        Err(self.0.clone())
    }
    fn check_loads(&mut self, _: &Sealed) -> Result<(), TpmError> {
        Err(self.0.clone())
    }
    fn unseal(
        &mut self,
        _: &Sealed,
        _: &[u8; TPM_AUTH_LEN],
    ) -> Result<Zeroizing<Vec<u8>>, TpmError> {
        Err(self.0.clone())
    }
    fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
        Err(self.0.clone())
    }
}

/// The TPM backend to use: the helper, or why there is none.
#[cfg(target_os = "linux")]
pub fn backend() -> Box<dyn Tpm2> {
    match Helper::locate() {
        Ok(helper) => Box::new(helper),
        Err(err) => Box::new(Missing(err)),
    }
}

/// The helper reaches the TPM through tpm2-tss and the kernel's resource manager, which
/// only Linux has; Windows would need TBS or the Platform Crypto Provider instead. No
/// helper is started there, and every TPM operation says so.
#[cfg(not(target_os = "linux"))]
pub fn backend() -> Box<dyn Tpm2> {
    Box::new(Missing(TpmError::Unavailable(format!(
        "the TPM unlock method is not supported on {} yet; use a password or a recovery code",
        std::env::consts::OS
    ))))
}
