//! Delegates of the window, its panels and its browser views.

use super::*;

// ---------------------------------------------------------------------------
// Window and views
// ---------------------------------------------------------------------------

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
pub(super) fn string_for_cef(value: &str) -> CefString {
    // SAFETY: an all-zero `cef_string_t` is the empty string with no buffer.
    let mut raw: sys::cef_string_t = unsafe { std::mem::zeroed() };
    // SAFETY: `value` is valid UTF-8 of the given length and `raw` an empty string; on
    // failure `raw` stays empty, which CEF treats as unset.
    unsafe { sys::cef_string_utf8_to_utf16(value.as_ptr().cast(), value.len(), &mut raw) };
    CefString::from(raw)
}

wrap_panel_delegate! {
    pub(super) struct ContentPanelDelegate {}

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            place_overlays();
            // The pages moved or changed size under the surface's snapshots.
            dismiss_menu();
            refresh_dropdown();
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// The page column: holds the top bar and the content panel, and paints nothing itself.
wrap_panel_delegate! {
    pub(super) struct ColumnPanelDelegate {}

    impl ViewDelegate {}

    impl PanelDelegate {}
}

// A page corner mask; its image is redrawn in the window colour on CEF theme changes.
wrap_button_delegate! {
    pub(super) struct CornerButtonDelegate {
        corner: Corner,
    }

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(button) = view.and_then(|v| v.as_button()).and_then(|b| b.as_label_button()) {
                paint_corner(&button, self.corner);
            }
        }
    }

    impl ButtonDelegate {}
}

wrap_browser_view_delegate! {
    pub(super) struct UiViewDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let (compact, open, window) = with_shell(|s| (s.compact, s.settings_open, s.window.clone()));
            let width = match window {
                // The settings cover the page area (see `show_settings`).
                Some(window) if open => View::from(&window).size().width,
                _ if compact => COMPACT_SIDEBAR_WIDTH,
                _ => SIDEBAR_WIDTH,
            };
            Size { width, height: WINDOW_SIZE.height }
        }
    }

    impl BrowserViewDelegate {
        // The only popups the UI page may open are its top bar and its surface (see
        // `on_before_popup`).
        fn delegate_for_popup_browser_view(
            &self,
            _browser_view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            is_devtools: i32,
        ) -> Option<BrowserViewDelegate> {
            if is_devtools != 0 {
                return None;
            }
            match with_shell(|s| s.opening.front().copied()) {
                Some(Popup::Surface) => Some(SurfaceViewDelegate::new()),
                Some(Popup::DockHeader) => Some(DockPartViewDelegate::new(DOCK_HEADER_HEIGHT)),
                Some(Popup::DockSplitter) => Some(DockPartViewDelegate::new(PAGE_MARGIN)),
                _ => Some(TopBarViewDelegate::new()),
            }
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            // DevTools (remote debugging on a throwaway profile) get a window of their own.
            let Some(popup) = popup_browser_view.filter(|_| is_devtools == 0) else {
                return 0;
            };
            let popup_kind = with_shell(|s| s.opening.pop_front());
            if let Some(part @ (Popup::DockHeader | Popup::DockSplitter)) = popup_kind {
                if let Err(e) = adopt_dock_part(popup, part) {
                    eprintln!("error: cannot show a part of the dock: {e}");
                    // Closed rather than shown as a stray window.
                    if let Some(host) = popup.browser().and_then(|b| b.host()) {
                        host.close_browser(1);
                    }
                }
                return 1;
            }
            if popup_kind == Some(Popup::Surface) {
                return match adopt_surface(popup) {
                    Ok(()) => 1,
                    Err(e) => {
                        eprintln!("warning: {e}; menus are native");
                        // Closed rather than shown as a stray window.
                        if let Some(host) = popup.browser().and_then(|b| b.host()) {
                            host.close_browser(1);
                        }
                        1
                    }
                };
            }
            match adopt_top_bar(popup) {
                Ok(()) => 1,
                Err(e) => {
                    eprintln!("error: cannot show the top bar: {e}");
                    // CEF then shows it in a window of its own, which is visible and
                    // can be closed, rather than losing it.
                    0
                }
            }
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(super) struct TopBarViewDelegate {}

    impl ViewDelegate {
        // Stretched across the page column. Address-bar suggestions do not fit in it;
        // they are drawn on the surface over the page (`place_dropdown`).
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: TOP_BAR_HEIGHT }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(super) struct SurfaceViewDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(super) struct TabViewDelegate {
        tab: TabId,
    }

    impl ViewDelegate {
        // Next to no preferred width: the page area's box layout then shares nearly all of
        // its width by the flex weights, which is how split view applies its ratio
        // (`layout_pages`). Not 0x0: CEF reads an empty size as "use the default", and a
        // web view's default is its current size, which leaves no width to share.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let bound = with_shell(|s| {
                let entry = s.entries.get_mut(&self.tab)?;
                entry.browser = browser.cloned();
                Some(())
            });
            if bound.is_none() {
                eprintln!("error: browser created for unknown tab {}", self.tab);
            }
        }


        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(super) struct DevToolsViewDelegate {
        tab: TabId,
    }

    impl ViewDelegate {
        // As small as a tab's: the dock's column gives them its room by flex weight.
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let bound = with_shell(|s| {
                let entry = s.entries.get_mut(&self.tab)?;
                entry.devtools_browser = Some(browser.clone());
                Some(())
            });
            if bound.is_none() {
                eprintln!("error: DevTools created for unknown tab {}", self.tab);
            }
            theme_devtools(browser);
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// The dock's header or splitter: a popup of the UI page (see `adopt_dock_part`).
wrap_browser_view_delegate! {
    // `size`: its height (header) or its width and height (splitter), in DIP; the
    // dock's box layout uses the one along its axis.
    pub(super) struct DockPartViewDelegate {
        size: i32,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: self.size, height: self.size }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// A panel painted in the window colour: the dock's column.
wrap_panel_delegate! {
    pub(super) struct GroundPanelDelegate {}

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// The stage: the pages and the dock after them (see `create_dock`). When its size
// changes, so does the dock's at rest.
wrap_panel_delegate! {
    pub(super) struct StagePanelDelegate {}

    impl ViewDelegate {
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            if with_shell(|s| s.dock.open || s.dock.motion.is_some()) {
                measure_dock();
            }
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// The spacer before the dock: what the dock does not take of its room at rest while
// it moves (see `dock::split`).
wrap_panel_delegate! {
    pub(super) struct DockSpacerDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            with_shell(|s| along_dock(s, dock_lengths(s).0))
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}

// The dock: as long along the stage's axis as it is on screen (see `dock::split`).
wrap_panel_delegate! {
    pub(super) struct DockPanelDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            with_shell(|s| along_dock(s, dock_lengths(s).1))
        }

        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl PanelDelegate {}
}
