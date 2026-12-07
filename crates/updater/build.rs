//! Records the release channel the updater follows (ADR 0077): `NYZURI_CHANNEL`,
//! `stable` when it is not set, handed to the code as `NYZURI_BUILD_CHANNEL`
//! (`source::CHANNEL_NAME`). The same variable chooses the browser's channel, so one
//! build of both follows one channel. Any value that is not a channel's name fails the
//! build rather than build an updater that follows a channel nobody chose.

fn main() {
    println!("cargo::rerun-if-env-changed=NYZURI_CHANNEL");
    let name = match std::env::var("NYZURI_CHANNEL") {
        Ok(name) => name,
        Err(std::env::VarError::NotPresent) => "stable".to_string(),
        Err(std::env::VarError::NotUnicode(_)) => fail("NYZURI_CHANNEL is not valid UTF-8"),
    };
    if package::releases::Channel::from_name(&name).is_none() {
        fail(&format!(
            "NYZURI_CHANNEL is {name:?}, not one of {}; leave it unset for stable",
            package::releases::CHANNELS.map(|c| c.name()).join(", ")
        ));
    }
    println!("cargo::rustc-env=NYZURI_BUILD_CHANNEL={name}");
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}
