//! The upload menu: what a tab's request to open files (`<input type=file>`,
//! `showOpenFilePicker()`) shows when the user chose it (`settings::FileChooser`): a
//! menu drawn on the surface next to the element that asked, offering the system's
//! chooser, a file fetched from a link, the last downloads, and the user's files on the
//! sync connection's storage while sync is unlocked (ADR 0057, `upload_remote`).
//!
//! CEF's callback for the request stays in the shell state (`file_dialogs`) and is
//! answered exactly once on every way out: a file, the system's chooser (which then
//! answers it), or a cancel when the menu closes without a file, including when its
//! tab is switched, navigated or closed, or anything else takes the surface.
//!
//! Where the menu hangs from is asked of the page in an isolated world
//! (`uploads::anchor_params`) with DevTools messages whose ids run from
//! `FIRST_MESSAGE_ID` to `LAST_MESSAGE_ID`, recorded before they are sent. The page's
//! answer is only a place, clipped to its tab. The recent downloads are checked on disk
//! on the `uploads` thread. The menu opens once both are known, or at
//! `OPEN_DEADLINE_MS`, and a choice counts only once it has been on screen for
//! `uploads::ARMING_MS`.
//!
//! A file fetched from a link goes through `fetch::stream` (no cookies, cache or
//! referrer; every redirect checked by `uploads::redirect`) into a directory of its
//! own, written on the `uploads` thread: under the profile (`uploads/`), or for a
//! private tab under `$XDG_RUNTIME_DIR`, which is memory and goes with the session.
//! The directory is removed when the tab's browser closes, and leftovers when the
//! browser starts.

use super::*;
use crate::navigation::{fetch, uploads};
use commands::UploadAction;
use std::path::{Path, PathBuf};

/// First id of the menu's DevTools messages to a tab; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::UPLOAD_MENU.start();
/// Last id; the next range (1 << 25) is `vim_mode`'s.
const LAST_MESSAGE_ID: i32 = *devtools_ids::UPLOAD_MENU.end();

/// Longest wait for the anchor and the recent downloads before the menu opens anyway.
const OPEN_DEADLINE_MS: i64 = 250;

/// Fewest milliseconds between two progress updates of a link sent to the UI page.
const PROGRESS_EVERY_MS: u128 = 100;

/// The directory under the profile for files fetched from links.
const PROFILE_DIR: &str = "uploads";

/// The directory under `$XDG_RUNTIME_DIR` for private tabs' files, one subdirectory
/// per browser process (by its PID).
const RUNTIME_DIR: &str = "northlight-browser-uploads";

/// The step of the anchor question a DevTools message is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    FrameTree,
    World,
    Anchor,
}

/// A recent download the menu offers.
struct Recent {
    name: String,
    path: PathBuf,
}

/// The link the menu fetches, or why it failed.
enum Link {
    Idle,
    Fetching {
        /// Its id: what the `uploads` thread files its pieces under.
        id: u32,
        /// Where the request is now (after redirects), checked.
        link: String,
        hops: usize,
        request: Option<Urlrequest>,
        received: u64,
        total: Option<u64>,
        /// The directory the file goes into.
        dir: PathBuf,
        /// Why the answer is refused, decided while it arrives.
        problem: Option<uploads::LinkProblem>,
        /// The file was started on the `uploads` thread.
        named: bool,
        sent_at: Instant,
    },
    Failed(String),
}

/// The upload menu on screen, or waiting to open.
pub(super) struct UploadMenu {
    pub(super) token: u32,
    pub(super) open: bool,
    tab: TabId,
    browser: Browser,
    pub(super) session: Session,
    /// The request's callback in `file_dialogs`; `None` once it is answered or handed
    /// to the system's chooser.
    chooser: Option<u32>,
    request: Chooser,
    pub(super) accept: uploads::Accept,
    /// Where it hangs from, in window coordinates (DIP), once known.
    anchor: Option<surface::Area>,
    /// The anchor question: the DevTools message it waits for, and its observer.
    probe: Option<(Step, i32)>,
    observer: Option<Registration>,
    /// `None` while the downloads are checked on disk.
    recent: Option<Vec<Recent>>,
    link: Link,
    /// The remote storage offered (`syncing::remote_storage`), by its short name.
    pub(super) remote: Option<crate::syncing::storage::Label>,
    /// Its files, while the user browses them.
    pub(super) browse: Option<RemoteBrowse>,
    /// Sent to the UI page, and when it went on the window.
    sent: bool,
    shown_at: Option<Instant>,
}

/// The upload menu as the UI page draws it; `body: null` closes it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiUploadMenu<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"upload_menu\""))]
    kind: &'static str,
    token: u32,
    body: Option<UiUploadBody<'a>>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiUploadBody<'a> {
    /// The page takes several files (the system's chooser lets the user pick several).
    multiple: bool,
    /// What the page accepts, as it wrote it; empty: anything.
    accept: Vec<String>,
    /// The recent downloads' names, by row; `null` while they are checked.
    recent: Option<Vec<&'a str>>,
    link: UiLink<'a>,
    /// The sync connection's storage, by a short name without secrets (ADR 0057); the
    /// item is drawn only when there is one.
    remote: Option<UiRemoteStorage<'a>>,
    /// Its files, while the user browses them in the menu.
    browse: Option<UiRemoteBrowse<'a>>,
    /// The page is private: its downloads are its own session's.
    private: bool,
}

/// The state of "From a link".
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "state", rename_all = "snake_case")]
enum UiLink<'a> {
    Idle,
    Fetching {
        /// The site it comes from (scheme, host and port), never the full address.
        origin: &'a str,
        #[cfg_attr(test, ts(type = "number"))]
        received: u64,
        #[cfg_attr(test, ts(type = "number | null"))]
        total: Option<u64>,
    },
    Failed {
        error: &'a str,
    },
}

/// Offers the upload menu for a request to open files from `browser`, if the user chose
/// the menu and `browser` is the shown tab of a window that can draw it. `true`: the
/// menu took the request and answers `callback`; `false`: the caller asks the system.
pub(in crate::shell) fn offer_upload_menu(
    browser: &Browser,
    request: Chooser,
    callback: &FileDialogCallback,
) -> bool {
    let Some(tab) = tab_of(browser) else {
        return false;
    };
    let found = with_shell(|s| {
        if s.file_chooser != settings::FileChooser::Menu {
            return None;
        }
        let w = s.window_of_tab(tab)?;
        if !s.shown_tabs().contains(&tab) || s.win(w).surface.is_none() {
            return None;
        }
        let entry = s.entries.get(&tab)?;
        entry.view.as_ref()?;
        Some((w, entry.session, super::syncing::remote_storage(s)))
    });
    let Some((w, session, remote)) = found else {
        return false;
    };
    // One menu per window: an older one is answered first.
    dismiss_upload_menu(w);
    let accept = uploads::Accept::new(&request.accept, &request.extensions);
    let (token, chooser, finished) = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.last_file_dialog = s.last_file_dialog.wrapping_add(1).max(1);
        s.file_dialogs.insert(s.last_file_dialog, callback.clone());
        let finished: Vec<(u32, String, PathBuf, Option<Session>)> = s
            .downloads
            .iter()
            .filter(|d| d.state == DownloadState::Done)
            .map(|d| (d.id, d.name.clone(), d.path.clone(), d.session))
            .collect();
        (s.next_menu, s.last_file_dialog, finished)
    });
    let observer = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut AnchorObserver::new(w))));
    let watching = observer.is_some();
    let replaced = with_shell(|s| {
        s.win_mut(w).upload.replace(UploadMenu {
            token,
            open: true,
            tab,
            browser: browser.clone(),
            session,
            chooser: Some(chooser),
            request,
            accept: accept.clone(),
            anchor: None,
            probe: None,
            observer,
            recent: None,
            link: Link::Idle,
            remote,
            browse: None,
            sent: false,
            shown_at: None,
        })
    });
    // Dropped once the shell is no longer borrowed: its observer is a CEF object.
    drop(replaced);
    if let Err(e) = queue_job(Job::Recent {
        window: w,
        token,
        finished,
        session,
        accept,
    }) {
        eprintln!("warning: the upload menu shows no recent downloads: {e}");
        with_shell(|s| {
            if let Some(menu) = menu_mut(s, w, token) {
                menu.recent = Some(Vec::new());
            }
        });
    }
    if watching {
        send_probe(w, token, Step::FrameTree, "Page.getFrameTree", "{}");
    } else {
        eprintln!(
            "warning: cannot ask a page where its file input is; the upload menu opens at the page's top"
        );
        anchor_found(w, token, None);
    }
    schedule(OpenDeadlineTask::new(w, token), OPEN_DEADLINE_MS);
    true
}

pub(super) fn menu_mut(s: &mut Shell, w: WindowId, token: u32) -> Option<&mut UploadMenu> {
    s.win_mut(w)
        .upload
        .as_mut()
        .filter(|m| m.token == token && m.open)
}

pub(super) fn menu(s: &Shell, w: WindowId, token: u32) -> Option<&UploadMenu> {
    s.win(w)
        .upload
        .as_ref()
        .filter(|m| m.token == token && m.open)
}

/// Sends the anchor question's message of `step`, recording its id first.
fn send_probe(w: WindowId, token: u32, step: Step, method: &str, params: &str) {
    let recorded = with_shell(|s| {
        let n = s
            .next_upload_message
            .clamp(FIRST_MESSAGE_ID, LAST_MESSAGE_ID);
        s.next_upload_message = if n >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            n + 1
        };
        let menu = menu_mut(s, w, token)?;
        menu.probe = Some((step, n));
        Some((n, menu.browser.clone()))
    });
    let Some((n, browser)) = recorded else {
        return;
    };
    let message = format!(r#"{{"id":{n},"method":"{method}","params":{params}}}"#);
    let sent = browser
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        eprintln!("warning: DevTools refused the upload menu's question ({method})");
        anchor_found(w, token, None);
    }
}

wrap_dev_tools_message_observer! {
    struct AnchorObserver {
        window: WindowId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            if !(FIRST_MESSAGE_ID..=LAST_MESSAGE_ID).contains(&message_id) {
                return;
            }
            let result = result.unwrap_or_default().to_vec();
            let mut task = AnchorAnswerTask::new(self.window, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a page's answer to the upload menu");
            }
        }
    }
}

wrap_task! {
    struct AnchorAnswerTask {
        window: WindowId,
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            anchor_answered(self.window, self.message, self.success, &self.result);
        }
    }
}

/// Takes in DevTools answer `message` for the open menu's anchor question. Never logs
/// the answer.
fn anchor_answered(w: WindowId, message: i32, success: bool, result: &[u8]) {
    let waiting = with_shell(|s| {
        let menu = s.win(w).upload.as_ref().filter(|m| m.open)?;
        let (step, n) = menu.probe?;
        (n == message).then_some((menu.token, step))
    });
    let Some((token, step)) = waiting else {
        return;
    };
    let parsed = success
        .then(|| serde_json::from_slice::<serde_json::Value>(result).ok())
        .flatten();
    let Some(parsed) = parsed else {
        anchor_found(w, token, None);
        return;
    };
    match step {
        Step::FrameTree => match crate::memory::locks::main_frame_id(&parsed) {
            Some(frame) => {
                let params = uploads::anchor_world_params(frame);
                send_probe(w, token, Step::World, "Page.createIsolatedWorld", &params);
            }
            None => anchor_found(w, token, None),
        },
        Step::World => match crate::memory::locks::context_id(&parsed) {
            Some(context) => {
                let params = uploads::anchor_params(context);
                send_probe(w, token, Step::Anchor, "Runtime.evaluate", &params);
            }
            None => anchor_found(w, token, None),
        },
        Step::Anchor => anchor_found(w, token, uploads::anchor_rect(&parsed)),
    }
}

/// The anchor question ended with the element's rectangle in device pixels and the
/// device pixel ratio, or without: the menu hangs from it, kept inside the tab.
fn anchor_found(w: WindowId, token: u32, rect: Option<([f64; 4], f64)>) {
    let observer = with_shell(|s| {
        let scale = s
            .win(w)
            .window
            .as_ref()
            .and_then(|w| w.display())
            .map_or(1.0, |d| f64::from(d.device_scale_factor()));
        let tab = menu(s, w, token)?.tab;
        let view = s.entries.get(&tab)?.view.as_ref()?;
        let page = area_in_window(s, w, &View::from(view));
        let field = rect
            .and_then(|(rect, ratio)| {
                crate::passwords::logins::capture::field_area(rect, ratio, scale)
            })
            .map(|(x, y, width, height)| surface::Area {
                x: page.x + x,
                y: page.y + y,
                width,
                height,
            });
        let menu = menu_mut(s, w, token)?;
        menu.anchor = Some(uploads::anchor_in(page, field));
        menu.probe = None;
        menu.observer.take()
    });
    drop(observer);
    open_when_ready(w, token, false);
}

wrap_task! {
    struct OpenDeadlineTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            open_when_ready(self.window, self.token, true);
        }
    }
}

/// Puts menu `token` on the surface once its anchor and recent downloads are known, or
/// at its deadline with what has arrived (the page's top for a missing anchor; the
/// downloads fill in when they arrive).
fn open_when_ready(w: WindowId, token: u32, deadline: bool) {
    let ready = with_shell(|s| {
        let menu = menu(s, w, token)?;
        if menu.sent || !(deadline || (menu.anchor.is_some() && menu.recent.is_some())) {
            return None;
        }
        Some(window_size(s, w))
    });
    let Some(window) = ready else {
        return;
    };
    if deadline {
        // The anchor question is given up; the menu opens at the page's top.
        let missing = with_shell(|s| menu(s, w, token).is_some_and(|m| m.anchor.is_none()));
        if missing {
            anchor_found(w, token, None);
            return;
        }
    }
    let begun = window.is_some_and(|(width, height)| {
        let reach = surface::Area {
            x: 0,
            y: 0,
            width,
            height,
        };
        // A context menu, the suggestions or a site card make way.
        dismiss_menu_for_upload(w);
        begin_surface(w, token, false, false, reach)
    });
    if !begun {
        // No surface after all: the system's chooser answers the page.
        eprintln!("warning: the upload menu cannot be shown; the system's file chooser opens");
        computer(w, token);
        return;
    }
    with_shell(|s| {
        if let Some(menu) = menu_mut(s, w, token) {
            menu.sent = true;
        }
    });
    send_upload_menu(w, token);
}

/// Closes what else is on the surface (a menu, a site card, the suggestions) without
/// touching the upload menu itself.
fn dismiss_menu_for_upload(w: WindowId) {
    let token = with_shell(|s| s.win(w).menu.as_ref().filter(|m| m.open).map(|m| m.token));
    if let Some(token) = token {
        close_menu(w, token, false);
    }
    dismiss_card(w);
    if with_shell(|s| s.win(w).surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface(w);
    }
}

/// Sends menu `token` to the UI page as it is now.
pub(super) fn send_upload_menu(w: WindowId, token: u32) {
    let message = with_shell(|s| {
        let menu = menu(s, w, token).filter(|m| m.sent)?;
        let link = match &menu.link {
            Link::Idle => UiLink::Idle,
            Link::Fetching {
                link,
                received,
                total,
                ..
            } => UiLink::Fetching {
                origin: uploads::origin_of(link),
                received: *received,
                total: *total,
            },
            Link::Failed(error) => UiLink::Failed { error },
        };
        Some(serde_json::to_string(&UiUploadMenu {
            kind: "upload_menu",
            token,
            body: Some(UiUploadBody {
                multiple: menu.request.multiple,
                accept: menu.accept.labels(),
                recent: menu
                    .recent
                    .as_ref()
                    .map(|r| r.iter().map(|r| r.name.as_str()).collect()),
                link,
                remote: menu.remote.as_ref().map(|l| UiRemoteStorage {
                    name: &l.name,
                    web: l.web,
                }),
                browse: menu.browse.as_ref().map(ui_remote_browse),
                private: menu.session.private_id().is_some(),
            }),
        }))
    });
    match message {
        Some(Ok(json)) => send_to_ui(w, &json),
        Some(Err(e)) => eprintln!("error: cannot serialize the upload menu: {e}"),
        None => {}
    }
}

fn send_to_ui(w: WindowId, json: &str) {
    match with_shell(|s| s.win(w).subscriber.clone()) {
        Some(subscriber) => send(&subscriber, json),
        None => eprintln!("error: the UI page is not listening"),
    }
}

/// Places menu `token` from the size the UI page measured: off the anchor, below it
/// where it fits, else above.
pub(super) fn layout_upload_menu(
    w: WindowId,
    token: u32,
    (width, height): (i32, i32),
) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(1..MAX).contains(&width) || !(1..MAX).contains(&height) {
        return Err("upload menu size out of range".to_string());
    }
    // The last menu, closed by the browser before the UI page heard of it, keeps its
    // place: its size arrives with nothing to do.
    let closing = with_shell(|s| {
        s.win(w)
            .upload
            .as_ref()
            .is_some_and(|m| m.token == token && !m.open)
    });
    if closing {
        return Ok(());
    }
    let found = with_shell(|s| Some((menu(s, w, token)?.anchor?, window_size(s, w)?)))
        .ok_or_else(|| format!("upload menu {token} is not open"))?;
    let (anchor, window) = found;
    let placed = surface::place_from(anchor, (width, height), window, surface::FIELD_GAP, false);
    let cover = surface::cover(&[placed.area], window).ok_or("the upload menu is empty")?;
    let panel = UiPanel {
        path: Vec::new(),
        x: placed.area.x - cover.x,
        y: placed.area.y - cover.y,
        width: placed.area.width,
        height: placed.area.height,
        from_right: placed.from_right,
        from_bottom: placed.from_bottom,
    };
    place_surface(w, token, cover, vec![panel]);
    Ok(())
}

/// Whether the surface's use `token` is an open upload menu.
pub(in crate::shell) fn owns_upload_surface(s: &Shell, w: WindowId, token: u32) -> bool {
    menu(s, w, token).is_some()
}

/// The surface's use `token` went on the window: an upload menu arms from now on.
pub(in crate::shell) fn upload_surface_shown(s: &mut Shell, w: WindowId, token: u32) {
    if let Some(menu) = menu_mut(s, w, token)
        && menu.shown_at.is_none()
    {
        menu.shown_at = Some(Instant::now());
    }
}

/// What the user did on menu `token`.
pub(super) fn upload_menu_action(
    w: WindowId,
    token: u32,
    action: UploadAction,
) -> Result<(), String> {
    // The UI page closes the menu on a blur too, which giving the page its focus back
    // causes after the browser closed it: nothing is left to cancel.
    let closed = with_shell(|s| {
        s.win(w)
            .upload
            .as_ref()
            .is_some_and(|m| m.token == token && !m.open)
    });
    if closed && matches!(action, UploadAction::Cancel { .. }) {
        return Ok(());
    }
    let armed =
        with_shell(|s| menu(s, w, token).map(|m| uploads::armed(m.shown_at.map(|t| t.elapsed()))))
            .ok_or_else(|| format!("upload menu {token} is not open"))?;
    match action {
        UploadAction::Cancel { refocus } => {
            close_upload_menu(w, token, refocus);
            Ok(())
        }
        UploadAction::StopLink => {
            stop_link(w, token);
            send_upload_menu(w, token);
            Ok(())
        }
        // Browsing hands nothing over; a file row checks the arming itself.
        UploadAction::Remote => open_remote(w, token),
        UploadAction::RemoteRow { row } => remote_row(w, token, row, armed),
        UploadAction::RemoteUp { depth } => remote_up(w, token, depth),
        UploadAction::RemoteClose => {
            close_remote(w, token);
            Ok(())
        }
        UploadAction::StopRemote => {
            stop_remote(w, token);
            Ok(())
        }
        // A file reaches the page only after the menu was on screen for a moment.
        _ if !armed => Err("the upload menu was used too soon after it appeared".to_string()),
        UploadAction::Computer => {
            computer(w, token);
            Ok(())
        }
        UploadAction::Recent { row } => {
            let path = with_shell(|s| {
                let recent = menu(s, w, token)?.recent.as_ref()?;
                recent.get(row as usize).map(|r| r.path.clone())
            })
            .ok_or("that row is not in the upload menu")?;
            hand_over(w, token, path, None);
            Ok(())
        }
        UploadAction::Link { url } => {
            match uploads::check_link(&url) {
                Ok(link) => start_link(w, token, link, 0),
                Err(problem) => {
                    with_shell(|s| {
                        if let Some(menu) = menu_mut(s, w, token) {
                            menu.link = Link::Failed(problem.to_string());
                        }
                    });
                    send_upload_menu(w, token);
                }
            }
            Ok(())
        }
    }
}

/// "From your computer": the menu closes and the system's chooser answers the page.
fn computer(w: WindowId, token: u32) {
    let handed = with_shell(|s| {
        let menu = menu_mut(s, w, token)?;
        let id = menu.chooser.take()?;
        Some((
            id,
            menu.browser.clone(),
            Chooser {
                multiple: menu.request.multiple,
                title: menu.request.title.clone(),
                default_path: menu.request.default_path.clone(),
                accept: menu.request.accept.clone(),
                extensions: menu.request.extensions.clone(),
                descriptions: menu.request.descriptions.clone(),
            },
        ))
    });
    // Closed first: the system's chooser takes the focus, which would close the menu
    // and cancel the request it now belongs to.
    close_upload_menu(w, token, false);
    let Some((id, browser, chooser)) = handed else {
        return;
    };
    if let Err(e) = ask_system_chooser(id, &browser, &chooser) {
        eprintln!("error: file chooser cancelled: {e}");
        answer(id, None);
    }
}

/// Gives the page the file at `path` and closes the menu. A file fetched for it
/// (`fetched`: its directory) is removed when the tab's browser closes.
pub(super) fn hand_over(w: WindowId, token: u32, path: PathBuf, fetched: Option<PathBuf>) {
    let handed = with_shell(|s| {
        let menu = menu_mut(s, w, token)?;
        let id = menu.chooser.take()?;
        let browser = menu.browser.identifier();
        if let Some(dir) = fetched.clone() {
            s.upload_dirs.entry(browser).or_default().push(dir);
        }
        Some(id)
    });
    close_upload_menu(w, token, true);
    match handed {
        Some(id) => answer(id, Some(vec![path])),
        None => {
            if let Some(dir) = fetched {
                remove_dir(dir);
            }
        }
    }
}

/// Answers chooser `id` with `paths`, or cancels it with `None`.
fn answer(id: u32, paths: Option<Vec<PathBuf>>) {
    // Taken out before it is answered: CEF may call back into the shell.
    let Some(callback) = with_shell(|s| s.file_dialogs.remove(&id)) else {
        return eprintln!("error: file chooser {id} has no page to answer");
    };
    match paths {
        Some(paths) => {
            let mut list = CefStringList::new();
            for path in paths {
                list.append(&path.to_string_lossy());
            }
            callback.cont(Some(&mut list));
        }
        None => callback.cancel(),
    }
}

/// Closes menu `token`; a request not answered yet is cancelled. With `refocus` the
/// keyboard goes back to the page.
pub(super) fn close_upload_menu(w: WindowId, token: u32, refocus: bool) {
    let closed = with_shell(|s| {
        let menu = menu_mut(s, w, token)?;
        menu.open = false;
        let observer = menu.observer.take();
        let sent = menu.sent;
        let chooser = menu.chooser.take();
        let link = std::mem::replace(&mut menu.link, Link::Idle);
        menu.recent = None;
        if let Some(mut browse) = menu.browse.take() {
            browse.stop();
        }
        Some((observer, sent, chooser, link))
    });
    let Some((observer, sent, chooser, link)) = closed else {
        return;
    };
    drop(observer);
    abandon_link(link);
    if sent {
        send_to_ui(
            w,
            &format!(r#"{{"type":"upload_menu","token":{token},"body":null}}"#),
        );
        if refocus {
            surface_closing(w, token);
        }
        schedule(ReleaseSurfaceTask::new(w, token), SURFACE_RELEASE_MS);
    }
    if let Some(id) = chooser {
        answer(id, None);
    }
}

/// Closes the open upload menu, if any, without a file: what it was opened over
/// changed, or something else takes the surface.
pub(super) fn dismiss_upload_menu(w: WindowId) {
    let token = with_shell(|s| s.win(w).upload.as_ref().filter(|m| m.open).map(|m| m.token));
    if let Some(token) = token {
        close_upload_menu(w, token, false);
    }
}

/// Another use of the surface began: an upload menu that was on it closes.
pub(in crate::shell) fn surface_taken(w: WindowId, token: u32) {
    let other = with_shell(|s| {
        s.win(w)
            .upload
            .as_ref()
            .filter(|m| m.open && m.sent && m.token != token)
            .map(|m| m.token)
    });
    if let Some(other) = other {
        close_upload_menu(w, other, false);
    }
}

/// A tab's browser closed: its menu closes, and the files fetched for it are removed.
pub(in crate::shell) fn upload_browser_closed(browser: i32) {
    let windows = with_shell(|s| s.window_ids());
    for w in windows {
        let open = with_shell(|s| {
            s.win(w)
                .upload
                .as_ref()
                .filter(|m| m.open && m.browser.identifier() == browser)
                .map(|m| m.token)
        });
        if let Some(token) = open {
            close_upload_menu(w, token, false);
        }
    }
    let dirs = with_shell(|s| s.upload_dirs.remove(&browser)).unwrap_or_default();
    for dir in dirs {
        remove_dir(dir);
    }
}

/// Removes leftovers of an earlier run: the profile's directory, and private tabs'
/// directories of browser processes that are gone.
pub(super) fn sweep_uploads() {
    let profile = with_shell(|s| profile_dir(s));
    if let Err(e) = queue_job(Job::Sweep { profile }) {
        eprintln!("warning: cannot remove files fetched for pages earlier: {e}");
    }
}

pub(super) fn remove_dir(dir: PathBuf) {
    if let Err(e) = queue_job(Job::Remove(dir)) {
        eprintln!("warning: a file fetched for a page is left on disk: {e}");
    }
}

/// The directory for the next file fetched for a page of `session`.
pub(super) fn next_slot(session: Session) -> Result<PathBuf, String> {
    let base = if session.private_id().is_some() {
        private_root().ok_or(
            "private tabs keep fetched files in memory under XDG_RUNTIME_DIR, which is not set",
        )?
    } else {
        with_shell(|s| profile_dir(s)).ok_or("there is no profile directory to keep the file in")?
    };
    let n = with_shell(|s| {
        s.next_upload_slot = s.next_upload_slot.wrapping_add(1);
        s.next_upload_slot
    });
    Ok(base.join(n.to_string()))
}

/// The profile's directory for fetched files, once the profile is known.
fn profile_dir(s: &Shell) -> Option<PathBuf> {
    s.data_dir
        .is_absolute()
        .then(|| s.data_dir.join(PROFILE_DIR))
}

/// This process's directory under `$XDG_RUNTIME_DIR` (memory, the user's own), if set
/// and absolute.
fn private_root() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    runtime.is_absolute().then(|| {
        runtime
            .join(RUNTIME_DIR)
            .join(std::process::id().to_string())
    })
}

/// Starts fetching `link` (checked) for menu `token`; `hops` redirects led there.
fn start_link(w: WindowId, token: u32, link: String, hops: usize) {
    let found = with_shell(|s| {
        let menu = menu(s, w, token)?;
        Some((menu.session, menu.accept.clone()))
    });
    let Some((session, accept)) = found else {
        return;
    };
    // A redirect replaces the request; the first one replaces an earlier link.
    let earlier =
        with_shell(|s| menu_mut(s, w, token).map(|m| std::mem::replace(&mut m.link, Link::Idle)));
    if let Some(earlier) = earlier {
        abandon_link(earlier);
    }
    let dir = match next_slot(session) {
        Ok(dir) => dir,
        Err(e) => {
            fail_link(w, token, uploads::LinkProblem::Failed(e).to_string());
            return;
        }
    };
    let id = with_shell(|s| s.next_upload_slot);
    with_shell(|s| {
        if let Some(menu) = menu_mut(s, w, token) {
            menu.link = Link::Fetching {
                id,
                link: link.clone(),
                hops,
                request: None,
                received: 0,
                total: None,
                dir: dir.clone(),
                problem: None,
                named: false,
                sent_at: Instant::now(),
            };
        }
    });
    send_upload_menu(w, token);
    let on_streamed: fetch::OnStreamed = {
        let link = link.clone();
        Box::new(move |head, what| streamed(w, token, id, &link, &accept, head, what))
    };
    let done: fetch::StreamEnd = Box::new(move |outcome| {
        let mut task = LinkDoneTask::new(w, token, id, Arc::new(Mutex::new(Some(outcome))));
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the end of a link's fetch");
        }
    });
    match fetch::stream(&link, "*/*", on_streamed, done) {
        Ok(request) => with_shell(|s| {
            if let Some(Link::Fetching {
                id: current,
                request: slot,
                ..
            }) = menu_mut(s, w, token).map(|m| &mut m.link)
                && *current == id
            {
                *slot = Some(request);
            }
        }),
        Err(e) => fail_link(w, token, uploads::LinkProblem::Failed(e).to_string()),
    }
}

/// Takes in what arrived for fetch `id`; `false` stops it.
fn streamed(
    w: WindowId,
    token: u32,
    id: u32,
    link: &str,
    accept: &uploads::Accept,
    head: &fetch::Head,
    what: fetch::Streamed,
) -> bool {
    // Redirects and errors carry no file: their end decides.
    if head.status != 200 {
        return true;
    }
    let mut job = None;
    let mut update = false;
    let keep = with_shell(|s| {
        let Some(Link::Fetching {
            id: current,
            received,
            total,
            dir,
            problem,
            named,
            sent_at,
            ..
        }) = menu_mut(s, w, token).map(|m| &mut m.link)
        else {
            return false;
        };
        if *current != id || problem.is_some() {
            return false;
        }
        let refuse = |problem: &mut Option<uploads::LinkProblem>, why| {
            *problem = Some(why);
            false
        };
        if !*named {
            if let Err(why) = uploads::check_size(head.length) {
                return refuse(problem, why);
            }
            *total = head.length;
        }
        match what {
            fetch::Streamed::Progress(bytes) => {
                if bytes > uploads::MAX_LINK_BYTES {
                    return refuse(problem, uploads::LinkProblem::TooLarge);
                }
                *received = bytes;
                if sent_at.elapsed().as_millis() >= PROGRESS_EVERY_MS {
                    *sent_at = Instant::now();
                    update = true;
                }
                true
            }
            fetch::Streamed::Data(chunk) => {
                if *named {
                    job = Some(Job::Write {
                        id,
                        bytes: chunk.to_vec(),
                    });
                    return true;
                }
                let mime = (!head.mime.is_empty()).then_some(head.mime.as_str());
                match uploads::file_name(link, head.disposition.as_deref(), mime, accept) {
                    Ok(name) => {
                        *named = true;
                        job = Some(Job::Create {
                            id,
                            dir: dir.clone(),
                            name,
                            first: chunk.to_vec(),
                        });
                        true
                    }
                    Err(why) => refuse(problem, why),
                }
            }
        }
    });
    if let Some(job) = job
        && let Err(e) = queue_job(job)
    {
        eprintln!("error: cannot write a file fetched for a page: {e}");
        return false;
    }
    if update {
        schedule(LinkProgressTask::new(w, token), 0);
    }
    keep
}

wrap_task! {
    struct LinkProgressTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            send_upload_menu(self.window, self.token);
        }
    }
}

wrap_task! {
    struct LinkDoneTask {
        window: WindowId,
        token: u32,
        id: u32,
        outcome: Arc<Mutex<Option<Result<fetch::Head, String>>>>,
    }

    impl Task {
        fn execute(&self) {
            let outcome = self.outcome.lock().ok().and_then(|mut o| o.take());
            if let Some(outcome) = outcome {
                link_done(self.window, self.token, self.id, outcome);
            }
        }
    }
}

/// Fetch `id` of menu `token` ended: a redirect is followed, a refusal or failure shown,
/// a complete file finished on the `uploads` thread and then handed over.
fn link_done(w: WindowId, token: u32, id: u32, outcome: Result<fetch::Head, String>) {
    let current = with_shell(|s| match menu(s, w, token).map(|m| &m.link) {
        Some(Link::Fetching {
            id: current,
            link,
            hops,
            dir,
            problem,
            named,
            ..
        }) if *current == id => Some((link.clone(), *hops, dir.clone(), problem.clone(), *named)),
        _ => None,
    });
    let Some((link, hops, dir, problem, named)) = current else {
        // Replaced or closed meanwhile: whatever was written goes.
        let _ = queue_job(Job::Abort { id });
        return;
    };
    let failed = |why: String| {
        let _ = queue_job(Job::Abort { id });
        fail_link(w, token, why);
    };
    if let Some(problem) = problem {
        return failed(problem.to_string());
    }
    let head = match outcome {
        Ok(head) => head,
        Err(e) => return failed(uploads::LinkProblem::Failed(e).to_string()),
    };
    if (300..400).contains(&head.status) {
        let _ = queue_job(Job::Abort { id });
        match uploads::redirect(&link, head.location.as_deref().unwrap_or_default(), hops) {
            Ok(next) => start_link(w, token, next, hops + 1),
            Err(problem) => fail_link(w, token, problem.to_string()),
        }
        return;
    }
    if head.status != 200 {
        return failed(uploads::LinkProblem::Status(head.status).to_string());
    }
    if !named {
        // An empty file: named now.
        let accept = with_shell(|s| menu(s, w, token).map(|m| m.accept.clone()));
        let Some(accept) = accept else { return };
        let mime = (!head.mime.is_empty()).then_some(head.mime.as_str());
        match uploads::file_name(&link, head.disposition.as_deref(), mime, &accept) {
            Ok(name) => {
                if let Err(e) = queue_job(Job::Create {
                    id,
                    dir,
                    name,
                    first: Vec::new(),
                }) {
                    return failed(uploads::LinkProblem::Failed(e).to_string());
                }
            }
            Err(problem) => return failed(problem.to_string()),
        }
    }
    if let Err(e) = queue_job(Job::Finish {
        id,
        window: w,
        token,
    }) {
        failed(uploads::LinkProblem::Failed(e).to_string());
    }
}

/// The file of fetch `id` is on disk at `path` (in its directory `dir`), or could not
/// be written.
fn link_written(w: WindowId, token: u32, id: u32, written: Written) {
    let current = with_shell(
        |s| matches!(menu(s, w, token).map(|m| &m.link), Some(Link::Fetching { id: current, .. }) if *current == id),
    );
    match (current, written) {
        (true, Ok((path, dir))) => hand_over(w, token, path, Some(dir)),
        (false, Ok((_, dir))) => remove_dir(dir),
        (true, Err(e)) => {
            eprintln!("error: cannot write a file fetched for a page: {e}");
            fail_link(w, token, uploads::LinkProblem::Failed(e).to_string());
        }
        (false, Err(_)) => {}
    }
}

/// Shows why the link gave the page no file.
fn fail_link(w: WindowId, token: u32, why: String) {
    let earlier = with_shell(|s| {
        menu_mut(s, w, token).map(|m| std::mem::replace(&mut m.link, Link::Failed(why)))
    });
    if let Some(earlier) = earlier {
        abandon_link(earlier);
    }
    send_upload_menu(w, token);
}

/// Stops the link being fetched for menu `token`.
fn stop_link(w: WindowId, token: u32) {
    let earlier =
        with_shell(|s| menu_mut(s, w, token).map(|m| std::mem::replace(&mut m.link, Link::Idle)));
    if let Some(earlier) = earlier {
        abandon_link(earlier);
    }
}

/// Cancels a fetch that is no longer wanted and drops what it wrote. Called with the
/// shell not borrowed: cancelling can complete the request at once.
fn abandon_link(link: Link) {
    if let Link::Fetching { id, request, .. } = link {
        if let Some(request) = request {
            request.cancel();
        }
        let _ = queue_job(Job::Abort { id });
    }
}

/// Work of the `uploads` thread: checking files and writing fetched ones.
enum Job {
    /// Which recent downloads still exist, for menu `token`.
    Recent {
        window: WindowId,
        token: u32,
        finished: Vec<(u32, String, PathBuf, Option<Session>)>,
        session: Session,
        accept: uploads::Accept,
    },
    /// Create the file `name` of fetch `id` in its directory `dir`, with its first bytes.
    Create {
        id: u32,
        dir: PathBuf,
        name: String,
        first: Vec<u8>,
    },
    Write {
        id: u32,
        bytes: Vec<u8>,
    },
    /// The fetch is complete: close the file and hand it to menu `token`.
    Finish {
        id: u32,
        window: WindowId,
        token: u32,
    },
    /// Drop fetch `id` and its directory.
    Abort {
        id: u32,
    },
    Remove(PathBuf),
    /// Remove leftovers (`sweep_uploads`).
    Sweep {
        profile: Option<PathBuf>,
    },
}

/// A value a task takes once (`wrap_task!` fields must be `Clone`).
type Handed<T> = Arc<Mutex<Option<T>>>;

/// A fetched file on disk: its path and its directory.
type Written = Result<(PathBuf, PathBuf), String>;

/// The `uploads` thread's queue, started by the first job.
static JOBS: Mutex<Option<std::sync::mpsc::Sender<Job>>> = Mutex::new(None);

fn queue_job(job: Job) -> Result<(), String> {
    let mut jobs = JOBS
        .lock()
        .map_err(|_| "the uploads thread's lock is poisoned".to_string())?;
    if jobs.is_none() {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("uploads".into())
            .spawn(move || {
                let mut files = HashMap::new();
                for job in receiver {
                    run_job(job, &mut files);
                }
            })
            .map_err(|e| format!("cannot start the uploads thread: {e}"))?;
        *jobs = Some(sender);
    }
    jobs.as_ref()
        .and_then(|j| j.send(job).ok())
        .ok_or_else(|| "the uploads thread has stopped".to_string())
}

/// A file being written on the `uploads` thread.
struct Writing {
    /// `None` when it could not be created.
    file: Option<std::fs::File>,
    dir: PathBuf,
    path: PathBuf,
    /// The first write error; the file is then refused.
    error: Option<String>,
}

fn run_job(job: Job, files: &mut HashMap<u32, Writing>) {
    use std::io::Write as _;
    match job {
        Job::Recent {
            window,
            token,
            finished,
            session,
            accept,
        } => {
            let list: Vec<uploads::Finished> = finished
                .iter()
                .map(|(id, name, path, session)| uploads::Finished {
                    id: *id,
                    name,
                    path,
                    session: *session,
                })
                .collect();
            let recent = uploads::recent_downloads(&list, session, &accept, Path::is_file);
            let named = recent
                .into_iter()
                .map(|(id, path)| {
                    let name = finished
                        .iter()
                        .find(|f| f.0 == id)
                        .map(|f| f.1.clone())
                        .unwrap_or_default();
                    (name, path)
                })
                .collect();
            let mut task = RecentTask::new(window, token, Arc::new(Mutex::new(Some(named))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the upload menu's recent downloads");
            }
        }
        Job::Create {
            id,
            dir,
            name,
            first,
        } => {
            let path = dir.join(&name);
            let created = create_private_dir(&dir).and_then(|()| {
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                options
                    .open(&path)
                    .map_err(|e| format!("cannot create {}: {e}", path.display()))
            });
            match created {
                Ok(mut file) => {
                    let error = file
                        .write_all(&first)
                        .err()
                        .map(|e| format!("cannot write {}: {e}", path.display()));
                    files.insert(
                        id,
                        Writing {
                            file: Some(file),
                            dir,
                            path,
                            error,
                        },
                    );
                }
                // Kept as a failed file, so that its end reports why.
                Err(e) => {
                    files.insert(
                        id,
                        Writing {
                            file: None,
                            dir,
                            path,
                            error: Some(e),
                        },
                    );
                }
            }
        }
        Job::Write { id, bytes } => {
            if let Some(w) = files.get_mut(&id).filter(|w| w.error.is_none())
                && let Some(file) = w.file.as_mut()
                && let Err(e) = file.write_all(&bytes)
            {
                w.error = Some(format!("cannot write {}: {e}", w.path.display()));
            }
        }
        Job::Finish { id, window, token } => {
            let written = match files.remove(&id) {
                None => Err("the file was never started".to_string()),
                Some(w) => {
                    let synced = match (w.error, &w.file) {
                        (Some(e), _) => Err(e),
                        (None, None) => Err(format!("cannot create {}", w.path.display())),
                        (None, Some(file)) => file
                            .sync_all()
                            .map_err(|e| format!("cannot write {}: {e}", w.path.display())),
                    };
                    drop(w.file);
                    match synced {
                        Ok(()) => Ok((w.path, w.dir)),
                        Err(e) => {
                            remove_logged(&w.dir);
                            Err(e)
                        }
                    }
                }
            };
            let mut task =
                LinkWrittenTask::new(window, token, id, Arc::new(Mutex::new(Some(written))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a fetched file to the upload menu");
            }
        }
        Job::Abort { id } => {
            if let Some(w) = files.remove(&id) {
                drop(w.file);
                remove_logged(&w.dir);
            }
        }
        Job::Remove(dir) => remove_logged(&dir),
        Job::Sweep { profile } => {
            if let Some(profile) = profile {
                remove_logged(&profile);
            }
            if let Some(root) = private_root().as_deref().and_then(Path::parent) {
                sweep_dead_processes(root);
            }
        }
    }
}

/// Removes `dir` and everything in it; a missing directory is fine.
fn remove_logged(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!(
            "warning: cannot remove a file fetched for a page in {}: {e}",
            dir.display()
        ),
    }
}

/// Removes the private directories of browser processes that no longer run (a crash
/// left them); this process's own is kept.
fn sweep_dead_processes(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let own = std::process::id().to_string();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let alive = Path::new("/proc").join(&name).exists();
        if name != own && name.bytes().all(|b| b.is_ascii_digit()) && !alive {
            remove_logged(&entry.path());
        }
    }
}

/// Creates `dir` and its parents, readable by the user alone.
pub(super) fn create_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))
}

wrap_task! {
    struct RecentTask {
        window: WindowId,
        token: u32,
        recent: Handed<Vec<(String, PathBuf)>>,
    }

    impl Task {
        fn execute(&self) {
            let recent = self.recent.lock().ok().and_then(|mut r| r.take()).unwrap_or_default();
            let (w, token) = (self.window, self.token);
            let sent = with_shell(|s| {
                let menu = menu_mut(s, w, token)?;
                menu.recent = Some(recent.into_iter().map(|(name, path)| Recent { name, path }).collect());
                Some(menu.sent)
            });
            match sent {
                Some(true) => send_upload_menu(w, token),
                Some(false) => open_when_ready(w, token, false),
                None => {}
            }
        }
    }
}

wrap_task! {
    struct LinkWrittenTask {
        window: WindowId,
        token: u32,
        id: u32,
        written: Handed<Written>,
    }

    impl Task {
        fn execute(&self) {
            let written = self.written.lock().ok().and_then(|mut w| w.take());
            if let Some(written) = written {
                link_written(self.window, self.token, self.id, written);
            }
        }
    }
}
