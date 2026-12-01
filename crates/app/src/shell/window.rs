//! Window layout: the page area, the top bar, the veil, corner masks and overlays.

use super::*;

/// Starts renderer placement and memory measurement, which the memory budget needs.
/// Without a monitor the governor still freezes background tabs but never compresses
/// or discards them.
#[cfg(target_os = "linux")]
pub(super) fn memory_monitor() -> Option<Monitor> {
    if let Some(scope) = scope::current()
        && let Err(e) = scope::spawn_placement(scope)
    {
        eprintln!("warning: {e}; renderers stay in the browser's cgroup");
    }
    match memstat::spawn(MEMORY_SAMPLE_INTERVAL) {
        Ok(monitor) => Some(monitor),
        Err(e) => {
            eprintln!("warning: {e}; the memory budget is disabled");
            None
        }
    }
}

/// The memory budget relies on cgroups, `memory.reclaim` and zram, which only Linux
/// has; elsewhere the feature does not exist rather than being reported as missing.
#[cfg(not(target_os = "linux"))]
pub(super) fn memory_monitor() -> Option<Monitor> {
    None
}

/// Stands in for `memstat::Monitor` where there is no memory budget. It has no values,
/// so the compiler knows the code that uses a monitor never runs there.
#[cfg(not(target_os = "linux"))]
pub(super) enum Monitor {}

#[cfg(not(target_os = "linux"))]
impl Monitor {
    pub(super) fn request_reclaim(&self, _bytes: u64, _renderers: HashSet<u32>) {
        match *self {}
    }

    pub(super) fn governed(&self) -> Option<u64> {
        match *self {}
    }

    pub(super) fn reclaim_available(&self) -> bool {
        match *self {}
    }
}

/// Opens `dir` in the desktop's file manager. Only directories the browser owns are
/// passed here, never a downloaded file, so nothing downloaded is ever executed.
#[cfg(target_os = "linux")]
pub(super) fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // `spawn` returns once the process starts; the file manager runs on its own.
    std::process::Command::new("xdg-open")
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open {} with xdg-open: {e}", dir.display()))
}

/// Opens `dir` in Explorer. Only directories the browser owns are passed here, never a
/// downloaded file, so nothing downloaded is ever executed.
#[cfg(windows)]
pub(super) fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::process::Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open {} with explorer.exe: {e}", dir.display()))
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(super) fn open_directory(_dir: &std::path::Path) -> Result<(), String> {
    Err(format!(
        "showing downloads is not supported on {}",
        std::env::consts::OS
    ))
}

/// The XDG download directory, reading the xdg-user-dirs configuration if present.
#[cfg(not(windows))]
pub(super) fn download_directory() -> Result<std::path::PathBuf, String> {
    let env = |k: &str| std::env::var(k).ok();
    let config_home = env("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let user_dirs =
        config_home.and_then(|c| std::fs::read_to_string(c.join("user-dirs.dirs")).ok());
    downloads::directory(env, user_dirs.as_deref()).ok_or_else(|| "HOME is not set".to_string())
}

/// The user's Downloads folder.
#[cfg(windows)]
pub(super) fn download_directory() -> Result<std::path::PathBuf, String> {
    downloads::windows_downloads_folder()
}

pub(super) fn data_url(html: &str) -> String {
    let encoded = CefString::from(&base64_encode(Some(html.as_bytes()))).to_string();
    format!("data:text/html;charset=utf-8;base64,{encoded}")
}

/// The margins of the page area: on the side away from the sidebar, at the bottom and,
/// without the top bar, at the top. The sidebar and the top bar bring their own gap.
pub(super) fn page_margins(side: SidebarSide, top_bar: bool) -> surface::Margins {
    let (left, right) = match side {
        SidebarSide::Left => (0, PAGE_MARGIN),
        SidebarSide::Right => (PAGE_MARGIN, 0),
    };
    surface::Margins {
        top: if top_bar { 0 } else { PAGE_MARGIN },
        left,
        bottom: PAGE_MARGIN,
        right,
    }
}

/// The layout of the page area: pages side by side (one at a time, or two in split view
/// with a gap between), inside `margins`.
pub(super) fn page_layout(margins: surface::Margins) -> BoxLayoutSettings {
    BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: PAGE_MARGIN,
        cross_axis_alignment: AxisAlignment::STRETCH,
        inside_border_insets: Insets {
            top: margins.top,
            left: margins.left,
            bottom: margins.bottom,
            right: margins.right,
        },
        ..Default::default()
    }
}

/// Lays out the window: the sidebar UI view on one side, and the page column (the top
/// bar when shown, above the content panel with the pages) filling the rest. The top
/// bar spans the page column rather than the whole window: the sidebar keeps its full
/// height, moving the sidebar to the other side only reorders the window's two
/// children, and the sidebar view is untouched when the top bar comes or goes.
pub(super) fn build_window(window: &mut Window, start_url: &str) -> Result<(), String> {
    let horizontal = BoxLayoutSettings {
        horizontal: 1,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let vertical = BoxLayoutSettings {
        horizontal: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    View::from(&*window).set_background_color(background());
    // A column: the top bar (added when the UI page opens it, see `adopt_top_bar`) across
    // the whole width, and below it a row with the sidebar and the pages.
    let window_layout = window
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the window layout")?;
    let row = panel_create(Some(&mut ColumnPanelDelegate::new()))
        .ok_or("cannot create the sidebar and page row")?;
    let layout = row
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the sidebar and page row's layout")?;
    let mut row_as_view = View::from(&row);
    window.add_child_view(Some(&mut row_as_view));
    window_layout.set_flex_for_view(Some(&mut row_as_view), 1);

    let ui_url = with_shell(|s| s.ui_url.clone());
    let mut extra = dictionary_value_create().ok_or("cannot create the UI marker")?;
    extra.set_bool(Some(&CefString::from(UI_BROWSER_KEY)), 1);
    let mut ui_client = UiClient::new();
    let mut ui_delegate = UiViewDelegate::new();
    let ui_view = browser_view_create(
        Some(&mut ui_client),
        Some(&CefString::from(ui_url.as_str())),
        Some(&BrowserSettings {
            // Paint the window background until the UI page renders, instead of white.
            background_color: background(),
            // The UI page may write the clipboard without a click of its own, so menu
            // entries such as "Copy link address" work from native menus too, and read it
            // with `execCommand("paste")` for the sidebar's clipboard gesture. The page is
            // a data: URL, not a secure context, so the asynchronous Clipboard API does
            // not exist there, and Chromium hands it the clipboard's contents only while
            // it handles the user's own input. Tabs keep the defaults, which refuse both.
            javascript_access_clipboard: State::ENABLED,
            javascript_dom_paste: State::ENABLED,
            ..Default::default()
        }),
        Some(&mut extra),
        None,
        Some(&mut ui_delegate),
    )
    .ok_or("cannot create the UI view")?;
    let mut ui_as_view = View::from(&ui_view);
    row.add_child_view(Some(&mut ui_as_view));
    layout.set_flex_for_view(Some(&mut ui_as_view), 0);

    let column = panel_create(Some(&mut ColumnPanelDelegate::new()))
        .ok_or("cannot create the page column")?;
    let column_layout = column
        .set_to_box_layout(Some(&vertical))
        .ok_or("cannot set the page column layout")?;
    let mut column_as_view = View::from(&column);
    row.add_child_view(Some(&mut column_as_view));
    layout.set_flex_for_view(Some(&mut column_as_view), 1);

    let mut panel_delegate = ContentPanelDelegate::new();
    let content =
        panel_create(Some(&mut panel_delegate)).ok_or("cannot create the content panel")?;
    let side = with_shell(|s| s.sidebar_side);
    let margins = page_margins(side, false);
    let content_layout = content
        .set_to_box_layout(Some(&page_layout(margins)))
        .ok_or("cannot set the content layout")?;
    let stage =
        panel_create(Some(&mut StagePanelDelegate::new())).ok_or("cannot create the page area")?;
    let stage_layout = stage
        .set_to_box_layout(Some(&horizontal))
        .ok_or("cannot set the page area's layout")?;
    let mut stage_as_view = View::from(&stage);
    stage_as_view.set_background_color(background());
    column.add_child_view(Some(&mut stage_as_view));
    column_layout.set_flex_for_view(Some(&mut stage_as_view), 1);
    let mut content_as_view = View::from(&content);
    content_as_view.set_background_color(background());
    stage.add_child_view(Some(&mut content_as_view));
    stage_layout.set_flex_for_view(Some(&mut content_as_view), 1);
    with_shell(|s| {
        s.stage = Some(stage.clone());
        s.stage_layout = Some(stage_layout.clone());
    });
    if with_shell(|s| s.throwaway)
        && let Err(e) = create_dock(&stage, &stage_layout)
    {
        eprintln!("error: {e}; developer tools are not available");
    }

    with_shell(|s| {
        s.window = Some(window.clone());
        s.row = Some(row.clone());
        s.column = Some(column);
        s.content = Some(content);
        s.content_layout = Some(content_layout);
        s.dock.margins = Some(margins);
        s.ui_view = Some(ui_view);
    });
    if side == SidebarSide::Right {
        // -1: the last place.
        row.reorder_child_view(Some(&mut ui_as_view), -1);
    }

    if with_shell(|s| s.dock.panel.is_some()) {
        // The dock's margins follow the page area's.
        set_stage_layout();
    }
    new_tab(start_url, Open::Normal, None)
}

/// Applies the layout settings: the sidebar's side, the top bar shown or hidden, and
/// the page margins that go with them. The pages and their corners follow in the next
/// layout (see `ContentPanelDelegate`).
pub(super) fn apply_layout() {
    let (window, row, ui_view, content, top_bar, side) = with_shell(|s| {
        (
            s.window.clone(),
            s.row.clone(),
            s.ui_view.clone(),
            s.content.clone(),
            s.top_bar.clone(),
            s.sidebar_side,
        )
    });
    let (Some(window), Some(row), Some(_)) = (window, row, content) else {
        return;
    };
    if let Some(ui_view) = ui_view {
        let index = match side {
            SidebarSide::Left => 0,
            // -1: the last place.
            SidebarSide::Right => -1,
        };
        row.reorder_child_view(Some(&mut View::from(&ui_view)), index);
    }
    // The top bar is the window's title bar: always shown, with the address field in it
    // or in the sidebar (`AddressBar`).
    if let Some(bar) = &top_bar {
        View::from(bar).set_visible(1);
    }
    window.layout();
    set_page_margins(true);
    if with_shell(|s| s.dock.panel.is_some()) {
        // The dock's margins follow the page area's.
        set_stage_layout();
    }
}

/// The page area's margins without the dock.
pub(super) fn base_margins(s: &Shell) -> surface::Margins {
    page_margins(s.sidebar_side, s.top_bar.is_some())
}

/// The page area's margins now: none on the side of the dock while it is in the
/// layout, where its splitter makes the gap.
pub(super) fn margins_now(s: &Shell) -> surface::Margins {
    let base = base_margins(s);
    if !(s.dock.open || s.dock.motion.is_some()) {
        return base;
    }
    match s.dock.side {
        DockSide::Right => surface::Margins { right: 0, ..base },
        DockSide::Bottom => surface::Margins { bottom: 0, ..base },
    }
}

/// Lays out the pages inside the page area's margins (see `margins_now`): `always`, or
/// only when the margins changed. A box layout's margins are fixed when it is made, so
/// a new one replaces it; flex weights belong to the layout, and `layout_pages` sets
/// them again for the pages on screen.
pub(super) fn set_page_margins(always: bool) {
    let (content, margins, changed) = with_shell(|s| {
        let margins = margins_now(s);
        (s.content.clone(), margins, s.dock.margins != Some(margins))
    });
    let Some(content) = content.filter(|_| changed || always) else {
        return;
    };
    if changed {
        match content.set_to_box_layout(Some(&page_layout(margins))) {
            Some(layout) => with_shell(|s| {
                s.content_layout = Some(layout);
                s.dock.margins = Some(margins);
            }),
            None => {
                eprintln!("error: cannot set the page layout; the margins stay as they were")
            }
        }
    }
    layout_pages();
}

/// Asks the UI page to open its top bar when the address bar is set to the top and
/// there is none yet. Chromium lets a page open a window only during a user gesture
/// (the popup blocker; lifting it would lift it for web pages too), and the bar must
/// also open at startup, when the user did nothing. The request therefore runs as a
/// gesture through DevTools, which here only the browser process can use; the answer
/// is checked in `UiDevToolsObserver`.
pub(super) fn ensure_top_bar() {
    let (ui, needed) = with_shell(|s| {
        let needed = s.top_bar.is_none() && s.top_bar_request.is_none();
        (s.ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openTopBar()") {
        Ok(id) => with_shell(|s| s.top_bar_request = Some(id)),
        Err(e) => eprintln!("error: cannot ask the browser UI to open the top bar: {e}"),
    }
}

/// Runs `expression` in the UI page through DevTools as a user gesture and returns the
/// message id its result arrives with (in `UiDevToolsObserver`).
pub(super) fn evaluate_as_gesture(ui: &Browser, expression: &str) -> Result<i32, String> {
    let host = ui.host().ok_or("no host for the browser UI")?;
    let mut params = dictionary_value_create().ok_or("cannot create DevTools parameters")?;
    params.set_string(
        Some(&CefString::from("expression")),
        Some(&CefString::from(expression)),
    );
    params.set_bool(Some(&CefString::from("userGesture")), 1);
    params.set_bool(Some(&CefString::from("returnByValue")), 1);
    let id = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Runtime.evaluate")),
        Some(&mut params),
    );
    if id == 0 {
        return Err("DevTools refused the request".to_string());
    }
    Ok(id)
}

/// Asks the UI page to open the surface it draws menus and dropdowns on, once, as soon
/// as it is ready, so that no menu waits for a window to open (see `adopt_surface`).
pub(super) fn ensure_surface() {
    let (ui, needed) = with_shell(|s| {
        let needed =
            s.surface_browser.is_none() && s.surface.is_none() && s.surface_request.is_none();
        (s.ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openSurface()") {
        Ok(id) => with_shell(|s| s.surface_request = Some(id)),
        Err(e) => eprintln!(
            "warning: cannot ask the browser UI to open its menu surface: {e}; menus are native"
        ),
    }
}

/// Puts the surface the UI page opened (`window.open`, allowed only for it by
/// `UiLifeSpanHandler::on_before_popup`) in an overlay over the window, hidden until a
/// menu or dropdown is shown. As a popup of the UI page it shares the UI's renderer
/// process, and the UI page draws into its document directly. Browser views cannot be
/// transparent, so what the surface covers is painted under the menu from snapshots.
pub(super) fn adopt_surface(popup: &BrowserView) -> Result<(), String> {
    let window = with_shell(|s| s.window.clone()).ok_or("the window is not ready")?;
    let overlay = window
        .add_overlay_view(Some(&mut View::from(popup)), DockingMode::CUSTOM, 1)
        .ok_or("cannot add the surface overlay")?;
    overlay.set_bounds(Some(&RESTING));
    overlay.set_visible(1);
    // Out of the focus order until a menu takes the focus (`show_surface`).
    if let Some(view) = overlay.contents_view() {
        view.set_focusable(0);
    }
    with_shell(|s| s.surface = Some(overlay));
    add_veil(&window);
    Ok(())
}

/// Adds the veil: an overlay above the surface showing, for the few frames after the
/// surface moves onto the window, the same pixels the surface's backdrop has. CEF clips
/// an overlay to the window, so the surface's page gets its size only when it is moved
/// there, and its first frame at that size comes later: until then the window showed
/// the bare window colour over the menu's place (or the previous frame stretched), a
/// visible flick. A label button is the only CEF view that shows an image (see the
/// corner masks); it cannot take the focus and is hidden between uses. Only its overlay
/// controller is kept (see `CornerMask`).
pub(super) fn add_veil(window: &Window) {
    let veil = (|| {
        let button = label_button_create(Some(&mut VeilButtonDelegate::new()), None)?;
        button.set_ink_drop_enabled(0);
        let mut view = View::from(&button);
        // No border: the image must fill the overlay exactly.
        view.set_insets(Some(&Insets::default()));
        view.set_focusable(0);
        let overlay = window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)?;
        overlay.set_visible(0);
        Some(overlay)
    })();
    if veil.is_none() {
        eprintln!("warning: cannot add the menu surface's veil; menus may flicker as they open");
    }
    let old = with_shell(|s| std::mem::replace(&mut s.veil, veil));
    if let Some(old) = old {
        old.destroy();
    }
}

/// Shows the veil over `cover` with `jpeg` (the backdrop the UI page drew for it), so
/// that the surface moving there shows nothing else until it has drawn at its size.
/// `false` when there is no veil or the image is not one of `cover` at `scale`.
pub(super) fn show_veil(token: u32, cover: &surface::Area, jpeg: &str, scale: f32) -> bool {
    let Some(veil) = with_shell(|s| s.veil.clone()) else {
        return false;
    };
    let shown = (|| {
        let data = jpeg
            .strip_prefix("data:image/jpeg;base64,")
            .ok_or("not a JPEG data URL")?;
        if data.len() > VEIL_MAX_LEN {
            return Err("too large".to_string());
        }
        let bytes = base64_decode(Some(&CefString::from(data))).ok_or("not base64")?;
        let mut jpeg = vec![0; bytes.size()];
        bytes.data(Some(&mut jpeg), 0);
        let size = surface::jpeg_size(&jpeg).ok_or("not a JPEG")?;
        if !surface::snapshot_fits(size, cover, scale) {
            return Err(format!(
                "{}x{} pixels for {}x{} DIP at scale {scale}",
                size.0, size.1, cover.width, cover.height
            ));
        }
        let mut image = image_create().ok_or("cannot create an image")?;
        if image.add_jpeg(scale, Some(&jpeg)) == 0 {
            return Err("cannot decode the image".to_string());
        }
        let button = veil
            .contents_view()
            .and_then(|v| v.as_button())
            .and_then(|b| b.as_label_button())
            .ok_or("the veil has no button")?;
        for state in [
            ButtonState::NORMAL,
            ButtonState::HOVERED,
            ButtonState::PRESSED,
            ButtonState::DISABLED,
        ] {
            button.set_image(state, Some(&mut image));
        }
        let size = Size {
            width: cover.width,
            height: cover.height,
        };
        button.set_minimum_size(Some(&size));
        button.set_maximum_size(Some(&size));
        Ok::<_, String>(())
    })();
    if let Err(e) = shown {
        eprintln!(
            "warning: cannot show the menu surface's veil: {e}; the menu may flicker as it opens"
        );
        return false;
    }
    veil.set_bounds(Some(&Rect {
        x: cover.x,
        y: cover.y,
        width: cover.width,
        height: cover.height,
    }));
    veil.set_visible(1);
    with_shell(|s| s.veil_token = Some(token));
    schedule(VeilDeadlineTask::new(token), VEIL_DEADLINE_MS);
    true
}

/// Hides the veil (of use `token` only, if given) and drops its image, which shows page
/// pixels.
pub(super) fn hide_veil(token: Option<u32>) {
    let veil = with_shell(|s| {
        if token.is_some() && s.veil_token != token {
            return None;
        }
        s.veil_token = None;
        s.veil.clone()
    });
    let Some(veil) = veil else { return };
    veil.set_visible(0);
    let button = veil
        .contents_view()
        .and_then(|v| v.as_button())
        .and_then(|b| b.as_label_button());
    if let Some(button) = button {
        for state in [
            ButtonState::NORMAL,
            ButtonState::HOVERED,
            ButtonState::PRESSED,
            ButtonState::DISABLED,
        ] {
            button.set_image(state, None);
        }
    }
}

wrap_task! {
    pub(super) struct VeilDeadlineTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            if with_shell(|s| s.veil_token == Some(self.token)) {
                eprintln!(
                    "warning: the menu surface did not report its first frame within {VEIL_DEADLINE_MS} ms; it is shown as it is"
                );
                hide_veil(Some(self.token));
            }
        }
    }
}

wrap_button_delegate! {
    pub(super) struct VeilButtonDelegate {}

    impl ViewDelegate {}

    impl ButtonDelegate {}
}

/// Whether tab `id` is on screen (the active tab or the other split page).
pub(super) fn is_shown_tab(id: TabId) -> bool {
    with_shell(|s| s.tabs.active() == Some(id) || s.split == Some(id))
}

/// Gives the keyboard focus back to where a menu was opened.
pub(super) fn focus_opener(opener: Opener) {
    let view = with_shell(|s| match opener {
        Opener::Ui => s.ui_view.as_ref().map(View::from),
        Opener::TopBar => s.top_bar.as_ref().map(View::from),
        Opener::Tab(id) => s.entries.get(&id)?.view.as_ref().map(View::from),
        Opener::Divider => None,
    });
    if let Some(view) = view {
        view.request_focus();
    }
}

/// Closes the open menu, if any, without a choice: what it was opened over changed
/// (another tab, a navigation, a new window size, the settings).
pub(super) fn dismiss_menu() {
    let token = with_shell(|s| s.menu.as_ref().filter(|m| m.open).map(|m| m.token));
    if let Some(token) = token {
        close_menu(token, false);
    }
    // A site card covers the same views from the same snapshots, so it closes for the
    // same reasons.
    dismiss_card();
    passwords::page_changed();
}

/// Puts the top bar the UI page opened (`window.open`, allowed only for it by
/// `UiLifeSpanHandler::on_before_popup`) above the pages. As a popup of the UI page it
/// shares the UI's renderer process instead of starting one, and the UI page draws
/// into its document directly: one script and one state for both regions.
pub(super) fn adopt_top_bar(popup: &BrowserView) -> Result<(), String> {
    let window = with_shell(|s| s.window.clone()).ok_or("the window is not ready")?;
    let mut view = View::from(popup);
    // Across the whole window above the sidebar and the pages, at its preferred height
    // (flex 0).
    window.add_child_view_at(Some(&mut view), 0);
    with_shell(|s| s.top_bar = Some(popup.clone()));
    apply_layout();
    Ok(())
}

/// Gives the window the placeholder icon (see `icon`). Without it the desktop shows a
/// generic one, so a failure is only a warning.
pub(super) fn set_app_icon(window: &Window) {
    let Some(mut image) = image_create() else {
        eprintln!("warning: cannot create the window icon");
        return;
    };
    let pixels = icon::empty_square(4, 6, 12);
    // SIZE is a small constant, so it fits in i32.
    let size = icon::SIZE as i32;
    if image.add_bitmap(
        1.0,
        size,
        size,
        ColorType::RGBA_8888,
        AlphaType::POSTMULTIPLIED,
        Some(&pixels),
    ) == 0
    {
        eprintln!("warning: cannot build the window icon");
        return;
    }
    window.set_window_icon(Some(&mut image));
    window.set_window_app_icon(Some(&mut image));
}

/// Scale factors the corner images are drawn for; CEF picks the closest one.
pub(super) const MASK_SCALES: [f32; 2] = [1.0, 2.0];

/// The corner image for `corner` in the current window colour, at every scale in
/// `MASK_SCALES`, or `None` if CEF cannot build it.
pub(super) fn corner_image(corner: Corner) -> Option<Image> {
    let image = image_create()?;
    for scale in MASK_SCALES {
        // PAGE_RADIUS is a small positive constant, so the scaled size fits in usize.
        let size = (PAGE_RADIUS as f32 * scale).round() as usize;
        let pixels = corners::mask_pixels(size, corner, background());
        // `size` is at most 2 * PAGE_RADIUS, so it fits in i32.
        let side = size as i32;
        if image.add_bitmap(
            scale,
            side,
            side,
            ColorType::RGBA_8888,
            AlphaType::POSTMULTIPLIED,
            Some(&pixels),
        ) == 0
        {
            return None;
        }
    }
    Some(image)
}

/// Shows `corner`'s image in the current window colour in every state of `button`, so
/// hovering or pressing the mask does not change it.
pub(super) fn paint_corner(button: &LabelButton, corner: Corner) {
    let Some(mut image) = corner_image(corner) else {
        eprintln!("warning: cannot build a page corner image; the corner stays as it was");
        return;
    };
    for state in [
        ButtonState::NORMAL,
        ButtonState::HOVERED,
        ButtonState::PRESSED,
        ButtonState::DISABLED,
    ] {
        button.set_image(state, Some(&mut image));
    }
}

/// Covers each page corner with one overlay showing a corner image in the window colour
/// (see `corners`). A label button is the only CEF view that shows an image. Its
/// transparent part still takes the clicks on those few page pixels.
pub(super) fn add_corner_masks(window: &mut Window) -> Result<(), String> {
    let mut masks = Vec::new();
    // One set per page: split view shows two.
    for (page, corner) in (0..2).flat_map(|page| {
        [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ]
        .map(|corner| (page, corner))
    }) {
        masks.push(CornerMask {
            page,
            corner,
            overlay: add_corner_mask(window, corner)?,
        });
    }
    // The bottom corners of the dock's DevTools.
    let mut dock_masks = Vec::new();
    if with_shell(|s| s.dock.panel.is_some()) {
        for corner in [Corner::BottomLeft, Corner::BottomRight] {
            let overlay = add_corner_mask(window, corner)?;
            overlay.set_visible(0);
            dock_masks.push((corner, overlay));
        }
    }
    let content = with_shell(|s| {
        s.corner_masks = masks;
        s.dock.masks = dock_masks;
        s.content.clone()
    });
    if content.is_some() {
        place_corner_masks();
    }
    Ok(())
}

/// Adds the overlay of one corner mask, a label button showing the corner's image.
pub(super) fn add_corner_mask(
    window: &mut Window,
    corner: Corner,
) -> Result<OverlayController, String> {
    let mut delegate = CornerButtonDelegate::new(corner);
    let button =
        label_button_create(Some(&mut delegate), None).ok_or("cannot create a corner mask")?;
    let side = Size {
        width: PAGE_RADIUS,
        height: PAGE_RADIUS,
    };
    button.set_minimum_size(Some(&side));
    button.set_maximum_size(Some(&side));
    button.set_ink_drop_enabled(0);
    let mut view = View::from(&button);
    // No border: the image must fill the overlay exactly.
    view.set_insets(Some(&Insets::default()));
    view.set_focusable(0);
    paint_corner(&button, corner);
    window
        .add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)
        .ok_or_else(|| "cannot add a corner overlay".to_string())
}

/// Moves the corner masks onto the corners of the page. Overlays are positioned in
/// window coordinates; the content panel's offset in the window is taken from screen
/// coordinates (`convert_point_to_window` reports (0, 0) for it in CEF 158).
pub(super) fn place_corner_masks() {
    let (masks, window) = with_shell(|s| (s.corner_masks.clone(), s.window.clone()));
    let Some(window) = window else {
        return;
    };
    let origin = client_origin(&window);
    // Each visible page, left to right, in window coordinates.
    let mut pages: Vec<Rect> = visible_pages()
        .iter()
        .map(|v| {
            let b = v.bounds_in_screen();
            Rect {
                x: b.x - origin.x,
                y: b.y - origin.y,
                ..b
            }
        })
        .collect();
    pages.sort_by_key(|r| r.x);
    for mask in masks {
        let Some(page) = pages.get(mask.page) else {
            mask.overlay.set_visible(0);
            continue;
        };
        let area = corners::Area {
            x: page.x,
            y: page.y,
            width: page.width,
            height: page.height,
        };
        let (x, y) = corners::mask_origin(mask.corner, area, PAGE_RADIUS);
        mask.overlay.set_bounds(Some(&Rect {
            x,
            y,
            width: PAGE_RADIUS,
            height: PAGE_RADIUS,
        }));
        mask.overlay.set_visible(1);
    }
}

/// The page views shown now (the active tab, and the split tab in split view), left to
/// right; none while the settings cover the page area.
pub(super) fn visible_pages() -> Vec<View> {
    let views = with_shell(|s| {
        if s.settings_open {
            return Vec::new();
        }
        let shown = [s.tabs.active(), s.split];
        s.entries
            .iter()
            .filter(|(id, _)| shown.contains(&Some(**id)))
            .filter_map(|(_, e)| e.view.clone())
            .collect::<Vec<BrowserView>>()
    });
    let mut pages: Vec<View> = views
        .iter()
        .map(View::from)
        .filter(|v| v.is_visible() == 1)
        .collect();
    pages.sort_by_key(|v| v.bounds_in_screen().x);
    pages
}

/// Lays out the pages: in split view the left one takes the split ratio, the divider
/// sits in the gap between them; then the corner masks follow the pages.
pub(super) fn layout_pages() {
    let (content, layout, ratio) = with_shell(|s| {
        (
            s.content.clone(),
            s.content_layout.clone(),
            s.split_ratio.unwrap_or(0.5),
        )
    });
    let (Some(content), Some(layout)) = (content, layout) else {
        return;
    };
    let mut pages = visible_pages();
    if let [left, right] = pages.as_mut_slice() {
        // Flex weights out of 1000 split the free width in the ratio.
        let share = (ratio * 1000.0).round() as i32;
        layout.set_flex_for_view(Some(left), share);
        layout.set_flex_for_view(Some(right), 1000 - share);
    } else {
        for page in &mut pages {
            layout.set_flex_for_view(Some(page), 1);
        }
    }
    // Changing a flex weight does not mark the panel for layout; without this the
    // pages keep their widths.
    View::from(&content).invalidate_layout();
    content.layout();
    place_overlays();
}

/// Puts the divider in the gap between split pages and the corner masks on the pages
/// and on the dock. Runs after every layout of the page area (see
/// `ContentPanelDelegate`).
pub(super) fn place_overlays() {
    let (divider, window) =
        with_shell(|s| (s.divider.as_ref().map(|(_, o)| o.clone()), s.window.clone()));
    if let (Some(divider), Some(window), [left, right]) =
        (divider, window, visible_pages().as_slice())
    {
        let origin = client_origin(&window);
        let (l, r) = (left.bounds_in_screen(), right.bounds_in_screen());
        divider.set_bounds(Some(&Rect {
            x: l.x + l.width - origin.x,
            y: l.y - origin.y,
            width: (r.x - (l.x + l.width)).max(1),
            height: l.height,
        }));
        divider.set_visible(1);
    }
    place_corner_masks();
    place_dock_masks();
}
