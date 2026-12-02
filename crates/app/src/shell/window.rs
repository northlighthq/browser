//! The main window: its views, its delegate, and what the desktop sees of it (title, icon,
//! background).
//!
//! The window is a column: the top bar (when the address bar is at the top) above a row of
//! the sidebar (the UI page's view) and the page column. Rearranging the layout only
//! reorders or hides these views; the UI page's view is never recreated.

use super::*;

/// Width of the sidebar UI view (navigation, address bar and tabs), in DIP.
pub(super) const SIDEBAR_WIDTH: i32 = 248;

/// Width of the sidebar in compact mode (icons only), in DIP.
pub(super) const COMPACT_SIDEBAR_WIDTH: i32 = 52;

/// The window draws its own title bar (the top bar, with the window buttons) instead of
/// the system's frame. Windows only: there CEF turns the top bar's draggable regions into
/// the title bar's (moving, snapping, double-click to maximize). On Linux the frame stays
/// the compositor's, which also keeps Wayland's server-side decorations.
pub(super) const FRAMELESS: bool = cfg!(windows);

/// Window background behind the page, as ARGB, in the dark and light themes. They match
/// `--ground` in `ui/src/styles/tokens.css`.
const WINDOW_BACKGROUND: u32 = 0xFF1C_1C1E;

const LIGHT_BACKGROUND: u32 = 0xFFF2_F0EC;

pub(super) const WINDOW_SIZE: Size = Size {
    width: 1280,
    height: 800,
};

/// The light theme is on; the window background follows it (see `background`).
pub(super) static LIGHT_THEME: AtomicBool = AtomicBool::new(false);

/// The window background in the current theme.
pub(super) fn background() -> u32 {
    if LIGHT_THEME.load(Ordering::Relaxed) {
        LIGHT_BACKGROUND
    } else {
        WINDOW_BACKGROUND
    }
}

/// Resolves the look of the current variant from the chosen theme and the overrides,
/// keeps it in the shell state and reports what could not be used.
pub(super) fn refresh_look() {
    let variant = if LIGHT_THEME.load(Ordering::Relaxed) {
        theme::Variant::Light
    } else {
        theme::Variant::Dark
    };
    let warnings = with_shell(|s| {
        let (look, warnings) = looks::resolve(&s.themes, &s.theme, &s.theme_overrides, variant);
        s.look = Some(look);
        warnings
    });
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
}

/// Lays out the window: the sidebar UI view on one side, and the page column (the top
/// bar when shown, above the content panel with the pages) filling the rest. The top
/// bar spans the page column rather than the whole window: the sidebar keeps its full
/// height, moving the sidebar to the other side only reorders the window's two
/// children, and the sidebar view is untouched when the top bar comes or goes.
fn build_window(window: &mut Window, start_url: &str) -> Result<(), String> {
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

/// Gives the window the placeholder icon (see `icon`). Without it the desktop shows a
/// generic one, so a failure is only a warning.
fn set_app_icon(window: &Window) {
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

fn window_title(page_title: &str) -> String {
    if page_title.is_empty() {
        "Browser".to_string()
    } else {
        page_title.to_string()
    }
}

pub(super) fn set_window_title(page_title: &str) {
    if let Some(window) = with_shell(|s| s.window.clone()) {
        window.set_title(Some(&CefString::from(window_title(page_title).as_str())));
    }
}

wrap_window_delegate! {
    pub(super) struct MainWindowDelegate {
        start_url: String,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            WINDOW_SIZE
        }

        // CEF resets view colours to the theme whenever the theme changes, including
        // once at startup, so the background is applied here rather than at creation.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else {
                return;
            };
            if let Err(e) = build_window(window, &self.start_url) {
                eprintln!("error: {e}");
                quit_message_loop();
                return;
            }
            set_app_icon(window);
            window.show();
            if let Err(e) = add_corner_masks(window) {
                eprintln!("warning: {e}; the page keeps square corners");
            }
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            // Protected containers' cookies and tabs are sealed first, while their
            // browsers and contexts still exist; the window is closed again then.
            if passwords::seal_before_exit() {
                return 0;
            }
            // Close every browser first; the window goes away with the message loop
            // once the last browser reports `on_before_close`.
            let browsers = with_shell(|s| {
                s.closing = true;
                let mut all: Vec<Browser> = s.entries.values().filter_map(|e| e.browser.clone()).collect();
                all.extend(s.entries.values().filter_map(|e| e.devtools_browser.clone()));
                all.extend(s.ui_browser.clone());
                all.extend(s.divider_browser.clone());
                all.extend(s.dock.header_browser.clone());
                all.extend(s.dock.splitter_browser.clone());
                all.extend(s.top_bar_browser.clone());
                all.extend(s.surface_browser.clone());
                // Its DevTools observers are CEF objects: released here, not after CEF
                // shut down with the thread-local shell.
                s.surface_use = None;
                s.devtools_styles.clear();
                all
            });
            if browsers.is_empty() {
                return 1;
            }
            for browser in browsers {
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
            }
            0
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            i32::from(FRAMELESS)
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, active: i32) {
            if active == 1 {
                emit(EventKind::WindowFocused, || Event::WindowFocused {});
            } else {
                emit(EventKind::WindowBlurred, || Event::WindowBlurred {});
            }
        }

        // The cef crate's defaults return 0 for these, which made the window fixed-size:
        // no resizing, no maximize, and tiling compositors floated it.
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        // The Wayland app id and X11 class, which compositors use for window rules,
        // icons and .desktop file matching; without them the window has none.
        fn linux_window_properties(
            &self,
            _window: Option<&mut Window>,
            properties: Option<&mut LinuxWindowProperties>,
        ) -> i32 {
            let Some(properties) = properties else {
                return 0;
            };
            properties.wayland_app_id = string_for_cef(crate::system::profile::APP_DIR_NAME);
            properties.wm_class_class = string_for_cef(crate::system::profile::APP_DIR_NAME);
            properties.wm_class_name = string_for_cef(crate::system::profile::APP_DIR_NAME);
            1
        }
    }
}

/// A string to write into a structure CEF owns (an out parameter), which CEF frees.
///
/// The cef crate copies only borrowed strings back into such structures: a string made
/// with `CefString::from(&str)` arrives empty, and a clone of it is freed twice. This one
/// is allocated by CEF's string functions with a destructor CEF calls itself.
fn string_for_cef(value: &str) -> CefString {
    // SAFETY: an all-zero `cef_string_t` is the empty string with no buffer.
    let mut raw: sys::cef_string_t = unsafe { std::mem::zeroed() };
    // SAFETY: `value` is valid UTF-8 of the given length and `raw` an empty string; on
    // failure `raw` stays empty, which CEF treats as unset.
    unsafe { sys::cef_string_utf8_to_utf16(value.as_ptr().cast(), value.len(), &mut raw) };
    CefString::from(raw)
}

// The page column: holds the top bar and the content panel, and paints nothing itself.
wrap_panel_delegate! {
    struct ColumnPanelDelegate {}

    impl ViewDelegate {}

    impl PanelDelegate {}
}
