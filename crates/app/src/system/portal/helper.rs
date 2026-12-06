//! The file chooser's helper process: the browser's executable started again with
//! [`super::HELPER_SWITCH`], which holds the D-Bus conversation with the portal for one
//! request and exits.
//!
//! It exists because the browser process is non-dumpable (`guard::deny_ptrace`), which
//! makes its `/proc/<pid>` files belong to root, and xdg-desktop-portal identifies the
//! calling app by opening `/proc/<pid>/root` of the D-Bus sender: it refuses a
//! non-dumpable caller with `AccessDenied` (ADR 0064). `execve` makes a process dumpable
//! again, so this freshly started helper can ask. It holds nothing worth stealing: it
//! gets the request on stdin, reads no file, no profile and no secret, and its
//! environment holds only what the session bus needs (see `super::helper_command`).
//!
//! It runs before CEF and before any of the browser's startup: `main` dispatches to
//! [`run`] when the command line is exactly the executable and the switch.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use super::wire::{self, Ask, Said};
use super::{Kind, Pattern};

/// The portal's bus name and object, and the interfaces used.
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.portal.Request";

/// The `handle_token` of every request. Each request has a connection of its own, so
/// the request's object path (which also holds the connection's unique name) is unique.
const HANDLE_TOKEN: &str = "browser";

/// Longest wait for the portal to accept a request (D-Bus activation of the portal
/// included), not for the user's answer, which has no limit.
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// First version of the file chooser with the `directory` option.
const DIRECTORY_VERSION: u32 = 3;

/// Exit status of a helper that could not do its work; what went wrong was said on
/// stdout where possible.
const FAILURE: u8 = 1;

/// Runs one request: reads it from stdin, asks the portal, writes what happened to
/// stdout (see `wire`) and returns the exit status. Ends the process at once when its
/// stdin closes, which means the browser is gone: the portal then closes the chooser,
/// as it does for any caller that left the bus.
pub fn run() -> u8 {
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let ask = match wire::read_frame(&mut stdin) {
        Ok(Some(frame)) => wire::decode_ask(&frame),
        Ok(None) => Err("the browser sent no request".to_string()),
        Err(e) => Err(e),
    };
    let ask = match ask {
        Ok(ask) => ask,
        Err(e) => {
            let _ = wire::write_frame(&mut stdout, &Said::Failed(format!("the helper: {e}")));
            return FAILURE;
        }
    };
    // The browser sends nothing more and keeps stdin open while it waits.
    let watcher = std::thread::Builder::new()
        .name("browser-gone".into())
        .spawn(move || {
            let _ = std::io::copy(&mut stdin.lock(), &mut std::io::sink());
            std::process::exit(FAILURE.into());
        });
    if let Err(e) = watcher {
        let _ = wire::write_frame(
            &mut stdout,
            &Said::Failed(format!("the helper cannot watch the browser: {e}")),
        );
        return FAILURE;
    }
    let mut accepted = || wire::write_frame(&mut std::io::stdout(), &Said::Accepted);
    let said = zbus::block_on(ask_portal(&ask, &mut accepted));
    match wire::write_frame(&mut stdout, &said) {
        Ok(()) => 0,
        Err(_) => FAILURE,
    }
}

/// Whether a failed call means that there is no portal file chooser to ask.
/// `reading_property`: the call read a property, which GDBus-based portals refuse with
/// `InvalidArgs` ("No such interface") when the file chooser is missing.
fn is_missing(error: &zbus::Error, reading_property: bool) -> bool {
    use zbus::fdo::Error as Fdo;
    match error {
        zbus::Error::FDO(e) => match **e {
            Fdo::ServiceUnknown(_)
            | Fdo::NameHasNoOwner(_)
            | Fdo::UnknownInterface(_)
            | Fdo::UnknownMethod(_)
            | Fdo::UnknownObject(_)
            | Fdo::UnknownProperty(_) => true,
            Fdo::InvalidArgs(_) => reading_property,
            _ => false,
        },
        zbus::Error::InterfaceNotFound => true,
        _ => false,
    }
}

/// The object path of the portal request made with `token` by the connection named
/// `unique_name` (`:1.42` → `.../request/1_42/<token>`), known before the call so the
/// answer can be awaited from the start.
fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/request/{sender}/{token}")
}

/// `path` as the portal's `ay` paths: its bytes and a NUL.
fn nul_terminated(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// Asks the portal's file chooser on the session bus (`DBUS_SESSION_BUS_ADDRESS`, which
/// the browser sets to `--portal-bus` in tests) and waits for the user's answer, calling
/// `accepted` once the portal took the request. A failure of `accepted` (the browser
/// stopped reading) ends the request.
async fn ask_portal(request: &Ask, accepted: &mut impl FnMut() -> Result<(), String>) -> Said {
    use zbus::wire::{OwnedVariant, Variant};

    let connection = zbus::connection::Builder::session()
        .method_timeout(CALL_TIMEOUT)
        .build()
        .await;
    let connection = match connection {
        Ok(c) => c,
        Err(e) => return Said::Unavailable(format!("no session bus: {e}")),
    };

    // An older file chooser would ignore `directory` and let the user pick a file.
    let version = connection
        .call_method(
            Some(PORTAL_NAME),
            PORTAL_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(FILE_CHOOSER, "version"),
        )
        .await
        .and_then(|reply| reply.body().deserialize::<OwnedVariant>())
        .and_then(u32::try_from);
    let version = match version {
        Ok(v) => v,
        Err(e) if is_missing(&e, true) => {
            return Said::Unavailable(format!("no portal file chooser on the bus: {e}"));
        }
        Err(e) => return Said::Failed(format!("cannot ask the portal's file chooser: {e}")),
    };
    if request.kind == Kind::Folder && version < DIRECTORY_VERSION {
        return Said::Failed(format!(
            "the portal's file chooser (version {version}) cannot choose folders; \
             version {DIRECTORY_VERSION} or later is needed"
        ));
    }

    let Some(unique_name) = connection.unique_name().map(|n| n.as_str().to_string()) else {
        return Said::Failed("the session bus gave the browser no name".to_string());
    };
    let expected = request_path(&unique_name, HANDLE_TOKEN);
    // Subscribed before the call: the portal may answer before the call returns.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL_NAME)
        .interface(REQUEST)
        .member("Response")
        .build();
    let stream = match rule {
        Ok(rule) => zbus::MessageStream::for_match_rule(rule, &connection, None).await,
        Err(e) => Err(e),
    };
    let mut stream = match stream {
        Ok(s) => s,
        Err(e) => return Said::Failed(format!("cannot wait for the file chooser: {e}")),
    };

    let mut options: HashMap<&str, Variant<'_>> = HashMap::new();
    options.insert("handle_token", Variant::from(HANDLE_TOKEN));
    options.insert("modal", Variant::from(true));
    if !request.filters.is_empty() {
        let filters: Vec<(String, Vec<(u32, String)>)> = request
            .filters
            .iter()
            .map(|f| {
                let patterns = f
                    .patterns
                    .iter()
                    .map(|p| match p {
                        Pattern::Glob(g) => (0, g.clone()),
                        Pattern::Mime(m) => (1, m.clone()),
                    })
                    .collect();
                (f.name.clone(), patterns)
            })
            .collect();
        options.insert("filters", Variant::from(filters));
    }
    if let Some(folder) = &request.current_folder {
        options.insert(
            "current_folder",
            Variant::from(nul_terminated(Path::new(folder))),
        );
    }
    let method = match request.kind {
        Kind::Save => {
            if let Some(name) = &request.current_name {
                options.insert("current_name", Variant::from(name.as_str()));
            }
            "SaveFile"
        }
        Kind::Open => "OpenFile",
        Kind::OpenMultiple => {
            options.insert("multiple", Variant::from(true));
            "OpenFile"
        }
        Kind::Folder => {
            options.insert("directory", Variant::from(true));
            "OpenFile"
        }
    };
    // The window the chooser is placed above, as the browser named it (`x11:<id>`, or
    // empty where it cannot name one: Wayland).
    let handle = connection
        .call_method(
            Some(PORTAL_NAME),
            PORTAL_PATH,
            Some(FILE_CHOOSER),
            method,
            &(
                request.parent_window.as_str(),
                request.title.as_str(),
                options,
            ),
        )
        .await
        .and_then(|reply| reply.body().deserialize::<zbus::wire::OwnedObjectPath>());
    let handle = match handle {
        Ok(h) => h.as_str().to_string(),
        Err(e) if is_missing(&e, false) => {
            return Said::Unavailable(format!("no portal file chooser on the bus: {e}"));
        }
        Err(e) => return Said::Failed(format!("the portal's file chooser failed: {e}")),
    };
    if let Err(e) = accepted() {
        return Said::Failed(e);
    }
    // Portals before version 0.9 chose the path themselves; the answer comes there.
    if handle != expected {
        eprintln!("warning: the portal answers file chooser requests at an unexpected path");
    }

    loop {
        let next = std::future::poll_fn(|cx| {
            use zbus::export::futures_core::Stream;
            std::pin::Pin::new(&mut stream).poll_next(cx)
        })
        .await;
        let message = match next {
            Some(Ok(m)) => m,
            Some(Err(e)) => {
                return Said::Failed(format!("cannot read the file chooser's answer: {e}"));
            }
            None => {
                return Said::Failed(
                    "the session bus closed before the file chooser answered".to_string(),
                );
            }
        };
        if message.header().path().map(|p| p.as_str()) != Some(handle.as_str()) {
            continue;
        }
        let body = message
            .body()
            .deserialize::<(u32, HashMap<String, OwnedVariant>)>();
        let (response, mut results) = match body {
            Ok(b) => b,
            Err(e) => {
                return Said::Failed(format!("the file chooser's answer is malformed: {e}"));
            }
        };
        let uris = match results.remove("uris").map(Vec::<String>::try_from) {
            None => Vec::new(),
            Some(Ok(uris)) => uris,
            Some(Err(e)) => {
                return Said::Failed(format!("the file chooser's answer is malformed: {e}"));
            }
        };
        return Said::Answer { response, uris };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_path_follows_the_unique_name() {
        assert_eq!(
            request_path(":1.42", "browser"),
            "/org/freedesktop/portal/desktop/request/1_42/browser"
        );
    }

    #[test]
    fn folders_are_sent_nul_terminated() {
        assert_eq!(
            nul_terminated(Path::new("/tmp/ü")),
            b"/tmp/\xc3\xbc\0".to_vec()
        );
    }
}
