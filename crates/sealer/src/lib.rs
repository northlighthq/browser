//! The TPM helper: seals and unseals the vault's TPM secrets in a process of its own.
//!
//! The browser's single executable runs every browser process, renderers included, so
//! linking tpm2-tss into it would map libtss2-esys, its siblings and OpenSSL's libcrypto
//! into each of them, against the memory goal, and the browser would not start where
//! tpm2-tss is missing. This crate is the only one that links tpm2-tss. The browser runs
//! the vault's TPM method itself (PIN prompt, Argon2id, retries, lockout) and hands each
//! of its four TPM calls to a fresh `sealer` process: one request on standard input,
//! one response on standard output, then the process exits. Nothing persists between
//! calls, in the process or in the TPM.
//!
//! Design constraints:
//! - Every request is hostile until parsed: [`vault::tpm_wire`] reads it strictly, and a
//!   malformed request gets no answer and a non-zero exit status.
//! - The helper never sees the PIN, only the authorization value derived from it; the
//!   TPM's dictionary-attack counter limits guessing whoever runs the helper.
//! - The process is made non-dumpable before it reads anything, so other processes of
//!   the user cannot read the secrets it holds through `ptrace` or `/proc/<pid>/mem`.

#[cfg(target_os = "linux")]
mod esapi;

use std::io::{Read, Write};

#[cfg(target_os = "linux")]
pub use esapi::Esapi;
use vault::tpm_wire::{self, Reply, Request};
use vault::{Tpm2, TpmError};

/// Carries out one request on `tpm`.
pub fn serve(tpm: &mut dyn Tpm2, request: Request) -> Result<Reply, TpmError> {
    match request {
        Request::Seal { auth, secret } => tpm.seal(&auth, &secret).map(Reply::Sealed),
        Request::CheckLoads(sealed) => tpm.check_loads(&sealed).map(|()| Reply::Loads),
        Request::Unseal { sealed, auth } => tpm.unseal(&sealed, &auth).map(Reply::Unsealed),
        Request::Counters => tpm.dictionary_attack().map(Reply::Counters),
    }
}

/// Reads one request from `input`, carries it out on the TPM `open` returns, and writes
/// the response to `output`. The TPM is opened only for a well-formed request.
///
/// # Errors
/// A request that cannot be read or parsed (nothing is written then), or a response
/// that cannot be written.
pub fn run(
    input: &mut dyn Read,
    output: &mut dyn Write,
    open: impl FnOnce() -> Box<dyn Tpm2>,
) -> Result<(), String> {
    let payload =
        tpm_wire::read_frame(input).map_err(|err| format!("cannot read the request: {err}"))?;
    let request = tpm_wire::decode_request(&payload).map_err(|err| err.to_string())?;
    let response = serve(open().as_mut(), request);
    let payload = tpm_wire::encode_response(&response).map_err(|err| err.to_string())?;
    tpm_wire::write_frame(output, &payload)
        .map_err(|err| format!("cannot write the response: {err}"))
}

/// Makes this process non-dumpable: no core dump, and other processes of the user can
/// no longer attach with `ptrace` or read `/proc/<pid>/mem`.
///
/// # Errors
/// The `prctl` error, or a message on platforms other than Linux.
pub fn harden() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::raw::{c_int, c_ulong};
        unsafe extern "C" {
            fn prctl(
                option: c_int,
                arg2: c_ulong,
                arg3: c_ulong,
                arg4: c_ulong,
                arg5: c_ulong,
            ) -> c_int;
        }
        const PR_SET_DUMPABLE: c_int = 4;
        // SAFETY: PR_SET_DUMPABLE takes one integer argument and touches no memory of
        // ours; the unused arguments are zero as the man page asks.
        let result = unsafe { prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) };
        if result != 0 {
            return Err(format!(
                "cannot make the TPM helper non-dumpable: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    Err(format!(
        "the TPM helper is not supported on {}",
        std::env::consts::OS
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::tpm_wire::{Operation, decode_response, encode_request, write_frame};
    use vault::{DictionaryAttack, Sealed, TPM_AUTH_LEN, TPM_SECRET_LEN};
    use zeroize::Zeroizing;

    /// Seals by keeping the secret, as a TPM would, and counts the calls it gets.
    #[derive(Default)]
    struct Fake {
        calls: std::rc::Rc<std::cell::Cell<usize>>,
        secret: Option<[u8; TPM_SECRET_LEN]>,
        auth: Option<[u8; TPM_AUTH_LEN]>,
    }

    impl Tpm2 for Fake {
        fn seal(
            &mut self,
            auth: &[u8; TPM_AUTH_LEN],
            secret: &[u8; TPM_SECRET_LEN],
        ) -> Result<Sealed, TpmError> {
            self.calls.set(self.calls.get() + 1);
            self.secret = Some(*secret);
            self.auth = Some(*auth);
            Ok(Sealed {
                public: vec![1; 10],
                private: vec![2; 20],
            })
        }
        fn check_loads(&mut self, _: &Sealed) -> Result<(), TpmError> {
            self.calls.set(self.calls.get() + 1);
            Err(TpmError::NotThisTpm("integrity".into()))
        }
        fn unseal(
            &mut self,
            _: &Sealed,
            auth: &[u8; TPM_AUTH_LEN],
        ) -> Result<Zeroizing<Vec<u8>>, TpmError> {
            self.calls.set(self.calls.get() + 1);
            if *auth == [7; TPM_AUTH_LEN] {
                Ok(Zeroizing::new(vec![9; TPM_SECRET_LEN]))
            } else {
                Err(TpmError::AuthFail)
            }
        }
        fn dictionary_attack(&mut self) -> Result<DictionaryAttack, TpmError> {
            self.calls.set(self.calls.get() + 1);
            Ok(DictionaryAttack {
                failures: 1,
                max_failures: 32,
                recovery_seconds: 600,
            })
        }
    }

    fn exchange(request: &Request, fake: Fake) -> Result<Vec<u8>, String> {
        let mut input = Vec::new();
        write_frame(&mut input, &encode_request(request).unwrap()).unwrap();
        let mut output = Vec::new();
        run(&mut input.as_slice(), &mut output, move || Box::new(fake))?;
        Ok(output)
    }

    fn reply(operation: Operation, output: &[u8]) -> Result<Reply, TpmError> {
        let payload = tpm_wire::read_frame(&mut &output[..]).unwrap();
        decode_response(operation, &payload).unwrap()
    }

    #[test]
    fn answers_each_request_with_the_tpms_result() {
        let unseal = |auth| Request::Unseal {
            sealed: Sealed {
                public: vec![1; 10],
                private: vec![2; 20],
            },
            auth: Zeroizing::new(auth),
        };
        let out = exchange(&unseal([7; TPM_AUTH_LEN]), Fake::default()).unwrap();
        match reply(Operation::Unseal, &out) {
            Ok(Reply::Unsealed(secret)) => assert_eq!(secret.as_slice(), &[9; TPM_SECRET_LEN]),
            other => panic!("{other:?}"),
        }
        let out = exchange(&unseal([8; TPM_AUTH_LEN]), Fake::default()).unwrap();
        assert!(matches!(
            reply(Operation::Unseal, &out),
            Err(TpmError::AuthFail)
        ));
        let out = exchange(&Request::Counters, Fake::default()).unwrap();
        assert!(matches!(
            reply(Operation::Counters, &out),
            Ok(Reply::Counters(DictionaryAttack {
                failures: 1,
                max_failures: 32,
                ..
            }))
        ));
        let check = Request::CheckLoads(Sealed {
            public: vec![1],
            private: vec![2],
        });
        let out = exchange(&check, Fake::default()).unwrap();
        assert!(matches!(
            reply(Operation::CheckLoads, &out),
            Err(TpmError::NotThisTpm(_))
        ));
    }

    #[test]
    fn a_hostile_request_gets_no_answer_and_never_reaches_the_tpm() {
        let hostile: Vec<Vec<u8>> = vec![
            vec![],
            vec![1, 0, 0],
            vec![0, 0, 0, 0],
            vec![2, 0, 0, 0, 2, 4],
            vec![2, 0, 0, 0, 1, 9],
            vec![3, 0, 0, 0, 1, 4, 0],
            vec![0xff, 0xff, 0xff, 0xff, 1, 4],
            vec![4, 0, 0, 0, 1, 2, 0, 0],
        ];
        for input in hostile {
            let calls = std::rc::Rc::new(std::cell::Cell::new(0));
            let fake = Fake {
                calls: calls.clone(),
                ..Fake::default()
            };
            let mut output = Vec::new();
            let opened = std::cell::Cell::new(false);
            let result = run(&mut input.as_slice(), &mut output, || {
                opened.set(true);
                Box::new(fake)
            });
            assert!(result.is_err(), "{input:?}");
            assert!(output.is_empty(), "{input:?}");
            assert!(!opened.get(), "{input:?}");
            assert_eq!(calls.get(), 0);
        }
    }
}
