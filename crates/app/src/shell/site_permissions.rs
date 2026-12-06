//! Remembered site permissions at work (`crate::security::permissions` holds the rules):
//! the file of the sessions that keep their answers on disk, Chromium's own record of
//! permission answers kept in step with the browser's, and requests answered from what
//! the user chose to remember (`docs/adr/0038-remembered-site-permissions.md`).
//!
//! Chromium records the answer to a permission prompt as a content setting of the
//! request context, in the context's `Preferences` file when the context is on disk,
//! and then answers later requests of that origin itself without asking the handler.
//! Left alone, every answer given "only this time" would be remembered for good. So the
//! browser decides what Chromium keeps: when a context is ready, Chromium's answers for
//! the permissions the browser asks about are cleared and the remembered answers of the
//! session are set again; an answer given only this time is cleared once no tab of the
//! session shows the site any more. Media requests (camera, microphone, screen) are
//! never recorded by Chromium; the handler answers them from the remembered answers.
//!
//! The file is read before CEF starts (`load_site_permissions`) and written on a thread
//! of its own, so the UI thread never waits on the disk.

use super::*;
use crate::passwords::logins::store::{read_private_up_to, write_private};
use crate::security::permissions::{self, Decisions};

/// Chromium's preferences holding its per-site answers for the permissions the browser
/// asks about (`profile.content_settings.exceptions.<name>`, the names of Chromium's
/// content settings registry). Cleared whenever a context is ready, so nothing Chromium
/// recorded earlier (by an older version of this browser, or before a crash) answers a
/// request in the user's place.
const CHROMIUM_EXCEPTIONS: &[&str] = &[
    "profile.content_settings.exceptions.geolocation",
    "profile.content_settings.exceptions.notifications",
    "profile.content_settings.exceptions.clipboard",
    "profile.content_settings.exceptions.automatic_downloads",
    "profile.content_settings.exceptions.pointer_lock",
    "profile.content_settings.exceptions.media_stream_camera",
    "profile.content_settings.exceptions.media_stream_mic",
    "profile.content_settings.exceptions.popups",
];

/// Requests the browser cannot describe and denies without asking
/// (`security::prompts::permission_kinds`), by their bit in CEF's
/// `cef_permission_request_types_t`: the content setting in which Chromium records the
/// denial for the site, and its preference. The denial lasts the visit only, like an
/// answer given once; the preferences are cleared whenever a context is ready, with
/// [`CHROMIUM_EXCEPTIONS`]. A bit not listed has no per-site content setting this
/// browser can clear (storage access is recorded per pair of sites), and its denial is
/// reported when it happens.
const UNDESCRIBED: &[(u32, ContentSettingTypes, &str)] = &[
    (
        1 << 0,
        ContentSettingTypes::AR,
        "profile.content_settings.exceptions.ar",
    ),
    (
        1 << 1,
        ContentSettingTypes::CAMERA_PAN_TILT_ZOOM,
        "profile.content_settings.exceptions.camera_pan_tilt_zoom",
    ),
    (
        1 << 3,
        ContentSettingTypes::CAPTURED_SURFACE_CONTROL,
        "profile.content_settings.exceptions.captured_surface_control",
    ),
    (
        1 << 7,
        ContentSettingTypes::LOCAL_FONTS,
        "profile.content_settings.exceptions.local_fonts",
    ),
    (
        1 << 9,
        ContentSettingTypes::HAND_TRACKING,
        "profile.content_settings.exceptions.hand_tracking",
    ),
    (
        1 << 11,
        ContentSettingTypes::IDLE_DETECTION,
        "profile.content_settings.exceptions.idle_detection",
    ),
    (
        1 << 13,
        ContentSettingTypes::MIDI_SYSEX,
        "profile.content_settings.exceptions.midi_sysex",
    ),
    (
        1 << 16,
        ContentSettingTypes::KEYBOARD_LOCK,
        "profile.content_settings.exceptions.keyboard_lock",
    ),
    (
        1 << 21,
        ContentSettingTypes::VR,
        "profile.content_settings.exceptions.vr",
    ),
    (
        1 << 23,
        ContentSettingTypes::WINDOW_MANAGEMENT,
        "profile.content_settings.exceptions.window_placement",
    ),
    (
        1 << 25,
        ContentSettingTypes::LOCAL_NETWORK_ACCESS,
        "profile.content_settings.exceptions.local_network_access",
    ),
    (
        1 << 26,
        ContentSettingTypes::LOCAL_NETWORK,
        "profile.content_settings.exceptions.local_network",
    ),
    (
        1 << 27,
        ContentSettingTypes::LOOPBACK_NETWORK,
        "profile.content_settings.exceptions.loopback_network",
    ),
    (
        1 << 28,
        ContentSettingTypes::SENSORS,
        "profile.content_settings.exceptions.sensors",
    ),
];

/// The content settings in which Chromium records a denial of the request bits
/// `requested`, and the bits that have none in [`UNDESCRIBED`] or [`content_type`].
fn recorded_denials(requested: u32) -> (Vec<ContentSettingTypes>, u32) {
    let mut types = Vec::new();
    let mut kept = 0;
    for bit in (0..32).map(|i| 1u32 << i).filter(|b| requested & b != 0) {
        let content = UNDESCRIBED
            .iter()
            .find(|(b, _, _)| *b == bit)
            .map(|(_, content, _)| *content)
            .or_else(|| {
                let described = prompts::permission_kinds(bit).ok()?;
                described.into_iter().find_map(content_type)
            });
        match content {
            Some(content) => types.push(content),
            None => kept |= bit,
        }
    }
    (types, kept)
}

/// The content setting in which Chromium records an answer about `permission`; `None`
/// for screen and system audio capture, which it does not record.
fn content_type(permission: Permission) -> Option<ContentSettingTypes> {
    Some(match permission {
        Permission::Location => ContentSettingTypes::GEOLOCATION,
        Permission::Notifications => ContentSettingTypes::NOTIFICATIONS,
        Permission::Clipboard => ContentSettingTypes::CLIPBOARD_READ_WRITE,
        Permission::MultipleDownloads => ContentSettingTypes::AUTOMATIC_DOWNLOADS,
        Permission::PointerLock => ContentSettingTypes::POINTER_LOCK,
        Permission::Camera => ContentSettingTypes::MEDIASTREAM_CAMERA,
        Permission::Microphone => ContentSettingTypes::MEDIASTREAM_MIC,
        // Chrome's pop-up blocker lets a site's pop-ups through when this allows them;
        // so does Blink's check on a cross-origin frame navigating the page without a
        // click, as in Chrome (ADR 0040).
        Permission::Popups => ContentSettingTypes::POPUPS,
        Permission::Screen | Permission::SystemAudio => return None,
    })
}

/// Where the remembered site permissions of the profile at `root` are kept.
pub(crate) fn file(root: &std::path::Path) -> std::path::PathBuf {
    root.join(permissions::FILE_NAME)
}

/// The remembered site permissions read before CEF started, until the window takes them.
static LOADED: Mutex<Option<Decisions>> = Mutex::new(None);

/// Reads the remembered site permissions of the profile at `root`, before CEF starts;
/// the window takes them when it opens. `containers` are the profile's containers;
/// answers of containers that are not defined or are protected are dropped. A missing
/// file means none; a file that cannot be read or is broken is reported and ignored
/// (the browser then asks again).
pub fn load_site_permissions(root: &std::path::Path, containers: &[Container]) {
    let decisions = read_site_permissions(root, containers);
    match LOADED.lock() {
        Ok(mut loaded) => *loaded = Some(decisions),
        Err(_) => eprintln!(
            "error: the site permissions' lock is poisoned; remembered site permissions are not used"
        ),
    }
}

/// The remembered site permissions read by [`load_site_permissions`]; none if they were
/// not read.
pub(super) fn take_loaded_site_permissions() -> Decisions {
    match LOADED.lock() {
        Ok(mut loaded) => loaded.take().unwrap_or_default(),
        Err(_) => {
            eprintln!(
                "error: the site permissions' lock is poisoned; remembered site permissions are not used"
            );
            Decisions::default()
        }
    }
}

fn read_site_permissions(root: &std::path::Path, containers: &[Container]) -> Decisions {
    let file = file(root);
    let bytes = match read_private_up_to(&file, permissions::MAX_FILE_BYTES) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Decisions::default(),
        Err(e) => {
            eprintln!(
                "warning: cannot read {}: {e}; remembered site permissions are not used",
                file.display()
            );
            return Decisions::default();
        }
    };
    let kept = |id: ContainerId| containers.iter().any(|c| c.id == id && c.keyring.is_none());
    let parsed = String::from_utf8(bytes)
        .map_err(|_| "it is not UTF-8 text".to_string())
        .and_then(|text| Decisions::from_file(&text, kept));
    match parsed {
        Ok((decisions, warnings)) => {
            for w in warnings {
                eprintln!("warning: {}: {w}", file.display());
            }
            decisions
        }
        Err(e) => {
            eprintln!(
                "warning: ignoring {}: {e}; remembered site permissions are not used",
                file.display()
            );
            Decisions::default()
        }
    }
}

/// Whether `session` keeps its remembered answers in the file: the profile's own
/// session and plain containers, whose site data is on disk in plain form anyway.
fn kept_on_disk(s: &Shell, session: Session) -> bool {
    match session {
        Session::Default => true,
        Session::Container { id } => s.containers.get(id).is_some_and(|c| c.keyring.is_none()),
        Session::Private { .. } => false,
    }
}

/// Whether Chromium may hold the remembered answers of `session` for as long as they
/// are remembered: everywhere except a protected container whose context is on disk
/// (level "passwords"), where Chromium would write them to its `Preferences` file in
/// plain form. There they are recorded for the visit only, like answers given once.
fn chromium_keeps(s: &Shell, session: Session) -> bool {
    kept_on_disk(s, session) || cache_path_of(s, session).is_none()
}

/// The request context of `session` if it exists: CEF's global one for the default
/// session.
fn context_of(session: Session) -> Option<RequestContext> {
    match session {
        Session::Default => request_context_get_global_context(),
        _ => with_shell(|s| s.contexts.get(&session).cloned()),
    }
}

/// Sets Chromium's record of `permissions` for `origin` in `context`: allowed, blocked
/// or, with `None`, none (Chromium then asks the handler again).
fn set_chromium_answer(
    context: &RequestContext,
    origin: &str,
    permissions: &[Permission],
    allowed: Option<bool>,
) {
    let url = CefString::from(origin);
    let value = match allowed {
        Some(true) => ContentSettingValues::ALLOW,
        Some(false) => ContentSettingValues::BLOCK,
        None => ContentSettingValues::DEFAULT,
    };
    for content in permissions.iter().filter_map(|p| content_type(*p)) {
        context.set_content_setting(Some(&url), Some(&url), content, value);
    }
}

/// Clears Chromium's per-site answers in `context` and sets the remembered answers of
/// `session` again. Called once the context is ready, before any of its pages loads.
/// Must run on the UI thread.
pub(super) fn apply_site_permissions(context: &RequestContext, session: Session) {
    let undescribed = UNDESCRIBED.iter().map(|(_, _, name)| name);
    for name in CHROMIUM_EXCEPTIONS.iter().chain(undescribed) {
        if let Err(e) = clear_preference(context, name) {
            eprintln!("warning: {e}; answers Chromium recorded earlier may still be used");
        }
    }
    let remembered: Vec<(String, Permission, bool)> = with_shell(|s| {
        if !chromium_keeps(s, session) {
            return Vec::new();
        }
        s.site_permissions
            .of_session(session)
            .map(|d| (d.origin.clone(), d.permission, d.allowed))
            .collect()
    });
    for (origin, permission, allowed) in remembered {
        set_chromium_answer(context, &origin, &[permission], Some(allowed));
    }
}

/// Sets dictionary preference `name` of `context` to an empty dictionary.
pub(super) fn clear_preference(context: &RequestContext, name: &str) -> Result<(), String> {
    let key = CefString::from(name);
    if context.has_preference(Some(&key)) != 1 {
        return Err(format!("Chromium has no preference {name}"));
    }
    let mut value =
        value_create().ok_or_else(|| format!("cannot create a value for the preference {name}"))?;
    let mut empty = dictionary_value_create()
        .ok_or_else(|| format!("cannot create a dictionary for the preference {name}"))?;
    if value.set_dictionary(Some(&mut empty)) != 1 {
        return Err(format!("cannot create a value for the preference {name}"));
    }
    // A non-empty error buffer: the cef crate passes a null pointer for an empty one,
    // and CEF then refuses the call (see `privacy::set_preference`).
    let mut error = CefString::from("no reason given");
    if context.set_preference(Some(&key), Some(&mut value), Some(&mut error)) == 1 {
        Ok(())
    } else {
        Err(format!("cannot clear the Chromium preference {name}"))
    }
}

/// What to do with a request of `origin` from tab `tab` for `requested`, from the
/// remembered answers of the tab's session.
pub(super) fn remembered_verdict(tab: TabId, origin: &str, requested: &[Permission]) -> Verdict {
    with_shell(|s| {
        s.entries.get(&tab).map_or(Verdict::Ask, |e| {
            s.site_permissions.verdict(e.session, origin, requested)
        })
    })
}

/// Records that Chromium now holds an answer about `permissions` of `origin` in the
/// session of tab `tab` that must not outlive the visit: it is cleared once no tab of
/// the session shows the site (see [`release_visit_answers`]).
pub(super) fn note_visit_answer(tab: TabId, origin: &str, permissions: &[Permission]) {
    let Some(origin) = permissions::site_origin(origin) else {
        return;
    };
    let types: Vec<ContentSettingTypes> = permissions
        .iter()
        .filter_map(|p| content_type(*p))
        .collect();
    note_visit_types(tab, origin, &types);
}

/// Records that Chromium now holds a denial of the request bits `requested` of
/// `origin`, which the browser denied without asking because it cannot describe them:
/// like an answer given once, it is cleared once no tab of the session shows the site.
/// Bits whose denial the browser cannot clear are reported.
pub(super) fn note_undescribed_denial(tab: TabId, origin: &str, requested: u32) {
    let Some(site) = permissions::site_origin(origin) else {
        return;
    };
    let (types, kept) = recorded_denials(requested);
    if kept != 0 {
        eprintln!(
            "warning: Chromium may keep its denial of permissions {kept:#x} for a site in the profile; the browser does not clear it"
        );
    }
    note_visit_types(tab, site, &types);
}

fn note_visit_types(tab: TabId, origin: String, types: &[ContentSettingTypes]) {
    with_shell(|s| {
        let Some(session) = s.entries.get(&tab).map(|e| e.session) else {
            return;
        };
        for &content in types {
            let answer = (session, origin.clone(), content);
            if !s.visit_answers.contains(&answer) {
                s.visit_answers.push(answer);
            }
        }
    });
}

/// Whether the answer to a permission prompt of tab `tab` stays recorded by Chromium
/// only for the visit: always for an answer given once, and for a remembered one in a
/// session where Chromium may not keep it (see [`chromium_keeps`]).
pub(super) fn visit_only(tab: TabId, remembered: bool) -> bool {
    !remembered
        || with_shell(|s| {
            s.entries
                .get(&tab)
                .is_none_or(|e| !chromium_keeps(s, e.session))
        })
}

/// Clears Chromium's answers given for a visit whose site no tab of the session shows
/// any more. Called after a tab's address changed and after a tab closed.
pub(super) fn release_visit_answers() {
    let released: Vec<(Session, String, ContentSettingTypes)> = with_shell(|s| {
        if s.visit_answers.is_empty() {
            return Vec::new();
        }
        let shown: HashSet<(Session, String)> = s
            .entries
            .values()
            .filter_map(|e| Some((e.session, sitecard::site_address(&e.url)?.origin?)))
            .collect();
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut s.visit_answers)
            .into_iter()
            .partition(|(session, origin, _)| !shown.contains(&(*session, origin.clone())));
        s.visit_answers = kept;
        gone
    });
    for (session, origin, content) in released {
        // A remembered answer stays with Chromium where it may keep it.
        let permission = Permission::ALL
            .into_iter()
            .find(|p| content_type(*p) == Some(content));
        let remembered = permission.is_some_and(|permission| {
            with_shell(|s| {
                chromium_keeps(s, session)
                    && s.site_permissions.verdict(session, &origin, &[permission]) != Verdict::Ask
            })
        });
        if remembered {
            continue;
        }
        if let Some(context) = context_of(session) {
            let url = CefString::from(origin.as_str());
            context.set_content_setting(
                Some(&url),
                Some(&url),
                content,
                ContentSettingValues::DEFAULT,
            );
        }
    }
}

/// How long a "remember" answer of the prompt lasts in the session of tab `tab`, as
/// the prompt says it; `None` when the request's answer cannot be remembered.
pub(super) fn remember_scope(
    s: &Shell,
    tab: TabId,
    origin: &str,
    requested: &[Permission],
) -> Option<RememberScope> {
    if requested.is_empty()
        || !requested.iter().all(|p| p.rememberable())
        || permissions::site_origin(origin).is_none()
    {
        return None;
    }
    let session = s.entries.get(&tab)?.session;
    Some(match session {
        _ if kept_on_disk(s, session) => RememberScope::Site,
        Session::Private { .. } => RememberScope::PrivateSession,
        Session::Default | Session::Container { .. } => RememberScope::UntilLocked,
    })
}

/// How long a remembered answer lasts, as the prompt offers it.
#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum RememberScope {
    /// Kept in the profile until the user forgets it.
    Site,
    /// Until the private session ends.
    PrivateSession,
    /// Until the protected container locks.
    UntilLocked,
}

/// Remembers the user's answer to a request of tab `tab`. Chromium is told at once
/// where it may keep the answer; the file is saved when the session keeps its answers
/// on disk. Fails when the answer cannot be remembered; the answer still applies once.
pub(super) fn remember_answer(
    tab: TabId,
    origin: &str,
    requested: &[Permission],
    allowed: bool,
) -> Result<(), String> {
    let session = with_shell(|s| s.entries.get(&tab).map(|e| e.session)).ok_or("the tab closed")?;
    remember_in_session(session, origin, requested, allowed)
}

/// Remembers `allowed` for `permission` of `origin` in `session`, as the Sites settings
/// choose it: like an answer to a prompt that the user chose to remember.
pub(super) fn remember_site_permission(
    session: Session,
    origin: &str,
    permission: Permission,
    allowed: bool,
) -> Result<(), String> {
    remember_in_session(session, origin, &[permission], allowed)
}

fn remember_in_session(
    session: Session,
    origin: &str,
    requested: &[Permission],
    allowed: bool,
) -> Result<(), String> {
    let (keeps, saved) = with_shell(|s| {
        s.site_permissions
            .remember(session, origin, requested, allowed)?;
        Ok::<_, String>((chromium_keeps(s, session), kept_on_disk(s, session)))
    })?;
    if let (Some(context), Some(origin)) = (context_of(session), permissions::site_origin(origin)) {
        if keeps {
            set_chromium_answer(&context, &origin, requested, Some(allowed));
        } else if !allowed {
            // Chromium never holds the answer here, so a block for a moment stops a
            // camera or microphone stream that an earlier "allow" let the page start
            // (see `forget_permission`).
            let media: Vec<Permission> = requested
                .iter()
                .copied()
                .filter(|p| matches!(p, Permission::Camera | Permission::Microphone))
                .collect();
            set_chromium_answer(&context, &origin, &media, Some(false));
            set_chromium_answer(&context, &origin, &media, None);
        }
    }
    if saved {
        save_site_permissions();
    }
    Ok(())
}

/// Forgets the answer remembered for `permission` of `origin` in `session`. Chromium
/// forgets it too, so an open page of the site loses what it was allowed, and a camera
/// or microphone stream it runs is stopped.
pub(super) fn forget_permission(
    session: Session,
    origin: &str,
    permission: Permission,
) -> Result<(), String> {
    let (forgotten, saved) = with_shell(|s| {
        (
            s.site_permissions.forget(session, origin, permission),
            kept_on_disk(s, session),
        )
    });
    if !forgotten {
        return Err(format!(
            "nothing is remembered for \"{}\" on this site",
            permission.words()
        ));
    }
    if let (Some(context), Some(origin)) = (context_of(session), permissions::site_origin(origin)) {
        // Chromium stops the site's camera and microphone streams when their permission
        // stops being granted. Where it never held the remembered answer (see
        // `chromium_keeps`), going back to "ask" changes nothing it sees, so the answer
        // is blocked for a moment first.
        if matches!(permission, Permission::Camera | Permission::Microphone) {
            set_chromium_answer(&context, &origin, &[permission], Some(false));
        }
        set_chromium_answer(&context, &origin, &[permission], None);
    }
    if saved {
        save_site_permissions();
    }
    Ok(())
}

/// Forgets every answer remembered in `session` (a private session ended, a protected
/// container locked, a container was deleted), saving the file if it held them.
pub(super) fn forget_session_permissions(session: Session) {
    let saved = with_shell(|s| {
        s.visit_answers.retain(|(other, _, _)| *other != session);
        s.site_permissions.forget_session(session) && kept_on_disk(s, session)
    });
    if saved {
        save_site_permissions();
    }
}

/// The thread that writes the file, started by the first save: the only writer, so
/// saves land in order, and one that falls behind writes only the newest text.
static WRITER: Mutex<Option<(std::sync::mpsc::Sender<String>, std::thread::JoinHandle<()>)>> =
    Mutex::new(None);

/// Saves the remembered answers of the sessions kept on disk, on the writer thread.
fn save_site_permissions() {
    let (file, text) = with_shell(|s| {
        (
            (!s.data_dir.as_os_str().is_empty()).then(|| file(&s.data_dir)),
            s.site_permissions
                .to_file(|session| kept_on_disk(s, session)),
        )
    });
    let Some(file) = file else { return };
    let Ok(mut writer) = WRITER.lock() else {
        return eprintln!(
            "error: the site permissions thread's lock is poisoned; remembered site permissions are not saved"
        );
    };
    if writer.is_none() {
        let started = settings::spawn_latest("site-permissions", move |text: String| {
            if let Err(e) = write_private(&file, text.as_bytes()) {
                eprintln!(
                    "warning: cannot write {}: {e}; remembered site permissions are not saved",
                    file.display()
                );
            }
        });
        match started {
            Ok(started) => *writer = Some(started),
            Err(e) => {
                return eprintln!(
                    "warning: cannot start the site permissions thread: {e}; remembered site permissions are not saved"
                );
            }
        }
    }
    if writer
        .as_ref()
        .is_some_and(|(sender, _)| sender.send(text).is_err())
    {
        eprintln!(
            "warning: the site permissions thread has stopped; remembered site permissions are not saved"
        );
    }
}

/// Waits for the writer thread to write the last change. Called once the message loop
/// has ended, so an answer remembered just before the window closed is not lost.
pub fn finish_site_permissions() {
    let writer = match WRITER.lock() {
        Ok(mut writer) => writer.take(),
        Err(_) => {
            return eprintln!(
                "error: the site permissions thread's lock is poisoned; the last change may be lost"
            );
        }
    };
    if let Some((sender, thread)) = writer {
        drop(sender);
        if thread.join().is_err() {
            eprintln!("warning: the site permissions thread panicked; the last change may be lost");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_denial_of_midi_system_exclusive_is_recorded_as_its_content_setting() {
        // CEF_PERMISSION_TYPE_MIDI_SYSEX; observed recorded as midi_sysex, setting 2.
        assert_eq!(
            recorded_denials(1 << 13),
            (vec![ContentSettingTypes::MIDI_SYSEX], 0)
        );
    }

    #[test]
    fn a_request_mixing_described_and_undescribed_bits_records_each() {
        // MIDI_SYSEX with CAMERA_STREAM: denied as a whole, recorded for both.
        let (types, kept) = recorded_denials((1 << 13) | (1 << 2));
        assert_eq!(kept, 0);
        assert!(types.contains(&ContentSettingTypes::MIDI_SYSEX));
        assert!(types.contains(&ContentSettingTypes::MEDIASTREAM_CAMERA));
        assert_eq!(types.len(), 2);
    }

    #[test]
    fn bits_without_a_per_site_content_setting_are_reported() {
        // DISK_QUOTA and STORAGE_ACCESS (recorded per pair of sites), with MIDI_SYSEX.
        let (types, kept) = recorded_denials((1 << 6) | (1 << 20) | (1 << 13));
        assert_eq!(types, vec![ContentSettingTypes::MIDI_SYSEX]);
        assert_eq!(kept, (1 << 6) | (1 << 20));
    }

    #[test]
    fn every_undescribed_entry_is_a_request_the_browser_cannot_describe() {
        for (bit, _, name) in UNDESCRIBED {
            assert!(
                prompts::permission_kinds(*bit).is_err(),
                "{name} is described, so its answer follows the prompt's rules"
            );
            assert!(name.starts_with("profile.content_settings.exceptions."));
            assert!(!CHROMIUM_EXCEPTIONS.contains(name), "{name}");
        }
    }
}
