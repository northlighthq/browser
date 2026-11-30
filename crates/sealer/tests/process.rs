//! The real helper executable: it answers one well-formed request and nothing else.
#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers stop at the failing line like the tests that call them"
)]

use std::io::Write;
use std::process::{Command, Stdio};

use vault::tpm_wire::{
    Operation, Request, decode_response, encode_request, read_frame, write_frame,
};

fn run(input: &[u8]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sealer"))
        .env_clear()
        .env("TSS2_LOG", "all+NONE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the helper starts");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input)
        .expect("the helper reads its input");
    child.wait_with_output().expect("the helper exits")
}

#[test]
fn hostile_input_gets_no_answer_and_a_failure_status() {
    for input in [
        &b""[..],
        &[0xff, 0xff, 0xff, 0x7f][..],
        &[2, 0, 0, 0, 9, 9][..],
        &[3, 0, 0, 0, 1, 4, 0][..],
    ] {
        let output = run(input);
        assert!(!output.status.success(), "{input:?}");
        assert!(output.stdout.is_empty(), "{input:?}");
    }
}

#[test]
fn a_well_formed_request_gets_a_well_formed_answer() {
    // Reading the counters changes nothing in a TPM. Without a TPM, or without access to
    // it, the answer is an error that says so; either way it must be well formed.
    let mut input = Vec::new();
    write_frame(&mut input, &encode_request(&Request::Counters).unwrap()).unwrap();
    let output = run(&input);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let payload = read_frame(&mut output.stdout.as_slice()).unwrap();
    let response = decode_response(Operation::Counters, &payload).unwrap();
    eprintln!("this machine's TPM answered: {response:?}");
}
