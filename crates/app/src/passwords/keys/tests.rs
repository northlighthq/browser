//! The vault thread's logic with fake hardware methods and a throwaway directory.

use super::*;
use crate::passwords::logins::tags::Tags as TagsFile;
use std::cell::RefCell;
use vault::{Enrollment, Kek, MethodKind, PinKind, Random, SlotContext};

/// A throwaway profile directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "keys-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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
fn a_pin_request_canceled_from_another_thread_frees_the_thread_for_the_lock_behind_it() {
    let mut h = Harness::new("pin-cancel");
    let id = create_with_password(&mut h, "pw");
    h.answers.send((5, secret("2468"))).unwrap();
    h.run(Job::AddMethod {
        op: 5,
        keyring: id,
        method: Method::Tpm,
        secret: None,
    })
    .unwrap();
    // A PIN request has no time limit: it ends with an answer or a cancel, which the UI
    // thread sends when the card asking for the PIN goes (its window closed). The vault's
    // thread runs one job at a time, so the lock behind it runs only then.
    const OP: u32 = 0x5eed_0001;
    let canceler = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(200));
        cancel(OP);
    });
    assert_eq!(
        h.run(Job::Verify {
            op: OP,
            keyring: id,
            method: Method::Tpm,
            secret: None,
        }),
        Err(Failure::Canceled)
    );
    canceler.join().unwrap();
    assert!(
        h.take()
            .iter()
            .any(|e| matches!(e, Event::Pin { op: OP, .. }))
    );
    h.run(Job::Lock { keyring: None }).unwrap();
    assert!(
        !h.keys.unlocked.contains_key(&id),
        "the keyring stayed unlocked"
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

fn reused(
    h: &mut Harness,
    id: KeyringId,
    typed: &str,
    whole: bool,
) -> Result<Vec<String>, Failure> {
    h.take();
    h.run(Job::Logins {
        op: 23,
        store: store(id),
        job: LoginJob::Reused {
            typed: Secret::new(typed.into()),
            whole,
        },
    })?;
    Ok(h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::Reused { sites, .. } => Some(sites),
            _ => None,
        })
        .unwrap())
}

#[test]
fn a_typed_password_names_only_the_sites_that_saved_it_and_never_while_locked() {
    let mut h = Harness::new("reused");
    let id = create_with_password(&mut h, "pw");
    save(
        &mut h,
        id,
        "https://login.bank.test/",
        "alice",
        "Bank-pass-1",
    );
    save(
        &mut h,
        id,
        "https://www.bank.test/",
        "alice2",
        "Bank-pass-1",
    );
    save(&mut h, id, "https://mail.test/", "alice", "Mail-pass-22");
    // Two origins of one site are one site; the answer holds sites, never a password.
    assert_eq!(
        reused(&mut h, id, "hello Bank-pass-1", false).unwrap(),
        ["bank.test"]
    );
    assert!(
        reused(&mut h, id, "hello Bank-pass-1", true)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reused(&mut h, id, "Mail-pass-22", true).unwrap(),
        ["mail.test"]
    );
    assert!(
        reused(&mut h, id, "nothing saved here", false)
            .unwrap()
            .is_empty()
    );
    h.run(Job::Lock { keyring: None }).unwrap();
    assert_eq!(
        reused(&mut h, id, "Bank-pass-1", false),
        Err(Failure::Locked)
    );
}

#[test]
fn the_origins_the_scam_checks_keep_hold_no_user_names() {
    let mut h = Harness::new("origins");
    let id = create_with_password(&mut h, "pw");
    save(
        &mut h,
        id,
        "https://bank.test/",
        "alice.unique@mail.test",
        "Bank-pass-1",
    );
    save(
        &mut h,
        id,
        "https://bank.test/",
        "bob-second-user",
        "Bank-pass-2",
    );
    save(
        &mut h,
        id,
        "https://mail.test/",
        "carol-third-user",
        "Mail-pass-3",
    );
    h.take();
    h.run(Job::Logins {
        op: 24,
        store: store(id),
        job: LoginJob::Origins,
    })
    .unwrap();
    let events = h.take();
    let origins = events
        .iter()
        .find_map(|e| match e {
            Event::Origins { origins, .. } => Some(origins.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        origins,
        [
            origin("https://bank.test/"),
            origin("https://bank.test/"),
            origin("https://mail.test/")
        ]
    );
    // Nothing the job reports names a user or a password.
    let reported = format!("{events:?}");
    for secret in [
        "alice.unique",
        "bob-second-user",
        "carol-third-user",
        "Bank-pass",
        "Mail-pass",
    ] {
        assert!(!reported.contains(secret), "{secret} in {reported}");
    }
    h.run(Job::Lock { keyring: None }).unwrap();
    assert_eq!(
        h.run(Job::Logins {
            op: 25,
            store: store(id),
            job: LoginJob::Origins,
        }),
        Err(Failure::Locked)
    );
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
            origin: None,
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

#[test]
fn holding_waits_for_the_release_after_saying_it_holds() {
    let mut h = Harness::new("hold");
    let (held, holding) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let releaser = std::thread::spawn(move || {
        holding.recv().unwrap();
        // The vault's thread waits here until the holder is done.
        std::thread::sleep(Duration::from_millis(100));
        release.send(()).unwrap();
    });
    let started = std::time::Instant::now();
    h.run(Job::Hold {
        held,
        release: released,
    })
    .unwrap();
    releaser.join().unwrap();
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(100), "{waited:?}");
    assert!(waited < HOLD_LIMIT, "{waited:?}");
    // A holder that is gone releases at once.
    let (held, _holding) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    drop(release);
    let started = std::time::Instant::now();
    h.run(Job::Hold {
        held,
        release: released,
    })
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
}

// ---------------------------------------------------------------------------------
// Saving while locked, the review list, the options and user-name hints
// ---------------------------------------------------------------------------------

/// A browser started again on the same profile: nothing kept in memory.
fn restart(h: &mut Harness) {
    h.keys = Keys::new(
        Vault::new(DirStore::open(&h.paths.vault).unwrap(), OsRandom),
        h.paths.clone(),
        Box::new(FakeHardware { device: 7 }),
    );
}

fn unlock(h: &mut Harness, id: KeyringId, password: &str) {
    h.run(Job::Unlock {
        op: 40,
        keyring: id,
        method: Method::Password,
        secret: secret(password),
    })
    .unwrap();
}

fn save_locked(
    h: &mut Harness,
    id: KeyringId,
    site: &str,
    user: &str,
    password: &str,
) -> Result<(), Failure> {
    h.run(Job::SaveLocked {
        op: 41,
        store: store(id),
        origin: origin(site),
        username: user.into(),
        password: Secret::new(password.into()),
        now: 5000,
    })
}

fn queue_files(h: &Harness, id: KeyringId) -> queue::Listing {
    queue::list(&queue::queue_dir(&h.paths.logins, id)).unwrap()
}

/// The last review list reported, with the entries the unlock added.
fn last_review(events: &[Event]) -> Option<(Vec<ReviewView>, Vec<ItemId>)> {
    events.iter().rev().find_map(|e| match e {
        Event::Review { entries, fresh, .. } => Some((entries.clone(), fresh.clone())),
        _ => None,
    })
}

fn warnings(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Warning(text) | Event::Alert(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn contains(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn a_login_saved_while_locked_is_added_at_the_next_unlock_and_listed() {
    let mut h = Harness::new("locked-save");
    let id = create_with_password(&mut h, "pw");
    // The inbox key is written when the keyring is created (saving while locked is on).
    assert!(queue::key_path(&h.paths.logins, id).is_file());
    h.run(Job::Lock { keyring: None }).unwrap();
    restart(&mut h);
    h.take();
    let site = "https://bank.example.test/login";
    save_locked(&mut h, id, site, "alice@example.test", "s3cret-locked").unwrap();
    assert!(
        h.take()
            .iter()
            .any(|e| matches!(e, Event::Queued { op: 41 }))
    );
    assert_eq!(queue_files(&h, id).items.len(), 1);
    // Nothing of it is readable on disk while it waits.
    let bytes = profile_bytes(&h.paths.root);
    for needle in ["s3cret-locked", "alice@example.test", "bank.example.test"] {
        assert!(!contains(&bytes, needle), "{needle}");
    }
    // Saving the same login again while locked: one more item, merged once.
    save_locked(&mut h, id, site, "alice@example.test", "s3cret-locked").unwrap();

    unlock(&mut h, id, "pw");
    let events = h.take();
    let (entries, fresh) = last_review(&events).expect("a review list");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, Kind::Added);
    assert_eq!(entries[0].username, "alice@example.test");
    assert_eq!(fresh, vec![entries[0].id]);
    assert!(warnings(&events).is_empty(), "{:?}", warnings(&events));
    let found = usernames(&mut h, id, "https://bank.example.test/");
    assert_eq!(found.len(), 1);
    assert_eq!(password_of(&mut h, id, found[0].0), "s3cret-locked");
    assert_eq!(queue_files(&h, id), queue::Listing::default());

    // Kept as it is: the list is empty, and the next unlock reports nothing.
    h.run(Job::Review {
        op: 42,
        keyring: id,
        action: ReviewAction::KeepAdded,
    })
    .unwrap();
    let (entries, _) = last_review(&h.take()).unwrap();
    assert!(entries.is_empty());
    h.run(Job::Lock { keyring: None }).unwrap();
    unlock(&mut h, id, "pw");
    assert!(last_review(&h.take()).is_none());
}

#[test]
fn a_queued_login_never_replaces_a_saved_password_until_the_user_keeps_it() {
    let mut h = Harness::new("locked-conflict");
    let id = create_with_password(&mut h, "pw");
    let site = "https://a.test/";
    save(&mut h, id, site, "ann", "old-password");
    h.run(Job::Lock { keyring: None }).unwrap();
    save_locked(&mut h, id, site, "ann", "new-password").unwrap();
    unlock(&mut h, id, "pw");
    let (entries, _) = last_review(&h.take()).unwrap();
    assert_eq!(entries[0].kind, Kind::Conflict);
    let login = usernames(&mut h, id, site)[0].0;
    assert_eq!(password_of(&mut h, id, login), "old-password");

    h.run(Job::Review {
        op: 43,
        keyring: id,
        action: ReviewAction::Keep {
            id: entries[0].id,
            username: None,
            password: None,
        },
    })
    .unwrap();
    assert!(last_review(&h.take()).unwrap().0.is_empty());
    assert_eq!(password_of(&mut h, id, login), "new-password");
    assert_eq!(usernames(&mut h, id, site).len(), 1);
}

#[test]
fn discarding_an_added_login_deletes_it_again() {
    let mut h = Harness::new("locked-discard");
    let id = create_with_password(&mut h, "pw");
    h.run(Job::Lock { keyring: None }).unwrap();
    save_locked(&mut h, id, "https://a.test/", "ann", "pw-1").unwrap();
    unlock(&mut h, id, "pw");
    let (entries, _) = last_review(&h.take()).unwrap();
    h.run(Job::Review {
        op: 44,
        keyring: id,
        action: ReviewAction::Discard { id: entries[0].id },
    })
    .unwrap();
    assert!(usernames(&mut h, id, "https://a.test/").is_empty());
}

#[test]
fn a_replaced_inbox_key_rejects_the_queue_loudly_and_is_written_again() {
    let mut h = Harness::new("locked-swap");
    let id = create_with_password(&mut h, "pw");
    let key_file = queue::key_path(&h.paths.logins, id);
    let authentic = std::fs::read(&key_file).unwrap();
    // Another keyring's key, whose holder could read what is sealed to it.
    let other = container_keyring(&mut h, "attacker");
    let attacker = h.keys.unlocked[&other].inbox_key();
    h.run(Job::Lock { keyring: None }).unwrap();
    // One login sealed to the real key, then the key file is replaced.
    save_locked(&mut h, id, "https://a.test/", "ann", "before-swap").unwrap();
    let swapped = vault::InboxKey::from_bytes(id, *attacker.as_bytes());
    store::write_private(&key_file, &queue::encode_key(&swapped)).unwrap();
    // In this session the browser already used the real key: it refuses the new one.
    assert!(save_locked(&mut h, id, "https://b.test/", "bob", "after-swap").is_err());
    // After a restart it cannot tell, and seals to the replaced key.
    restart(&mut h);
    save_locked(&mut h, id, "https://b.test/", "bob", "after-swap").unwrap();
    assert_eq!(queue_files(&h, id).items.len(), 2);

    h.take();
    unlock(&mut h, id, "pw");
    let events = h.take();
    // Said in the window, not only in the settings.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Alert(text) if text.contains("replaced"))),
        "{:?}",
        warnings(&events)
    );
    assert!(
        warnings(&events).iter().any(|w| w.contains("replaced")),
        "{:?}",
        warnings(&events)
    );
    let (entries, fresh) = last_review(&events).unwrap();
    assert_eq!(fresh.len(), 2);
    let mut kinds: Vec<String> = entries.iter().map(|e| format!("{:?}", e.kind)).collect();
    kinds.sort();
    // The login sealed to the real key opens but is not added; the other cannot open.
    assert_eq!(kinds, vec!["Rejected", "Unreadable"]);
    assert!(usernames(&mut h, id, "https://a.test/").is_empty());
    assert!(usernames(&mut h, id, "https://b.test/").is_empty());
    // Nothing was dropped: the unreadable item is kept until the user discards it.
    let listing = queue_files(&h, id);
    assert!(listing.items.is_empty());
    assert_eq!(listing.unreadable.len(), 1);
    // The real key is back on disk.
    assert_eq!(std::fs::read(&key_file).unwrap(), authentic);

    let unreadable = entries
        .iter()
        .find(|e| e.kind == Kind::Unreadable)
        .unwrap()
        .id;
    assert!(
        h.run(Job::Review {
            op: 45,
            keyring: id,
            action: ReviewAction::Keep {
                id: unreadable,
                username: None,
                password: None,
            },
        })
        .is_err()
    );
    h.run(Job::Review {
        op: 46,
        keyring: id,
        action: ReviewAction::Discard { id: unreadable },
    })
    .unwrap();
    assert!(queue_files(&h, id).unreadable.is_empty());
    // A rejected login can still be kept by the user.
    let rejected = entries
        .iter()
        .find(|e| e.kind == Kind::Rejected)
        .unwrap()
        .id;
    h.run(Job::Review {
        op: 47,
        keyring: id,
        action: ReviewAction::Keep {
            id: rejected,
            username: None,
            password: None,
        },
    })
    .unwrap();
    assert_eq!(usernames(&mut h, id, "https://a.test/").len(), 1);
}

#[test]
fn damaged_or_foreign_queue_files_are_kept_and_never_merged() {
    let mut h = Harness::new("locked-hostile");
    let id = create_with_password(&mut h, "pw");
    h.run(Job::Lock { keyring: None }).unwrap();
    let dir = queue::queue_dir(&h.paths.logins, id);
    save_locked(&mut h, id, "https://a.test/", "ann", "pw-1").unwrap();
    let good = queue_files(&h, id).items[0];
    let bytes = std::fs::read(queue::item_path(&dir, good)).unwrap();
    // Truncated, oversized, renamed (another id), and a file that is not an item.
    let write = |name: String, data: &[u8]| store::write_private(&dir.join(name), data).unwrap();
    write(format!("{:032x}.item", 1), &bytes[..bytes.len() - 1]);
    let mut long = bytes.clone();
    long.push(0);
    write(format!("{:032x}.item", 2), &long);
    write(format!("{:032x}.item", 3), &bytes);
    write("notes.txt".into(), b"left alone");
    h.take();
    unlock(&mut h, id, "pw");
    let events = h.take();
    let (entries, _) = last_review(&events).unwrap();
    let unreadable = entries
        .iter()
        .filter(|e| e.kind == Kind::Unreadable)
        .count();
    let added = entries.iter().filter(|e| e.kind == Kind::Added).count();
    assert_eq!((unreadable, added), (3, 1));
    assert!(
        warnings(&events)
            .iter()
            .any(|w| w.contains("unexpected files"))
    );
    assert!(dir.join("notes.txt").is_file());
    assert_eq!(queue_files(&h, id).unreadable.len(), 3);
}

#[test]
fn turning_saving_while_locked_off_removes_the_key_and_refuses_locked_saves() {
    let mut h = Harness::new("locked-off");
    let id = create_with_password(&mut h, "pw");
    h.run(Job::SetOptions {
        op: 48,
        keyring: id,
        options: Options {
            save_while_locked: false,
            hints: false,
        },
    })
    .unwrap();
    assert!(!queue::key_path(&h.paths.logins, id).exists());
    h.run(Job::Lock { keyring: None }).unwrap();
    restart(&mut h);
    assert!(save_locked(&mut h, id, "https://a.test/", "ann", "pw").is_err());
    // The options are sealed under the keyring and come back at the next unlock.
    h.take();
    unlock(&mut h, id, "pw");
    let view = h
        .take()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            Event::Keyrings { keyrings, .. } => keyrings.into_iter().find(|k| k.id == id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        view.options,
        Some(Options {
            save_while_locked: false,
            hints: false
        })
    );
    assert!(!view.locked_saves);
    assert!(!queue::key_path(&h.paths.logins, id).exists());
    let options = std::fs::read(h.paths.logins.join(format!("{id}.options"))).unwrap();
    assert!(!contains(&options, "NLKROPT"));
}

#[test]
fn rotating_the_keys_rotates_the_inbox_key_and_keeps_the_review_list() {
    let mut h = Harness::new("locked-rotate");
    let id = create_with_password(&mut h, "pw");
    save(&mut h, id, "https://a.test/", "ann", "one");
    h.run(Job::Lock { keyring: None }).unwrap();
    save_locked(&mut h, id, "https://a.test/", "ann", "two").unwrap();
    unlock(&mut h, id, "pw");
    let key_file = queue::key_path(&h.paths.logins, id);
    let before = std::fs::read(&key_file).unwrap();
    h.run(Job::Rotate {
        op: 49,
        keyring: id,
        password: secret("pw2"),
    })
    .unwrap();
    let after = std::fs::read(&key_file).unwrap();
    assert_ne!(before, after);
    h.run(Job::Lock { keyring: None }).unwrap();
    restart(&mut h);
    save_locked(&mut h, id, "https://b.test/", "bob", "three").unwrap();
    h.take();
    unlock(&mut h, id, "pw2");
    let events = h.take();
    assert!(warnings(&events).is_empty(), "{:?}", warnings(&events));
    let (entries, _) = last_review(&events).unwrap();
    // The conflict from before the rotation is still listed; the new login was added.
    let kinds: Vec<Kind> = entries.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, vec![Kind::Conflict, Kind::Added]);

    // An interrupted rename of the new key is finished, not taken for a replacement.
    std::fs::rename(&key_file, queue::next_key_path(&h.paths.logins, id)).unwrap();
    store::write_private(&key_file, &before).unwrap();
    h.run(Job::Lock { keyring: None }).unwrap();
    restart(&mut h);
    // A half-finished rotation stops saving while locked until an unlock.
    assert!(save_locked(&mut h, id, "https://c.test/", "cy", "four").is_err());
    h.take();
    unlock(&mut h, id, "pw2");
    assert!(warnings(&h.take()).is_empty());
    assert_eq!(std::fs::read(&key_file).unwrap(), after);
    assert!(!queue::next_key_path(&h.paths.logins, id).exists());
}

#[test]
fn filling_refuses_a_login_of_another_site() {
    let mut h = Harness::new("fill-site");
    let id = create_with_password(&mut h, "pw");
    save(&mut h, id, "https://bank.test/", "ann", "bank-pw");
    let login = usernames(&mut h, id, "https://bank.test/")[0].0;
    let fill = |h: &mut Harness, site: &str| {
        h.run(Job::Logins {
            op: 50,
            store: store(id),
            job: LoginJob::Password {
                id: login,
                filled: Some(1),
                origin: Some(origin(site)),
            },
        })
    };
    assert!(fill(&mut h, "https://evil.test/").is_err());
    assert!(fill(&mut h, "https://bank.test/").is_ok());
}

/// Runs the hint jobs the vault's thread sent, as the hints' thread would.
fn pump(worker: &mut hints::Hints, rx: &Receiver<HintJob>) -> Vec<Event> {
    let events = RefCell::new(Vec::new());
    let out = |e: Event| events.borrow_mut().push(e);
    while let Ok(job) = rx.try_recv() {
        worker.run(job, &out);
    }
    events.into_inner()
}

fn lookup(worker: &mut hints::Hints, id: KeyringId, site: &str) -> Vec<(LoginId, String)> {
    let events = RefCell::new(Vec::new());
    let out = |e: Event| events.borrow_mut().push(e);
    worker.run(
        HintJob::Lookup {
            op: 1,
            keyring: id,
            input: hint_format::input(Scope::Main, &origin(site)),
        },
        &out,
    );
    events
        .into_inner()
        .into_iter()
        .find_map(|e| match e {
            Event::Hints { hints, .. } => Some(hints),
            _ => None,
        })
        .unwrap()
}

fn set_hints(h: &mut Harness, id: KeyringId, on: bool) {
    h.run(Job::SetOptions {
        op: 51,
        keyring: id,
        options: Options {
            save_while_locked: true,
            hints: on,
        },
    })
    .unwrap();
}

#[test]
fn hints_follow_the_logins_and_vanish_when_turned_off() {
    let mut h = Harness::new("hints");
    let (tx, rx) = mpsc::channel();
    h.keys.hints = Some(tx);
    let mut worker = hints::Hints::new(h.paths.logins.clone());
    let id = create_with_password(&mut h, "pw");
    save(
        &mut h,
        id,
        "https://mail.test/",
        "john.doe@gmail.com",
        "pw-1",
    );
    pump(&mut worker, &rx);
    // Off by default: nothing written.
    assert!(!hints::present(&h.paths.logins, id));
    set_hints(&mut h, id, true);
    assert!(pump(&mut worker, &rx).is_empty());
    assert!(hints::present(&h.paths.logins, id));
    save(&mut h, id, "https://other.test/", "bob", "pw-2");
    pump(&mut worker, &rx);
    let shown = lookup(&mut worker, id, "https://mail.test/");
    assert_eq!(shown.len(), 1);
    assert!(shown[0].1.starts_with("joh•"), "{}", shown[0].1);
    assert!(shown[0].1.ends_with("•@gmail.com"), "{}", shown[0].1);
    // Three characters or fewer: only the mask.
    let bob = lookup(&mut worker, id, "https://other.test/");
    assert!(bob[0].1.chars().all(|c| c == '•'), "{}", bob[0].1);
    assert!(lookup(&mut worker, id, "https://unknown.test/").is_empty());
    // Hint files hold neither the sites nor the user names.
    let bytes = profile_bytes(&hints::dir_of(&h.paths.logins, id));
    for needle in ["mail.test", "john.doe", "gmail", "other.test"] {
        assert!(!contains(&bytes, needle), "{needle}");
    }
    // Deleting the login removes its hint.
    let login = usernames(&mut h, id, "https://mail.test/")[0].0;
    h.run(Job::Logins {
        op: 52,
        store: store(id),
        job: LoginJob::Delete { id: login },
    })
    .unwrap();
    pump(&mut worker, &rx);
    assert!(lookup(&mut worker, id, "https://mail.test/").is_empty());
    // Off: every hint file goes, salt included.
    set_hints(&mut h, id, false);
    pump(&mut worker, &rx);
    assert!(!hints::dir_of(&h.paths.logins, id).exists());
}

#[test]
fn only_the_sites_whose_logins_changed_get_new_hints() {
    let entry = |id: u8, site: &str, user: &str| Entry {
        id: LoginId([id; 16]),
        origin: origin(site),
        username: user.into(),
        created: 0,
        used: 0,
        has_note: false,
    };
    let before = Index {
        entries: vec![
            entry(1, "https://a.test/", "ann"),
            entry(2, "https://b.test/", "bob"),
            entry(3, "https://c.test/", "cy"),
        ],
    };
    let after = Index {
        entries: vec![
            entry(1, "https://a.test/", "ann"),
            entry(2, "https://b.test/", "bobby"),
            entry(4, "https://d.test/", "dee"),
        ],
    };
    let sites: Vec<(String, usize)> = changed_sites(Some(&before), &after)
        .iter()
        .map(|(o, logins)| (o.host().to_string(), logins.len()))
        .collect();
    assert_eq!(
        sites,
        vec![
            ("c.test".to_string(), 0),
            ("b.test".to_string(), 1),
            ("d.test".to_string(), 1)
        ]
    );
    // Without a previous state every site is new.
    assert_eq!(changed_sites(None, &after).len(), 3);
}

#[test]
fn hint_files_found_with_hints_off_are_deleted_at_the_unlock() {
    let mut h = Harness::new("hints-planted");
    let (tx, rx) = mpsc::channel();
    h.keys.hints = Some(tx);
    let id = create_with_password(&mut h, "pw");
    h.run(Job::Lock { keyring: None }).unwrap();
    // Planted while locked (anyone who can write the profile can), or left by a
    // deletion that did not finish.
    let dir = hints::dir_of(&h.paths.logins, id);
    let salt = hint_format::Salt::new(&mut OsRandom).unwrap();
    store::write_private(&dir.join("salt"), &salt.encode()).unwrap();
    assert!(hints::present(&h.paths.logins, id));
    h.take();
    unlock(&mut h, id, "pw");
    assert!(
        h.take()
            .iter()
            .any(|e| matches!(e, Event::Alert(text) if text.contains("hints")))
    );
    let mut worker = hints::Hints::new(h.paths.logins.clone());
    let sent: Vec<HintJob> = rx.try_iter().collect();
    assert!(
        sent.iter()
            .any(|j| matches!(j, HintJob::Clear { keyring } if *keyring == id)),
        "{sent:?}"
    );
    for job in sent {
        worker.run(job, &|_| {});
    }
    assert!(!dir.exists());
}

// ---------------------------------------------------------------------------------
// Saved-password tags for the check while locked
// ---------------------------------------------------------------------------------

/// Runs the tag jobs the vault's thread sent, as the tags' thread would.
fn pump_tags(worker: &mut tags::TagFiles, rx: &Receiver<TagJob>) -> Vec<Event> {
    let events = RefCell::new(Vec::new());
    let out = |e: Event| events.borrow_mut().push(e);
    while let Ok(job) = rx.try_recv() {
        worker.run(job, &out);
    }
    events.into_inner()
}

/// Whether the tags' thread says `typed` on a page of `site` may be a password saved in
/// `scope` for another site, and its warnings.
fn check_tags_in(
    worker: &mut tags::TagFiles,
    id: KeyringId,
    scope: Scope,
    site: &str,
    typed: &str,
) -> (bool, Vec<String>) {
    let events = RefCell::new(Vec::new());
    let out = |e: Event| events.borrow_mut().push(e);
    worker.run(
        TagJob::Check {
            op: 9,
            keyring: id,
            scope,
            site: site.into(),
            typed: Secret::new(typed.into()),
        },
        &out,
    );
    let events = events.into_inner();
    let foreign = events
        .iter()
        .find_map(|e| match e {
            Event::MaybeReused { foreign, .. } => Some(*foreign),
            _ => None,
        })
        .expect("every check is answered");
    (foreign, warnings(&events))
}

/// Whether `typed` on a page of `site` may be a main-store password of another site.
fn maybe_foreign(worker: &mut tags::TagFiles, id: KeyringId, site: &str, typed: &str) -> bool {
    check_tags_in(worker, id, Scope::Main, site, typed).0
}

fn tags_path(h: &Harness, id: KeyringId) -> PathBuf {
    crate::passwords::logins::tags::path(&h.paths.logins, id)
}

fn tags_file(h: &Harness, id: KeyringId) -> Option<TagsFile> {
    std::fs::read(tags_path(h, id))
        .ok()
        .map(|bytes| TagsFile::decode(&bytes).unwrap())
}

/// A text whose tag no saved login has, so no check may match it. (Any text shares a
/// tag with a given saved password once in 65 536 times; picking one that does not keeps
/// the test exact.)
fn untagged_text(tags: &TagsFile, base: &str) -> String {
    (0..)
        .map(|i| format!("{base}-{i}"))
        .find(|t| {
            let tag = tags.tag(t).unwrap();
            !tags.entries.iter().any(|e| e.tag == tag)
        })
        .unwrap()
}

#[test]
fn saved_password_tags_follow_saves_edits_and_deletes_and_answer_while_locked() {
    let mut h = Harness::new("tags");
    let (tx, rx) = mpsc::channel();
    h.keys.tags = Some(tx);
    let mut worker = tags::TagFiles::new(h.paths.logins.clone());
    h.run(Job::ReuseTags { on: true }).unwrap();
    let id = create_with_password(&mut h, "pw");
    save(
        &mut h,
        id,
        "https://login.bank.test/",
        "alice",
        "Bank-pass-1",
    );
    save(&mut h, id, "https://mail.test/", "alice", "Mail-pass-22");
    save(&mut h, id, "https://short.test/", "alice", "1234567");
    assert!(warnings(&pump_tags(&mut worker, &rx)).is_empty());
    let file = tags_file(&h, id).expect("a tags file");
    // A tag per password of 8 characters or more, with its site's id; never the
    // password, the user name or the site.
    let mut sites: Vec<_> = file.entries.iter().map(|e| e.site).collect();
    sites.sort();
    let mut expected = vec![
        file.site_id("bank.test").unwrap(),
        file.site_id("mail.test").unwrap(),
    ];
    expected.sort();
    assert_eq!(sites, expected);
    let bytes = std::fs::read(tags_path(&h, id)).unwrap();
    for text in [
        "Bank-pass",
        "Mail-pass",
        "alice",
        "1234567",
        "bank",
        "mail.test",
    ] {
        assert!(!contains(&bytes, text), "{text}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(tags_path(&h, id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Locked: answered from the tags alone.
    h.run(Job::Lock { keyring: None }).unwrap();
    assert!(maybe_foreign(&mut worker, id, "evil.test", "Bank-pass-1"));
    assert!(maybe_foreign(&mut worker, id, "evil.test", "Mail-pass-22"));
    // On its own site (or one where the same password is saved too): no warning.
    assert!(!maybe_foreign(&mut worker, id, "bank.test", "Bank-pass-1"));
    assert!(!maybe_foreign(&mut worker, id, "mail.test", "Mail-pass-22"));
    let other = untagged_text(&file, "Unsaved-pass");
    assert!(!maybe_foreign(&mut worker, id, "evil.test", &other));
    // Too short to be compared, whatever its tag.
    assert!(!maybe_foreign(&mut worker, id, "evil.test", "1234567"));
    // A container's logins are another scope: not compared with the main one's.
    assert!(
        !check_tags_in(
            &mut worker,
            id,
            Scope::Container(3),
            "evil.test",
            "Bank-pass-1"
        )
        .0
    );

    // A changed password gets a new tag; a deleted login loses its own.
    unlock(&mut h, id, "pw");
    pump_tags(&mut worker, &rx);
    let bank = usernames(&mut h, id, "https://login.bank.test/")[0].0;
    let mail = usernames(&mut h, id, "https://mail.test/")[0].0;
    h.run(Job::Logins {
        op: 60,
        store: store(id),
        job: LoginJob::Edit {
            id: bank,
            username: "alice".into(),
            password: Some(Secret::new("Bank-pass-2".into())),
            note: None,
        },
    })
    .unwrap();
    h.run(Job::Logins {
        op: 61,
        store: store(id),
        job: LoginJob::Delete { id: mail },
    })
    .unwrap();
    pump_tags(&mut worker, &rx);
    let file = tags_file(&h, id).unwrap();
    assert_eq!(file.entries.len(), 1);
    assert_eq!(file.entries[0].tag, file.tag("Bank-pass-2").unwrap());
    assert_eq!(file.entries[0].site, file.site_id("bank.test").unwrap());
    assert!(maybe_foreign(&mut worker, id, "evil.test", "Bank-pass-2"));
    // A store write that changes no password (a fill's "used" time) derives nothing.
    password_of(&mut h, id, bank);
    assert!(
        rx.try_recv().is_err(),
        "no tag job for an unchanged password"
    );

    // Turned off, the file goes, salt included, and nothing more is derived.
    h.run(Job::ReuseTags { on: false }).unwrap();
    pump_tags(&mut worker, &rx);
    assert!(!tags_path(&h, id).exists());
    save(&mut h, id, "https://new.test/", "alice", "New-pass-333");
    assert!(rx.try_recv().is_err(), "no tags while the check is off");
}

#[test]
fn tags_missing_at_an_unlock_are_derived_and_a_refused_file_warns_once_and_is_replaced() {
    let mut h = Harness::new("tags-unlock");
    let (tx, rx) = mpsc::channel();
    h.keys.tags = Some(tx);
    let mut worker = tags::TagFiles::new(h.paths.logins.clone());
    let id = create_with_password(&mut h, "pw");
    // Saved while the check was off (or before tags existed): no file.
    save(&mut h, id, "https://bank.test/", "alice", "Bank-pass-1");
    save(&mut h, id, "https://mail.test/", "bob", "Mail-pass-22");
    pump_tags(&mut worker, &rx);
    assert!(tags_file(&h, id).is_none());
    h.run(Job::Lock { keyring: None }).unwrap();
    // Turned on while locked: nothing to compare with until the next unlock.
    h.run(Job::ReuseTags { on: true }).unwrap();
    pump_tags(&mut worker, &rx);
    assert!(tags_file(&h, id).is_none());
    assert!(!maybe_foreign(&mut worker, id, "evil.test", "Bank-pass-1"));
    unlock(&mut h, id, "pw");
    pump_tags(&mut worker, &rx);
    let file = tags_file(&h, id).expect("tags derived at the unlock");
    assert_eq!(file.entries.len(), 2);
    // Another unlock keeps them: same salt, same tags.
    h.run(Job::Lock { keyring: None }).unwrap();
    unlock(&mut h, id, "pw");
    pump_tags(&mut worker, &rx);
    assert_eq!(tags_file(&h, id).unwrap(), file);

    // A corrupt file: refused whole, one warning, nothing compared, no crash.
    h.run(Job::Lock { keyring: None }).unwrap();
    let path = tags_path(&h, id);
    let good = std::fs::read(&path).unwrap();
    let corrupt = &good[..good.len() - 3];
    crate::passwords::logins::store::write_private(&path, corrupt).unwrap();
    let (foreign, warned) = check_tags_in(&mut worker, id, Scope::Main, "evil.test", "Bank-pass-1");
    assert!(!foreign);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("refused"), "{}", warned[0]);
    let (_, again) = check_tags_in(&mut worker, id, Scope::Main, "evil.test", "Bank-pass-1");
    assert!(again.is_empty(), "warned twice: {again:?}");
    // A file others can read is refused too, even when its contents are good.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        crate::passwords::logins::store::write_private(&path, &good).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!maybe_foreign(&mut worker, id, "evil.test", "Bank-pass-1"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        crate::passwords::logins::store::write_private(&path, corrupt).unwrap();
    }
    // The next unlock writes a new file under a new salt.
    unlock(&mut h, id, "pw");
    pump_tags(&mut worker, &rx);
    let rebuilt = tags_file(&h, id).expect("a new tags file");
    assert_eq!(rebuilt.entries.len(), 2);
    assert_ne!(rebuilt.salt, file.salt);
    h.run(Job::Lock { keyring: None }).unwrap();
    assert!(maybe_foreign(&mut worker, id, "evil.test", "Bank-pass-1"));
    assert!(!maybe_foreign(&mut worker, id, "bank.test", "Bank-pass-1"));
}

fn plugin_key(seed: u8) -> package::key::PublicKey {
    package::key::SigningKey::from_seed(&[seed; 32]).public_key()
}

fn grants_of(id: &str, seed: u8) -> PluginFile {
    PluginFile::Grants {
        id: id.to_string(),
        key: plugin_key(seed),
    }
}

fn open_plugin(h: &mut Harness, file: PluginFile) -> Result<Option<Vec<u8>>, Failure> {
    h.take();
    h.run(Job::OpenPluginFile { op: 61, file })?;
    Ok(h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::PluginFile { plain, .. } => Some(plain.map(|p| p.0.to_vec())),
            _ => None,
        })
        .expect("the file was reported"))
}

fn seal_plugin(h: &mut Harness, file: PluginFile, plain: &[u8]) -> Result<(), Failure> {
    h.run(Job::SealPluginFile {
        op: 60,
        file,
        plain: Plain(Zeroizing::new(plain.to_vec())),
    })
}

#[test]
fn plugin_grants_open_only_for_their_plugin_and_key_and_never_while_locked() {
    let mut h = Harness::new("plugin-grants");
    assert!(
        seal_plugin(&mut h, PluginFile::Set, b"seal").is_err(),
        "nothing is sealed without a Passwords keyring"
    );
    let id = create_with_password(&mut h, "pw");
    assert_eq!(open_plugin(&mut h, PluginFile::Set).unwrap(), None);
    seal_plugin(&mut h, grants_of("org.example.a", 1), b"automation").unwrap();
    assert_eq!(
        open_plugin(&mut h, grants_of("org.example.a", 1)).unwrap(),
        Some(b"automation".to_vec())
    );
    // Sealed for another key: a package signed by someone else cannot inherit them.
    assert!(open_plugin(&mut h, grants_of("org.example.a", 2)).is_err());
    // Copied into another plugin's directory: refused.
    let store = crate::installed::Store::of_profile(&h.paths.root);
    store.prepare(Some("org.example.b")).unwrap();
    std::fs::copy(
        store.grants_file("org.example.a").unwrap(),
        store.grants_file("org.example.b").unwrap(),
    )
    .unwrap();
    assert!(open_plugin(&mut h, grants_of("org.example.b", 1)).is_err());
    // The plugin-set seal is not a grants file either.
    std::fs::copy(
        store.grants_file("org.example.a").unwrap(),
        store.seal_file(),
    )
    .unwrap();
    assert!(open_plugin(&mut h, PluginFile::Set).is_err());
    h.run(Job::Lock { keyring: Some(id) }).unwrap();
    assert_eq!(
        open_plugin(&mut h, grants_of("org.example.a", 1)),
        Err(Failure::Locked)
    );
    assert_eq!(
        seal_plugin(&mut h, PluginFile::Set, b"seal"),
        Err(Failure::Locked)
    );
}

#[test]
fn rotating_the_keys_keeps_plugin_files_even_with_unreadable_records() {
    use plugins::install::records::{Record, Source};
    let mut h = Harness::new("plugin-rotate");
    let id = create_with_password(&mut h, "old");
    let store = crate::installed::Store::of_profile(&h.paths.root);
    let record = Record {
        id: "org.example.a".to_string(),
        version: "1.0.0".to_string(),
        key: plugin_key(1).to_hex(),
        package_sha256: "a".repeat(64),
        source: Source::FILE,
        installed: 1,
        updated: 1,
        enabled: true,
        auto_update: false,
        grants: Default::default(),
        event_switches: Default::default(),
        previous: None,
        containers: Default::default(),
    };
    store.write_records(&[&record]).unwrap();
    seal_plugin(&mut h, PluginFile::Set, b"set").unwrap();
    seal_plugin(&mut h, grants_of("org.example.a", 1), b"grants").unwrap();
    h.run(Job::Rotate {
        op: 62,
        keyring: id,
        password: secret("new"),
    })
    .unwrap();
    assert_eq!(
        open_plugin(&mut h, PluginFile::Set).unwrap(),
        Some(b"set".to_vec())
    );
    assert_eq!(
        open_plugin(&mut h, grants_of("org.example.a", 1)).unwrap(),
        Some(b"grants".to_vec())
    );
    // Records another program broke do not stop the user's rekey: the seal is kept,
    // the grants are left as they were (they no longer open) and the user is told.
    std::fs::write(store.root().join(crate::installed::RECORDS), b"{broken").unwrap();
    h.take();
    h.run(Job::Rotate {
        op: 63,
        keyring: id,
        password: secret("newer"),
    })
    .unwrap();
    assert!(h.take().iter().any(|e| matches!(
        e,
        Event::Warning(text) if text.contains("not rotated")
    )));
    assert_eq!(
        open_plugin(&mut h, PluginFile::Set).unwrap(),
        Some(b"set".to_vec())
    );
    assert!(open_plugin(&mut h, grants_of("org.example.a", 1)).is_err());
}

#[cfg(target_os = "linux")]
fn import(
    h: &mut Harness,
    id: KeyringId,
    logins: &[(&str, &str, &str)],
) -> Result<ImportCounts, Failure> {
    h.take();
    let logins = logins
        .iter()
        .map(|(site, user, password)| ImportedLogin {
            origin: origin(site),
            username: (*user).into(),
            password: Secret::new((*password).into()),
        })
        .collect();
    h.run(Job::Logins {
        op: 30,
        store: store(id),
        job: LoginJob::Import { logins, now: 500 },
    })?;
    Ok(h.take()
        .into_iter()
        .find_map(|e| match e {
            Event::Imported { counts, .. } => Some(counts),
            _ => None,
        })
        .unwrap())
}

#[test]
#[cfg(target_os = "linux")]
fn imported_logins_are_added_without_replacing_saved_ones() {
    let mut h = Harness::new("import");
    let id = create_with_password(&mut h, "pw");
    save(&mut h, id, "https://a.test/", "ann", "saved-pw");
    let counts = import(
        &mut h,
        id,
        &[
            ("https://a.test/", "ann", "other-pw"),
            ("https://a.test/", "ann", "saved-pw"),
            ("https://b.test/", "bob", "imported-pw"),
            ("https://b.test/", "bob", "imported-pw"),
            ("https://c.test/", "bad\u{7}name", "x"),
        ],
    )
    .unwrap();
    assert_eq!(
        counts,
        ImportCounts {
            added: 1,
            same: 2,
            kept: 1,
            refused: 1,
            full: 0
        }
    );
    // The saved password stayed; the new login is there with its password.
    let a = usernames(&mut h, id, "https://a.test/");
    assert_eq!(password_of(&mut h, id, a[0].0), "saved-pw");
    let b = usernames(&mut h, id, "https://b.test/");
    assert_eq!(b.len(), 1);
    assert_eq!(password_of(&mut h, id, b[0].0), "imported-pw");
    // Sealed like any saved login: nothing readable on disk.
    let bytes = profile_bytes(h.paths.vault.parent().unwrap());
    for needle in ["imported-pw", "b.test"] {
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{needle}"
        );
    }
}

#[test]
#[cfg(target_os = "linux")]
fn importing_into_a_locked_keyring_fails() {
    let mut h = Harness::new("import-locked");
    let id = create_with_password(&mut h, "pw");
    h.run(Job::Lock { keyring: None }).unwrap();
    assert_eq!(
        import(&mut h, id, &[("https://b.test/", "bob", "x")]).err(),
        Some(Failure::Locked)
    );
}
// ---------------------------------------------------------------------------
// The open tabs' session (`saved_session`)
// ---------------------------------------------------------------------------

fn one_tab_session(url: &str) -> SavedSession {
    use crate::workspace::saved_session::SavedTab;
    SavedSession {
        saved_at: 1,
        workspaces: vec!["Main".into()],
        groups: Vec::new(),
        tabs: vec![SavedTab {
            workspace: 0,
            container: None,
            url: url.into(),
            title: String::new(),
            pinned: false,
            group: None,
            window: 0,
        }],
        active: Some(0),
        windows: Vec::new(),
    }
}

/// Seals `session` to the session key on disk, as the session's thread does, as the
/// waiting session `n`.
fn wait_session(h: &Harness, id: KeyringId, n: u32, session: &SavedSession) -> PathBuf {
    let key = session_files::read_key(&session_files::key_path(&h.paths.root), id)
        .unwrap()
        .expect("a session key");
    let sealed = session_files::seal(&key, &mut OsRandom, &session.encode().unwrap()).unwrap();
    let path = session_files::dir(&h.paths.root).join(format!("waiting-{n}"));
    session_files::write(&path, &sealed).unwrap();
    path
}

fn sessions_of(events: &[Event]) -> Option<OpenedSessions> {
    events.iter().rev().find_map(|e| match e {
        Event::Sessions { opened, failed, .. } => Some((opened.clone(), failed.clone())),
        _ => None,
    })
}

#[test]
fn the_session_key_is_the_passwords_keyrings_and_opens_what_was_sealed_to_it() {
    let mut h = Harness::new("session-open");
    let id = create_with_password(&mut h, "pw");
    // Written when the keyring is created: the tabs are sealed from the first run on.
    let key = session_files::read_key(&session_files::key_path(&h.paths.root), id)
        .unwrap()
        .unwrap();
    assert!(key == h.keys.unlocked[&id].inbox_key());
    let first = wait_session(&h, id, 1, &one_tab_session("https://a.test/"));
    let broken = session_files::dir(&h.paths.root).join("waiting-2");
    session_files::write(&broken, b"NLSESSF\0 not a session").unwrap();
    h.take();
    h.run(Job::OpenSessions {
        op: 60,
        keyring: id,
    })
    .unwrap();
    let (opened, failed) = sessions_of(&h.take()).unwrap();
    assert_eq!(opened, vec![(first, one_tab_session("https://a.test/"))]);
    // One that does not open is named, not dropped: the browser keeps it.
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, broken);

    // Locked, nothing opens; another keyring never opens sessions.
    let other = container_keyring(&mut h, "other");
    assert!(
        h.run(Job::OpenSessions {
            op: 61,
            keyring: other
        })
        .is_err()
    );
    h.run(Job::Lock { keyring: None }).unwrap();
    h.take();
    assert_eq!(
        h.run(Job::OpenSessions {
            op: 62,
            keyring: id
        }),
        Err(Failure::Locked)
    );
    assert!(sessions_of(&h.take()).is_none());
}

#[test]
fn a_replaced_session_key_is_reported_and_written_again_at_the_next_unlock() {
    let mut h = Harness::new("session-swap");
    let id = create_with_password(&mut h, "pw");
    let key_file = session_files::key_path(&h.paths.root);
    let authentic = std::fs::read(&key_file).unwrap();
    // Another keyring's key under this keyring's id: its holder could read the tabs.
    let other = container_keyring(&mut h, "attacker");
    let attacker = h.keys.unlocked[&other].inbox_key();
    h.run(Job::Lock { keyring: None }).unwrap();
    let swapped = vault::InboxKey::from_bytes(id, *attacker.as_bytes());
    session_files::write(&key_file, &session_files::encode_key(&swapped)).unwrap();
    restart(&mut h);
    h.take();
    unlock(&mut h, id, "pw");
    let events = h.take();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Alert(text) if text.contains("replaced"))),
        "{:?}",
        warnings(&events)
    );
    assert_eq!(std::fs::read(&key_file).unwrap(), authentic);
    // The next unlock finds nothing to say.
    h.run(Job::Lock { keyring: None }).unwrap();
    unlock(&mut h, id, "pw");
    let events = h.take();
    assert!(
        !events.iter().any(|e| matches!(e, Event::Alert(_))),
        "{:?}",
        warnings(&events)
    );
}

#[test]
fn keys_are_not_rotated_while_sessions_wait_and_a_rotation_replaces_the_session_key() {
    let mut h = Harness::new("session-rotate");
    let id = create_with_password(&mut h, "pw");
    let waiting = wait_session(&h, id, 1, &one_tab_session("https://a.test/"));
    let rotate = |h: &mut Harness| {
        h.run(Job::Rotate {
            op: 63,
            keyring: id,
            password: secret("pw2"),
        })
    };
    // Rotating would leave the waiting tabs sealed to a key nobody holds any more.
    assert!(rotate(&mut h).is_err());
    assert!(waiting.exists());
    std::fs::remove_file(&waiting).unwrap();
    let key_file = session_files::key_path(&h.paths.root);
    let before = std::fs::read(&key_file).unwrap();
    rotate(&mut h).unwrap();
    let after = session_files::read_key(&key_file, id).unwrap().unwrap();
    assert_ne!(session_files::encode_key(&after), before);
    assert!(after == h.keys.unlocked[&id].inbox_key());
    assert!(!session_files::next_key_path(&h.paths.root).exists());
    // What is sealed to the new key opens after a restart with the new password.
    wait_session(&h, id, 2, &one_tab_session("https://b.test/"));
    h.run(Job::Lock { keyring: None }).unwrap();
    restart(&mut h);
    unlock(&mut h, id, "pw2");
    h.take();
    h.run(Job::OpenSessions {
        op: 64,
        keyring: id,
    })
    .unwrap();
    let (opened, failed) = sessions_of(&h.take()).unwrap();
    assert_eq!((opened.len(), failed.len()), (1, 0));
}

// ---------------------------------------------------------------------------
// The sync keyring
// ---------------------------------------------------------------------------

fn sync_connection(h: &Harness) -> ::sync::Connection {
    ::sync::Connection::Folder {
        path: h.paths.root.join("storage").display().to_string(),
    }
}

/// Asks a sync job with a reply and returns the answer.
fn ask<T>(h: &mut Harness, job: impl FnOnce(Sender<T>) -> SyncJob) -> T {
    let (reply, answer) = mpsc::channel();
    h.run(Job::Sync(job(reply))).unwrap();
    answer.try_recv().expect("the job answered")
}

/// Turns sync on with a new group; returns the storage copy and the recovery code.
fn start_group(h: &mut Harness) -> (Vec<u8>, String) {
    let connection = sync_connection(h);
    h.run(Job::Sync(SyncJob::Begin {
        connection,
        name: "laptop".into(),
    }))
    .unwrap();
    h.run(Job::Create {
        op: 1,
        purpose: Purpose::Sync,
        method: Method::Password,
        secret: secret("device password"),
    })
    .unwrap();
    let code = h.recovery_code();
    let upload = h
        .take()
        .into_iter()
        .find_map(|e| match e {
            Event::SyncCreated { upload, .. } => upload,
            _ => None,
        })
        .expect("a new group's keyring copy to upload");
    (upload, code)
}

#[test]
fn a_new_sync_group_shows_a_code_that_alone_opens_its_storage_copy() {
    let mut h = Harness::new("sync-new");
    let (upload, code) = start_group(&mut h);
    let copy = ::sync::group::read_storage_copy(&upload).unwrap();
    // Only the recovery code's slot: the device password never leaves the device.
    assert_eq!(copy.slots().len(), 1);
    let code = RecoveryCode::parse(&code).unwrap();
    let opened = copy.unlock(&mut code.to_password()).unwrap();
    let id = h.keys.sync.unwrap();
    assert_eq!(opened.id(), id);
    // The device's own copy opens with its password and with the code.
    let methods: Vec<_> = h.methods(id).into_iter().map(|(_, m)| m).collect();
    assert!(methods.contains(&Some(Method::Password)));
    assert!(methods.contains(&Some(Method::RecoveryCode)));
    // Nothing of sync is stored in plaintext: the secrets hold the app password of a
    // WebDAV connection and the device's signing key.
    let sealed = std::fs::read(h.paths.root.join(sync_keyring::SYNC_DIR).join("secrets")).unwrap();
    assert!(!sealed.windows(6).any(|w| w == b"laptop"));
}

#[test]
fn sync_files_are_sealed_signed_and_opened_only_while_unlocked() {
    let mut h = Harness::new("sync-seal");
    start_group(&mut h);
    let session = ask(&mut h, |reply| SyncJob::Session { reply }).unwrap();
    assert_eq!(session.name, "laptop");
    assert_eq!(session.connection, sync_connection(&h));
    let state = ::sync::State::new(session.device, session.public, session.group);
    let header = state.next_header(::sync::FileKind::Change);
    let payload = br#"{"ops":[]}"#.to_vec();
    let (sealed, hash) = ask(&mut h, |reply| SyncJob::Seal {
        header: header.clone(),
        payload: payload.clone(),
        reply,
    })
    .unwrap();
    let opened = ask(&mut h, |reply| SyncJob::Open {
        files: vec![("a.nls".into(), sealed.clone())],
        reply,
    })
    .unwrap();
    let file = opened[0].1.as_ref().unwrap();
    assert_eq!(file.header, header);
    assert_eq!(file.payload, payload);
    assert_eq!(file.hash, hash);
    let state_bytes = vault::Zeroizing::new(b"state".to_vec());
    ask(&mut h, |reply| SyncJob::SaveState {
        plain: Plain(state_bytes),
        reply,
    })
    .unwrap();

    h.run(Job::Lock { keyring: None }).unwrap();
    assert_eq!(
        ask(&mut h, |reply| SyncJob::Session { reply }).unwrap_err(),
        SyncError::Locked
    );
    assert_eq!(
        ask(&mut h, |reply| SyncJob::Open {
            files: vec![("a.nls".into(), sealed)],
            reply,
        })
        .unwrap_err(),
        SyncError::Locked
    );
    assert_eq!(
        ask(&mut h, |reply| SyncJob::LoadState { reply }).unwrap_err(),
        SyncError::Locked
    );
    // Unlocked again (a new session of the browser), the state opens.
    let id = h.keys.sync.unwrap();
    h.run(Job::Unlock {
        op: 2,
        keyring: id,
        method: Method::Password,
        secret: secret("device password"),
    })
    .unwrap();
    let loaded = ask(&mut h, |reply| SyncJob::LoadState { reply }).unwrap();
    assert_eq!(loaded.unwrap().0.as_slice(), b"state");
}

#[test]
fn the_sync_keyring_is_never_rotated() {
    let mut h = Harness::new("sync-rotate");
    start_group(&mut h);
    let id = h.keys.sync.unwrap();
    let rotated = h.run(Job::Rotate {
        op: 3,
        keyring: id,
        password: secret("new"),
    });
    assert!(matches!(rotated, Err(Failure::Other(e)) if e.contains("cannot be rotated")));
}

#[test]
fn joining_takes_the_right_code_only_and_keeps_the_group() {
    let mut first = Harness::new("sync-join-a");
    let (upload, code) = start_group(&mut first);
    let group = first.keys.sync.unwrap();
    let mut h = Harness::new("sync-join-b");
    let connection = sync_connection(&h);
    let begin = |h: &mut Harness, connection: ::sync::Connection| {
        h.run(Job::Sync(SyncJob::Begin {
            connection,
            name: "desktop".into(),
        }))
        .unwrap()
    };
    begin(&mut h, connection.clone());
    let join = |h: &mut Harness, code: &str| {
        h.run(Job::Sync(SyncJob::Join {
            op: 5,
            copy: upload.clone(),
            code: Secret::new(code.into()),
        }))
    };
    let other = RecoveryCode::generate(&mut OsRandom).unwrap().to_display();
    assert_eq!(join(&mut h, &other), Err(Failure::Wrong { wait: None }));
    assert_eq!(join(&mut h, &other), Err(Failure::Wrong { wait: None }));
    match join(&mut h, &other) {
        Err(Failure::Wrong { wait: Some(wait) }) => assert!(wait <= Duration::from_secs(1)),
        other => panic!("expected a delay, got {other:?}"),
    }
    // Guessing codes is slowed down like unlocking: even the right one waits.
    assert!(matches!(join(&mut h, &code), Err(Failure::Throttled(_))));
    std::thread::sleep(Duration::from_millis(1050));
    // A storage copy someone replaced with a keyring of other slots is refused.
    let refused = h.run(Job::Sync(SyncJob::Join {
        op: 6,
        copy: b"not a keyring".to_vec(),
        code: Secret::new(code.clone()),
    }));
    assert!(matches!(refused, Err(Failure::Other(_))));
    // Without a successful join, a create would start a new group.
    assert_eq!(join(&mut h, &code), Ok(()));
    h.run(Job::Create {
        op: 7,
        purpose: Purpose::Sync,
        method: Method::Password,
        secret: secret("other password"),
    })
    .unwrap();
    let events = h.take();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::RecoveryCode { .. })),
        "joining shows no new code"
    );
    assert!(
        events.iter().any(
            |e| matches!(e, Event::SyncCreated { keyring, upload: None } if *keyring == group)
        )
    );
    let mine = ask(&mut h, |reply| SyncJob::Session { reply }).unwrap();
    let theirs = ask(&mut first, |reply| SyncJob::Session { reply }).unwrap();
    assert_eq!(mine.group, theirs.group);
    assert_ne!(mine.device, theirs.device);
    assert_ne!(mine.public, theirs.public);
    // A second setup is refused while one exists.
    begin(&mut h, connection);
    let again = h.run(Job::Create {
        op: 8,
        purpose: Purpose::Sync,
        method: Method::Password,
        secret: secret("x"),
    });
    assert!(matches!(again, Err(Failure::Other(e)) if e.contains("set up already")));
}

#[test]
fn forgetting_sync_deletes_its_keyring_and_files() {
    let mut h = Harness::new("sync-forget");
    start_group(&mut h);
    let id = h.keys.sync.unwrap();
    ask(&mut h, |reply| SyncJob::Forget { reply }).unwrap();
    assert_eq!(h.keys.sync, None);
    assert!(h.keys.vault.load(id).is_err());
    assert!(!h.paths.root.join(sync_keyring::SYNC_DIR).exists());
    assert!(
        h.take()
            .iter()
            .any(|e| matches!(e, Event::SyncKeyring(None)))
    );
    assert_eq!(
        ask(&mut h, |reply| SyncJob::Session { reply }).unwrap_err(),
        SyncError::NotSetUp
    );
}
