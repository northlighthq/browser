//! The thread that seals sessions and writes their files, so that no CEF thread waits
//! on the disk and the vault's thread, which can wait minutes for a PIN or a touch,
//! never holds a session back.
//!
//! It seals to a public key only (`files::seal`): it never holds a keyring's secret.
//! The key is pinned for the run: read from the key file at the first write, or given
//! by the vault's thread after an unlock ([`Message::Key`], derived from the keyring's
//! master secret). A key file that changes afterwards is not read again, so a key
//! swapped during a run is not used; one swapped while the browser was not running is
//! found at the next unlock, when the vault's thread compares the pinned key with the
//! one it derives ([`pinned`]).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use vault::{InboxKey, KeyringId, OsRandom, Random, Zeroizing};

use super::files;

/// Work for the session's thread.
pub enum Message {
    /// The key derived from the keyring at an unlock (or after its keys were rotated):
    /// pinned from now on; the last session written is sealed again when the key
    /// changed.
    Key(InboxKey),
    /// Seals `plain` (an encoded session) to `keyring`'s key and writes it as this
    /// run's session.
    Write {
        keyring: KeyringId,
        plain: Zeroizing<Vec<u8>>,
    },
    /// Removes this run's session: nothing to keep, or the setting says it is not kept.
    Remove,
    /// Removes the waiting sessions `paths` (restored).
    Discard(Vec<PathBuf>),
    /// Removes every waiting session (the user discarded them).
    DiscardWaiting,
    /// Removes this run's session and every waiting one: the user turned restoring off.
    Forget,
    /// Answers on `done` once every message sent before it was handled.
    Flush(Sender<()>),
}

/// Where the session's thread stands, for the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Status {
    /// Nothing was asked yet.
    #[default]
    Idle,
    /// The session was written sealed.
    Saved,
    /// Nothing is written: no key to seal to yet (the keyring was never unlocked since
    /// this build started keeping sessions), or another reason.
    NotSaved(String),
}

/// The key sessions are sealed to in this run, for the vault's thread to compare with
/// the one it derives at an unlock.
static PINNED: Mutex<Option<InboxKey>> = Mutex::new(None);
static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
static CHANNEL: Mutex<Option<Sender<Message>>> = Mutex::new(None);

/// The key the session's thread sealed to in this run, if it sealed any.
pub fn pinned() -> Option<InboxKey> {
    PINNED.lock().ok().and_then(|p| *p)
}

/// Where the session's thread stands.
pub fn status() -> Status {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

/// The thread's state and logic, apart from the thread so that tests drive it.
pub struct Writer {
    root: PathBuf,
    random: Box<dyn Random + Send>,
    key: Option<InboxKey>,
    /// The last session written, sealed again when the key changes.
    last: Option<(KeyringId, Zeroizing<Vec<u8>>)>,
}

impl Writer {
    pub fn new(root: PathBuf, random: Box<dyn Random + Send>) -> Writer {
        Writer {
            root,
            random,
            key: None,
            last: None,
        }
    }

    /// The key pinned for this run.
    pub fn key(&self) -> Option<InboxKey> {
        self.key
    }

    /// Handles one message; returns the status to report, if it changed what is on disk.
    pub fn handle(&mut self, message: Message) -> Option<Status> {
        match message {
            Message::Key(key) => {
                let changed = self.key != Some(key);
                self.key = Some(key);
                match self.last.take() {
                    Some((keyring, plain)) if changed && keyring == key.keyring() => {
                        Some(self.write(keyring, plain))
                    }
                    last => {
                        self.last = last;
                        None
                    }
                }
            }
            Message::Write { keyring, plain } => Some(self.write(keyring, plain)),
            Message::Remove => {
                self.last = None;
                Some(match files::remove(&files::current_path(&self.root)) {
                    Ok(()) => Status::Idle,
                    Err(e) => Status::NotSaved(format!("cannot remove the session: {e}")),
                })
            }
            Message::Discard(paths) => remove_all(&paths).err(),
            Message::DiscardWaiting => match files::waiting(&self.root) {
                Ok(paths) => remove_all(&paths).err(),
                Err(e) => Some(Status::NotSaved(format!(
                    "cannot list the saved sessions: {e}"
                ))),
            },
            Message::Forget => {
                self.last = None;
                let mut paths = match files::waiting(&self.root) {
                    Ok(paths) => paths,
                    Err(e) => {
                        return Some(Status::NotSaved(format!(
                            "cannot list the saved sessions: {e}"
                        )));
                    }
                };
                paths.push(files::current_path(&self.root));
                Some(remove_all(&paths).err().unwrap_or(Status::Idle))
            }
            Message::Flush(done) => {
                let _ = done.send(());
                None
            }
        }
    }

    fn write(&mut self, keyring: KeyringId, plain: Zeroizing<Vec<u8>>) -> Status {
        let key = match self.key.filter(|k| k.keyring() == keyring) {
            Some(key) => key,
            None => match files::read_key(&files::key_path(&self.root), keyring) {
                Ok(Some(key)) => {
                    self.key = Some(key);
                    key
                }
                Ok(None) => {
                    self.last = Some((keyring, plain));
                    return Status::NotSaved(
                        "the key to seal it to is not there yet: unlock saved passwords once"
                            .into(),
                    );
                }
                Err(e) => {
                    self.last = Some((keyring, plain));
                    return Status::NotSaved(e);
                }
            },
        };
        let result = files::seal(&key, self.random.as_mut(), &plain).and_then(|sealed| {
            files::write(&files::current_path(&self.root), &sealed)
                .map_err(|e| format!("cannot write the session: {e}"))
        });
        self.last = Some((keyring, plain));
        match result {
            Ok(()) => Status::Saved,
            Err(e) => Status::NotSaved(e),
        }
    }
}

/// Removes `paths`; the error names those that could not be removed.
fn remove_all(paths: &[PathBuf]) -> Result<(), Status> {
    let failed: Vec<String> = paths
        .iter()
        .filter_map(|p| {
            files::remove(p)
                .err()
                .map(|e| format!("{}: {e}", p.display()))
        })
        .collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Status::NotSaved(format!(
            "cannot remove saved sessions ({})",
            failed.join("; ")
        )))
    }
}

/// Starts the session's thread for the profile at `root`; `notify` is called (on that
/// thread) when its status changed.
///
/// # Errors
/// The thread cannot start.
pub fn start(root: PathBuf, notify: Box<dyn Fn() + Send>) -> Result<(), String> {
    let (sender, receiver): (Sender<Message>, Receiver<Message>) = mpsc::channel();
    std::thread::Builder::new()
        .name("session".into())
        .spawn(move || {
            let mut writer = Writer::new(root, Box::new(OsRandom));
            while let Ok(message) = receiver.recv() {
                let status = writer.handle(message);
                if let Ok(mut pinned) = PINNED.lock() {
                    *pinned = writer.key();
                }
                if let Some(status) = status
                    && let Ok(mut current) = STATUS.lock()
                    && *current != status
                {
                    if let Status::NotSaved(why) = &status {
                        eprintln!("warning: the open tabs are not saved: {why}");
                    }
                    *current = status;
                    drop(current);
                    notify();
                }
            }
        })
        .map_err(|e| format!("cannot start the session's thread: {e}"))?;
    let mut channel = CHANNEL
        .lock()
        .map_err(|_| "the session's channel is poisoned".to_string())?;
    *channel = Some(sender);
    Ok(())
}

/// Sends `message` to the session's thread.
///
/// # Errors
/// The thread is not running.
pub fn send(message: Message) -> Result<(), String> {
    let channel = CHANNEL
        .lock()
        .map_err(|_| "the session's channel is poisoned".to_string())?;
    channel
        .as_ref()
        .ok_or("the session's thread is not running")?
        .send(message)
        .map_err(|_| "the session's thread has stopped".to_string())
}

/// Waits until every message sent so far was handled, at most `timeout`; at exit, so
/// that the process does not end in the middle of writing. Returns at once when the
/// thread does not run.
///
/// # Errors
/// The thread stopped, or did not finish in time.
pub fn flush(timeout: Duration) -> Result<(), String> {
    let (done, finished) = mpsc::channel();
    {
        let channel = CHANNEL
            .lock()
            .map_err(|_| "the session's channel is poisoned".to_string())?;
        let Some(channel) = channel.as_ref() else {
            return Ok(());
        };
        channel
            .send(Message::Flush(done))
            .map_err(|_| "the session's thread stopped before its last write".to_string())?;
    }
    finished.recv_timeout(timeout).map_err(|_| {
        format!(
            "the open tabs were not saved within {} s; the last ones may be lost",
            timeout.as_secs()
        )
    })
}
