//! The vault thread's logic with fake hardware methods and a throwaway directory.

use super::*;
use std::cell::RefCell;
use vault::{Enrollment, Kek, MethodKind, PinKind, Random, SlotContext};

/// A throwaway profile directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "keys-test-{name}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A security key that asks for a touch and derives its key from a fixed device secret;
/// another device secret is another key.
struct FakeKey<'a> {
    asker: &'a mut dyn Prompter,
    device: u8,
}

impl UnlockMethod for FakeKey<'_> {
    fn kind(&self) -> MethodKind {
        MethodKind::FIDO2
    }
    fn enroll(&mut self, _: &SlotContext, _: &mut dyn Random) -> Result<Enrollment, MethodError> {
        self.asker.status(Status::TouchKey);
        Ok(Enrollment {
            params: vec![1],
            kek: Kek::from_bytes(Zeroizing::new([self.device; 32])),
        })
    }
    fn derive(&mut self, _: &SlotContext, _: &[u8]) -> Result<Kek, MethodError> {
        self.asker.status(Status::TouchKey);
        if self.asker.canceled() {
            return Err(MethodError::Canceled);
        }
        Ok(Kek::from_bytes(Zeroizing::new([self.device; 32])))
    }
}

/// A TPM that derives its key from the PIN it asks for.
struct FakeTpm<'a> {
    asker: &'a mut dyn Prompter,
}

impl UnlockMethod for FakeTpm<'_> {
    fn kind(&self) -> MethodKind {
        MethodKind::TPM
    }
    fn enroll(&mut self, _: &SlotContext, _: &mut dyn Random) -> Result<Enrollment, MethodError> {
        let pin = self
            .asker
            .pin(&PinRequest {
                kind: PinKind::NewTpm,
                retries_left: None,
                retry: false,
            })
            .ok_or(MethodError::Canceled)?;
        Ok(Enrollment {
            params: vec![5],
            kek: kek_of(&pin),
        })
    }
    fn derive(&mut self, _: &SlotContext, _: &[u8]) -> Result<Kek, MethodError> {
        let pin = self
            .asker
            .pin(&PinRequest {
                kind: PinKind::Tpm,
                retries_left: Some(31),
                retry: false,
            })
            .ok_or(MethodError::Canceled)?;
        Ok(kek_of(&pin))
    }
}

fn kek_of(pin: &str) -> Kek {
    let mut bytes = Zeroizing::new([0u8; 32]);
    for (i, b) in pin.bytes().enumerate() {
        bytes[i % 32] ^= b;
    }
    Kek::from_bytes(bytes)
}

struct FakeHardware {
    device: u8,
}

impl Hardware for FakeHardware {
    fn security_key<'a>(&self, asker: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a> {
        Box::new(FakeKey {
            asker,
            device: self.device,
        })
    }
    fn tpm<'a>(&self, asker: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a> {
        Box::new(FakeTpm { asker })
    }
}

/// The vault thread's logic, run directly, with its events collected.
struct Harness {
    keys: Keys,
    events: RefCell<Vec<Event>>,
    answers: Sender<(u32, Option<Secret>)>,
    answer_rx: Receiver<(u32, Option<Secret>)>,
    paths: Paths,
    _dir: Scratch,
}

impl Harness {
    fn new(name: &str) -> Harness {
        let dir = Scratch::new(name);
        let paths = Paths::of_profile(&dir.0);
        let store = DirStore::open(&paths.vault).unwrap();
        let keys = Keys::new(
            Vault::new(store, OsRandom),
            paths.clone(),
            Box::new(FakeHardware { device: 7 }),
        );
        let (answers, answer_rx) = mpsc::channel();
        Harness {
            keys,
            events: RefCell::new(Vec::new()),
            answers,
            answer_rx,
            paths,
            _dir: dir,
        }
    }

    fn run(&mut self, job: Job) -> Result<(), Failure> {
        let events = &self.events;
        let before = events.borrow().len();
        let out = |e: Event| events.borrow_mut().push(e);
        self.keys.run(job, &out, &self.answer_rx);
        let events = self.events.borrow();
        events[before..]
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Done { result, .. } => Some(result.clone()),
                _ => None,
            })
            .unwrap_or(Ok(()))
    }

    fn take(&self) -> Vec<Event> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn recovery_code(&self) -> String {
        self.events
            .borrow()
            .iter()
            .find_map(|e| match e {
                Event::RecoveryCode { code, .. } => Some(code.as_str().to_string()),
                _ => None,
            })
            .expect("a recovery code was shown")
    }

    fn passwords(&self) -> KeyringId {
        self.keys.passwords.expect("the Passwords keyring exists")
    }

    fn methods(&mut self, id: KeyringId) -> Vec<(SlotId, Option<Method>)> {
        self.keys.methods_of(id).unwrap()
    }
}

fn secret(text: &str) -> Option<Secret> {
    Some(Secret::new(text.into()))
}

fn create_with_password(h: &mut Harness, password: &str) -> KeyringId {
    h.run(Job::Create {
        op: 1,
        purpose: Purpose::Passwords,
        method: Method::Password,
        secret: secret(password),
    })
    .unwrap();
    h.passwords()
}

#[test]
fn the_passwords_keyring_is_created_recorded_and_unlocked_with_its_password() {
    let mut h = Harness::new("create");
    let id = create_with_password(&mut h, "correct horse");
    let recorded = std::fs::read_to_string(h.paths.logins.join("keyring")).unwrap();
    assert_eq!(recorded, id.to_string());
    // A recovery code was made with it and shown once, and it opens the keyring too.
    let methods: Vec<_> = h.methods(id).into_iter().map(|(_, m)| m).collect();
    assert_eq!(
        methods,
        [Some(Method::Password), Some(Method::RecoveryCode)]
    );
    let code = h.recovery_code();
    // A second Passwords keyring is refused.
    assert!(
        h.run(Job::Create {
            op: 2,
            purpose: Purpose::Passwords,
            method: Method::Password,
            secret: secret("x"),
        })
        .is_err()
    );
    h.run(Job::Lock { keyring: None }).unwrap();
    assert!(!h.keys.unlocked.contains_key(&id));
    // A restarted browser reads the id back.
    let reopened = Keys::new(
        Vault::new(DirStore::open(&h.paths.vault).unwrap(), OsRandom),
        h.paths.clone(),
        Box::new(FakeHardware { device: 7 }),
    );
    assert_eq!(reopened.passwords, Some(id));
    h.run(Job::Unlock {
        op: 3,
        keyring: id,
        method: Method::Password,
        secret: secret("correct horse"),
    })
    .unwrap();
    assert!(h.keys.unlocked.contains_key(&id));
    h.run(Job::Lock { keyring: None }).unwrap();
    h.run(Job::Unlock {
        op: 4,
        keyring: id,
        method: Method::RecoveryCode,
        secret: secret(&code),
    })
    .unwrap();
    assert!(h.keys.unlocked.contains_key(&id));
}

#[test]
fn wrong_passwords_are_throttled_after_the_free_attempts() {
    let mut h = Harness::new("throttle");
    let id = create_with_password(&mut h, "right");
    h.run(Job::Lock { keyring: None }).unwrap();
    let attempt = |h: &mut Harness, text: &str| {
        h.run(Job::Unlock {
            op: 9,
            keyring: id,
            method: Method::Password,
            secret: secret(text),
        })
    };
    assert_eq!(attempt(&mut h, "wrong"), Err(Failure::Wrong { wait: None }));
    assert_eq!(attempt(&mut h, "wrong"), Err(Failure::Wrong { wait: None }));
    match attempt(&mut h, "wrong") {
        Err(Failure::Wrong { wait: Some(wait) }) => assert!(wait <= Duration::from_secs(1)),
        other => panic!("expected a delay, got {other:?}"),
    }
    // Even the right password waits for the delay, so the delay cannot be probed.
    assert!(matches!(
        attempt(&mut h, "right"),
        Err(Failure::Throttled(_))
    ));
    std::thread::sleep(Duration::from_millis(1050));
    assert_eq!(attempt(&mut h, "right"), Ok(()));
}

#[test]
fn a_hardware_first_method_comes_with_a_recovery_code_that_opens_the_keyring() {
    let mut h = Harness::new("hardware");
    h.run(Job::Create {
        op: 1,
        purpose: Purpose::Passwords,
        method: Method::SecurityKey,
        secret: None,
    })
    .unwrap();
    let id = h.passwords();
    let code = h.recovery_code();
    assert_eq!(code.len(), 34, "seven groups of four with hyphens: {code}");
    let methods: Vec<_> = h.methods(id).into_iter().map(|(_, m)| m).collect();
    assert_eq!(
        methods,
        [Some(Method::SecurityKey), Some(Method::RecoveryCode)]
    );
    assert!(h.take().iter().any(|e| matches!(
        e,
        Event::Status {
            status: Status::TouchKey,
            ..
        }
    )));
    h.run(Job::Lock { keyring: None }).unwrap();
    h.run(Job::Unlock {
        op: 2,
        keyring: id,
        method: Method::RecoveryCode,
        secret: secret(&code.to_lowercase()),
    })
    .unwrap();
    // The labels survive a restart of the thread.
    let mut fresh = Keys::new(
        Vault::new(DirStore::open(&h.paths.vault).unwrap(), OsRandom),
        h.paths.clone(),
        Box::new(FakeHardware { device: 7 }),
    );
    fresh.unlocked = std::mem::take(&mut h.keys.unlocked);
    let methods: Vec<_> = fresh
        .methods_of(id)
        .unwrap()
        .into_iter()
        .map(|(_, m)| m)
        .collect();
    assert_eq!(
        methods,
        [Some(Method::SecurityKey), Some(Method::RecoveryCode)]
    );
}

#[test]
fn another_security_key_does_not_unlock() {
    let mut h = Harness::new("other-key");
    h.run(Job::Create {
        op: 1,
        purpose: Purpose::Passwords,
        method: Method::SecurityKey,
        secret: None,
    })
    .unwrap();
    let id = h.passwords();
    h.run(Job::Lock { keyring: None }).unwrap();
    h.keys.hardware = Box::new(FakeHardware { device: 8 });
    let result = h.run(Job::Unlock {
        op: 2,
        keyring: id,
        method: Method::SecurityKey,
        secret: None,
    });
    assert!(matches!(result, Err(Failure::Other(_))), "{result:?}");
    assert!(!h.keys.unlocked.contains_key(&id));
}

#[test]
fn the_tpm_pin_comes_from_the_ui_and_a_cancel_stops_the_request() {
    let mut h = Harness::new("tpm");
    let id = create_with_password(&mut h, "pw");
    h.answers.send((5, secret("2468"))).unwrap();
    h.run(Job::AddMethod {
        op: 5,
        keyring: id,
        method: Method::Tpm,
        secret: None,
    })
    .unwrap();
    assert!(h.take().iter().any(|e| matches!(
        e,
        Event::Pin {
            op: 5,
            request: PinRequest {
                kind: PinKind::NewTpm,
                ..
            }
        }
    )));
    h.run(Job::Lock { keyring: None }).unwrap();
    // A stale answer of another operation is ignored; the right one unlocks.
    h.answers.send((5, secret("0000"))).unwrap();
    h.answers.send((6, secret("2468"))).unwrap();
    h.run(Job::Unlock {
        op: 6,
        keyring: id,
        method: Method::Tpm,
        secret: None,
    })
    .unwrap();
    h.run(Job::Lock { keyring: None }).unwrap();
    h.answers.send((7, None)).unwrap();
    assert_eq!(
        h.run(Job::Unlock {
            op: 7,
            keyring: id,
            method: Method::Tpm,
            secret: None,
        }),
        Err(Failure::Canceled)
    );
}

#[test]
fn the_last_portable_method_stays_and_hardware_methods_can_go() {
    let mut h = Harness::new("remove");
    let id = create_with_password(&mut h, "pw");
    // Without the recovery code it got at creation, the password is its only portable
    // method; with it, the password alone may go.
    let code = h.methods(id)[1].0;
    h.run(Job::RemoveMethod {
        op: 7,
        keyring: id,
        slot: code,
    })
    .unwrap();
    h.run(Job::AddMethod {
        op: 2,
        keyring: id,
        method: Method::SecurityKey,
        secret: None,
    })
    .unwrap();
    let methods = h.methods(id);
    let password = methods[0].0;
    let key = methods[1].0;
    let refused = h.run(Job::RemoveMethod {
        op: 3,
        keyring: id,
        slot: password,
    });
    assert!(matches!(refused, Err(Failure::Other(ref m)) if m.contains("recovery code")));
    h.run(Job::AddMethod {
        op: 4,
        keyring: id,
        method: Method::RecoveryCode,
        secret: None,
    })
    .unwrap();
    h.run(Job::RemoveMethod {
        op: 5,
        keyring: id,
        slot: password,
    })
    .unwrap();
    h.run(Job::RemoveMethod {
        op: 6,
        keyring: id,
        slot: key,
    })
    .unwrap();
    let methods: Vec<_> = h.methods(id).into_iter().map(|(_, m)| m).collect();
    assert_eq!(methods, [Some(Method::RecoveryCode)]);
}

fn store(id: KeyringId) -> StoreRef {
    StoreRef {
        keyring: id,
        scope: Scope::Main,
    }
}

fn origin(url: &str) -> Origin {
    Origin::from_url(url).unwrap()
}

fn usernames(h: &mut Harness, id: KeyringId, site: &str) -> Vec<(LoginId, String)> {
    h.take();
    h.run(Job::Logins {
        op: 20,
        store: store(id),
        job: LoginJob::Usernames {
            origin: origin(site),
        },
    })
    .unwrap();
    h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::Usernames { logins, .. } => Some(logins),
            _ => None,
        })
        .unwrap()
}

fn check(h: &mut Harness, id: KeyringId, site: &str, user: &str, password: &str) -> CheckOutcome {
    h.take();
    h.run(Job::Logins {
        op: 21,
        store: store(id),
        job: LoginJob::Check {
            origin: origin(site),
            username: user.into(),
            password: Secret::new(password.into()),
        },
    })
    .unwrap();
    h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::Check { outcome, .. } => Some(outcome),
            _ => None,
        })
        .unwrap()
}

fn save(h: &mut Harness, id: KeyringId, site: &str, user: &str, password: &str) {
    h.run(Job::Logins {
        op: 22,
        store: store(id),
        job: LoginJob::Save {
            origin: origin(site),
            username: user.into(),
            password: Secret::new(password.into()),
            now: 1000,
        },
    })
    .unwrap();
}

fn password_of(h: &mut Harness, id: KeyringId, login: LoginId) -> String {
    h.take();
    h.run(Job::Logins {
        op: 23,
        store: store(id),
        job: LoginJob::Password {
            id: login,
            filled: Some(2000),
        },
    })
    .unwrap();
    h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::Password { password, .. } => Some(password.as_str().to_string()),
            _ => None,
        })
        .unwrap()
}

/// Every file below the profile, as bytes.
fn profile_bytes(root: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(profile_bytes(&path));
        } else {
            out.extend(std::fs::read(&path).unwrap());
        }
    }
    out
}

#[test]
fn saved_logins_are_offered_per_origin_and_never_stored_in_plain_form() {
    let mut h = Harness::new("logins");
    let id = create_with_password(&mut h, "pw");
    let site = "https://shop.example.test/login";
    assert_eq!(
        check(&mut h, id, site, "alice", "Tr0ub4dor&3-unique"),
        CheckOutcome::Save
    );
    save(&mut h, id, site, "alice", "Tr0ub4dor&3-unique");
    assert_eq!(
        check(&mut h, id, site, "alice", "Tr0ub4dor&3-unique"),
        CheckOutcome::Saved
    );
    assert_eq!(
        check(&mut h, id, site, "alice", "new-password"),
        CheckOutcome::Update
    );
    let found = usernames(&mut h, id, "https://shop.example.test/other");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, "alice");
    assert!(usernames(&mut h, id, "https://example.test/").is_empty());
    assert!(usernames(&mut h, id, "https://shop.example.test:8443/").is_empty());
    assert_eq!(password_of(&mut h, id, found[0].0), "Tr0ub4dor&3-unique");
    // Nothing about the login is readable on disk: not the password, the user name or
    // the site, in UTF-8 or UTF-16.
    let bytes = profile_bytes(h.paths.vault.parent().unwrap());
    for needle in ["Tr0ub4dor&3-unique", "alice", "shop.example.test"] {
        let utf16: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{needle}"
        );
        assert!(
            !bytes.windows(utf16.len()).any(|w| w == utf16.as_slice()),
            "{needle}"
        );
    }
    // Locked: nothing is offered without unlocking.
    h.run(Job::Lock { keyring: None }).unwrap();
    assert_eq!(
        h.run(Job::Logins {
            op: 30,
            store: store(id),
            job: LoginJob::List,
        }),
        Err(Failure::Locked)
    );
}

#[test]
fn never_editing_and_deleting_are_kept() {
    let mut h = Harness::new("edit");
    let id = create_with_password(&mut h, "pw");
    let site = "https://a.test/";
    h.run(Job::Logins {
        op: 1,
        store: store(id),
        job: LoginJob::Never {
            origin: origin(site),
        },
    })
    .unwrap();
    assert_eq!(check(&mut h, id, site, "bob", "x"), CheckOutcome::Never);
    // Saving anyway (the user chose Save) takes the site off the never list.
    save(&mut h, id, site, "bob", "first");
    assert_eq!(check(&mut h, id, site, "carol", "x"), CheckOutcome::Save);
    save(&mut h, id, site, "carol", "second");
    let logins = usernames(&mut h, id, site);
    let bob = logins.iter().find(|(_, u)| u == "bob").unwrap().0;
    let duplicate = h.run(Job::Logins {
        op: 2,
        store: store(id),
        job: LoginJob::Edit {
            id: bob,
            username: "carol".into(),
            password: None,
            note: None,
        },
    });
    assert!(duplicate.is_err());
    h.run(Job::Logins {
        op: 3,
        store: store(id),
        job: LoginJob::Edit {
            id: bob,
            username: "robert".into(),
            password: Some(Secret::new("changed".into())),
            note: Some(Secret::new("security question: blue".into())),
        },
    })
    .unwrap();
    assert_eq!(password_of(&mut h, id, bob), "changed");
    h.run(Job::Logins {
        op: 4,
        store: store(id),
        job: LoginJob::Delete { id: bob },
    })
    .unwrap();
    let left: Vec<String> = usernames(&mut h, id, site)
        .into_iter()
        .map(|(_, u)| u)
        .collect();
    assert_eq!(left, ["carol"]);
}

#[test]
fn rotating_the_keys_keeps_the_logins_and_retires_the_old_password() {
    let mut h = Harness::new("rotate");
    let id = create_with_password(&mut h, "old password");
    save(
        &mut h,
        id,
        "https://a.test/",
        "dana",
        "kept across rotation",
    );
    let file = store::path(&h.paths.logins, id, Scope::Main);
    let before = std::fs::read(&file).unwrap();
    assert!(
        h.run(Job::Rotate {
            op: 2,
            keyring: id,
            password: None,
        })
        .is_err(),
        "a keyring with a password needs a new one"
    );
    h.take();
    h.run(Job::Rotate {
        op: 3,
        keyring: id,
        password: secret("new password"),
    })
    .unwrap();
    let code = h.recovery_code();
    assert_ne!(
        std::fs::read(&file).unwrap(),
        before,
        "the file was re-encrypted"
    );
    h.run(Job::Lock { keyring: None }).unwrap();
    assert!(matches!(
        h.run(Job::Unlock {
            op: 4,
            keyring: id,
            method: Method::Password,
            secret: secret("old password"),
        }),
        Err(Failure::Wrong { .. })
    ));
    h.run(Job::Unlock {
        op: 5,
        keyring: id,
        method: Method::RecoveryCode,
        secret: secret(&code),
    })
    .unwrap();
    let logins = usernames(&mut h, id, "https://a.test/");
    assert_eq!(password_of(&mut h, id, logins[0].0), "kept across rotation");
}

#[test]
fn an_interrupted_rotation_is_finished_or_discarded_at_the_next_load() {
    let mut h = Harness::new("interrupted");
    let id = create_with_password(&mut h, "pw");
    save(&mut h, id, "https://a.test/", "erin", "survives");
    let file = store::path(&h.paths.logins, id, Scope::Main);
    // A crash before the commit: a stale next file beside a current one.
    let mut next = file.clone().into_os_string();
    next.push(".next");
    store::write_private(Path::new(&next), b"garbage from an older key").unwrap();
    h.keys.indexes.clear();
    let logins = usernames(&mut h, id, "https://a.test/");
    assert_eq!(logins.len(), 1);
    assert!(!Path::new(&next).exists(), "the stale file was removed");
    // A crash after the commit: only the next file opens.
    std::fs::rename(&file, &next).unwrap();
    store::write_private(&file, b"old key's file").unwrap();
    h.keys.indexes.clear();
    let logins = usernames(&mut h, id, "https://a.test/");
    assert_eq!(logins.len(), 1);
    assert!(!Path::new(&next).exists());
    assert_eq!(password_of(&mut h, id, logins[0].0), "survives");
}

#[test]
fn verifying_does_not_unlock_and_a_container_keyring_is_its_own() {
    let mut h = Harness::new("verify");
    let passwords = create_with_password(&mut h, "pw");
    h.take();
    h.run(Job::Create {
        op: 2,
        purpose: Purpose::Container,
        method: Method::Password,
        secret: secret("bank only"),
    })
    .unwrap();
    let created = h.take().into_iter().find_map(|e| match e {
        Event::Created {
            keyring,
            purpose: Purpose::Container,
            ..
        } => Some(keyring),
        _ => None,
    });
    let container = created.unwrap();
    assert_ne!(container, passwords);
    assert_eq!(
        h.keys.passwords,
        Some(passwords),
        "the Passwords keyring is unchanged"
    );
    h.run(Job::Lock {
        keyring: Some(container),
    })
    .unwrap();
    assert!(
        h.run(Job::Verify {
            op: 3,
            keyring: container,
            method: Method::Password,
            secret: secret("pw"),
        })
        .is_err(),
        "the Passwords keyring's password does not open the container's"
    );
    h.run(Job::Verify {
        op: 4,
        keyring: container,
        method: Method::Password,
        secret: secret("bank only"),
    })
    .unwrap();
    assert!(
        !h.keys.unlocked.contains_key(&container),
        "verifying does not unlock"
    );
}

#[test]
fn secrets_are_not_printed() {
    let job = Job::Unlock {
        op: 1,
        keyring: KeyringId::from_hex(&"ab".repeat(16)).unwrap(),
        method: Method::Password,
        secret: secret("hunter2"),
    };
    let printed = format!(
        "{job:?} {:?}",
        Event::Password {
            op: 1,
            username: "u".into(),
            password: Secret::new("hunter2".into()),
        }
    );
    assert!(!printed.contains("hunter2"), "{printed}");
}

fn container_keyring(h: &mut Harness, password: &str) -> KeyringId {
    h.take();
    h.run(Job::Create {
        op: 40,
        purpose: Purpose::Container,
        method: Method::Password,
        secret: secret(password),
    })
    .unwrap();
    h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::Created { keyring, .. } => Some(keyring),
            _ => None,
        })
        .unwrap()
}

fn sealed_sample() -> State {
    State {
        cookies: vec![container_state::SavedCookie {
            name: "sid".into(),
            value: Zeroizing::new("cookie-in-the-bank".into()),
            domain: "bank.test".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: 2,
            priority: 1,
            creation: 1,
            last_access: 2,
            expires: None,
        }],
        groups: vec![],
        tabs: vec![container_state::SavedTab {
            url: "https://bank.test/statements".into(),
            title: "Statements".into(),
            pinned: false,
            group: None,
        }],
        active: Some(0),
    }
}

fn seal(h: &mut Harness, keyring: KeyringId, container: ContainerId) -> Result<(), Failure> {
    h.run(Job::SealContainer {
        op: 41,
        keyring,
        container,
        plain: Plain(sealed_sample().encode().unwrap()),
    })
}

fn open_state(
    h: &mut Harness,
    keyring: KeyringId,
    container: ContainerId,
) -> Result<Option<State>, Failure> {
    h.take();
    h.run(Job::OpenContainer {
        op: 42,
        keyring,
        container,
    })?;
    Ok(h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::ContainerState { state, .. } => Some(state),
            _ => None,
        })
        .expect("the state was reported"))
}

#[test]
fn a_containers_state_is_sealed_and_opens_only_for_it() {
    let mut h = Harness::new("state");
    let bank = container_keyring(&mut h, "bank");
    assert_eq!(open_state(&mut h, bank, 3).unwrap(), None, "none yet");
    seal(&mut h, bank, 3).unwrap();
    assert_eq!(open_state(&mut h, bank, 3).unwrap(), Some(sealed_sample()));
    let file = container_state::path(&h.paths.root, bank, 3);
    let bytes = std::fs::read(&file).unwrap();
    for needle in ["cookie-in-the-bank", "bank.test", "Statements"] {
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{needle} in plain form"
        );
    }
    // Another container's file under this container's name is refused, and left alone.
    seal(&mut h, bank, 4).unwrap();
    std::fs::copy(container_state::path(&h.paths.root, bank, 4), &file).unwrap();
    assert!(
        open_state(&mut h, bank, 3).is_err(),
        "another container's state"
    );
    assert!(file.exists(), "a file that does not open is kept");
    // Another keyring's file is refused.
    let other = container_keyring(&mut h, "other");
    seal(&mut h, other, 3).unwrap();
    std::fs::copy(container_state::path(&h.paths.root, other, 3), &file).unwrap();
    assert!(
        open_state(&mut h, bank, 3).is_err(),
        "another keyring's state"
    );
    // Any changed byte is refused.
    seal(&mut h, bank, 3).unwrap();
    let good = std::fs::read(&file).unwrap();
    for at in [0, good.len() / 2, good.len() - 1] {
        let mut bad = good.clone();
        bad[at] ^= 1;
        store::write_private(&file, &bad).unwrap();
        assert!(open_state(&mut h, bank, 3).is_err(), "byte {at} changed");
    }
    store::write_private(&file, &good).unwrap();
    // Locked: nothing is sealed or opened.
    h.run(Job::Lock {
        keyring: Some(bank),
    })
    .unwrap();
    assert_eq!(seal(&mut h, bank, 3), Err(Failure::Locked));
    assert!(matches!(open_state(&mut h, bank, 3), Err(Failure::Locked)));
}

#[test]
fn rotating_a_container_keyring_keeps_its_state() {
    let mut h = Harness::new("state-rotate");
    let bank = container_keyring(&mut h, "bank");
    seal(&mut h, bank, 3).unwrap();
    let file = container_state::path(&h.paths.root, bank, 3);
    let before = std::fs::read(&file).unwrap();
    h.run(Job::Rotate {
        op: 43,
        keyring: bank,
        password: secret("new bank"),
    })
    .unwrap();
    assert_ne!(std::fs::read(&file).unwrap(), before, "re-sealed");
    h.run(Job::Lock { keyring: None }).unwrap();
    h.run(Job::Unlock {
        op: 44,
        keyring: bank,
        method: Method::Password,
        secret: secret("new bank"),
    })
    .unwrap();
    assert_eq!(open_state(&mut h, bank, 3).unwrap(), Some(sealed_sample()));
}

fn site_data_sample() -> SiteData {
    let mut data = SiteData::default();
    let json = br#"{"localStorage":[["token","site-data-in-the-bank"]],"indexedDB":[],"caches":[],"opfs":[]}"#;
    data.insert(
        Origin::parse_canonical("https://bank.test").unwrap(),
        Zeroizing::new(json.to_vec()),
    )
    .unwrap();
    data
}

fn seal_site_data(
    h: &mut Harness,
    keyring: KeyringId,
    container: ContainerId,
) -> Result<(), Failure> {
    h.run(Job::SealSiteData {
        op: 45,
        keyring,
        container,
        plain: Plain(site_data_sample().encode().unwrap()),
    })
}

fn open_site_data(
    h: &mut Harness,
    keyring: KeyringId,
    container: ContainerId,
) -> Result<Option<SiteData>, Failure> {
    h.take();
    h.run(Job::OpenSiteData {
        op: 46,
        keyring,
        container,
    })?;
    Ok(h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::SiteData { data, .. } => Some(data),
            _ => None,
        })
        .expect("the site data was reported"))
}

#[test]
fn a_containers_site_data_is_sealed_apart_and_opens_only_for_it() {
    let mut h = Harness::new("site-data");
    let bank = container_keyring(&mut h, "bank");
    assert_eq!(open_site_data(&mut h, bank, 3).unwrap(), None, "none yet");
    seal_site_data(&mut h, bank, 3).unwrap();
    assert_eq!(
        open_site_data(&mut h, bank, 3).unwrap(),
        Some(site_data_sample())
    );
    let file = container_site_data::path(&h.paths.root, bank, 3);
    let bytes = std::fs::read(&file).unwrap();
    for needle in ["site-data-in-the-bank", "bank.test", "token"] {
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{needle} in plain form"
        );
    }
    // The container's state file is another file, and neither opens as the other.
    seal(&mut h, bank, 3).unwrap();
    let state = container_state::path(&h.paths.root, bank, 3);
    let site = std::fs::read(&file).unwrap();
    std::fs::copy(&state, &file).unwrap();
    assert!(
        open_site_data(&mut h, bank, 3).is_err(),
        "a state file as site data"
    );
    store::write_private(&state, &site).unwrap();
    assert!(
        open_state(&mut h, bank, 3).is_err(),
        "site data as a state file"
    );
    seal(&mut h, bank, 3).unwrap();
    // Another container's or keyring's file is refused, and left alone.
    seal_site_data(&mut h, bank, 4).unwrap();
    std::fs::copy(container_site_data::path(&h.paths.root, bank, 4), &file).unwrap();
    assert!(
        open_site_data(&mut h, bank, 3).is_err(),
        "another container's"
    );
    assert!(file.exists(), "a file that does not open is kept");
    let other = container_keyring(&mut h, "other");
    seal_site_data(&mut h, other, 3).unwrap();
    std::fs::copy(container_site_data::path(&h.paths.root, other, 3), &file).unwrap();
    assert!(
        open_site_data(&mut h, bank, 3).is_err(),
        "another keyring's"
    );
    // Locked: nothing is sealed or opened.
    seal_site_data(&mut h, bank, 3).unwrap();
    h.run(Job::Lock {
        keyring: Some(bank),
    })
    .unwrap();
    assert_eq!(seal_site_data(&mut h, bank, 3), Err(Failure::Locked));
    assert!(matches!(
        open_site_data(&mut h, bank, 3),
        Err(Failure::Locked)
    ));
}

#[test]
fn rotating_a_container_keyring_keeps_its_site_data() {
    let mut h = Harness::new("site-data-rotate");
    let bank = container_keyring(&mut h, "bank");
    seal(&mut h, bank, 3).unwrap();
    seal_site_data(&mut h, bank, 3).unwrap();
    let file = container_site_data::path(&h.paths.root, bank, 3);
    let before = std::fs::read(&file).unwrap();
    h.run(Job::Rotate {
        op: 47,
        keyring: bank,
        password: secret("new bank"),
    })
    .unwrap();
    assert_ne!(std::fs::read(&file).unwrap(), before, "re-sealed");
    h.run(Job::Lock { keyring: None }).unwrap();
    h.run(Job::Unlock {
        op: 48,
        keyring: bank,
        method: Method::Password,
        secret: secret("new bank"),
    })
    .unwrap();
    assert_eq!(
        open_site_data(&mut h, bank, 3).unwrap(),
        Some(site_data_sample())
    );
    assert_eq!(open_state(&mut h, bank, 3).unwrap(), Some(sealed_sample()));
}

#[test]
fn flushing_answers_once_the_jobs_before_it_ran() {
    let mut h = Harness::new("flush");
    let (done, finished) = mpsc::channel();
    h.run(Job::Flush { done }).unwrap();
    assert!(finished.try_recv().is_ok());
}
