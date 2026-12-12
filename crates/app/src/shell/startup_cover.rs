//! The startup cover over the whole window, from the moment it appears until the UI page
//! has drawn its first frame (see `ui::startup` for what it shows and when).
//!
//! One overlay: a label button whose background is the window's ground. Overlays are
//! hit-tested on every pointer motion, so it is destroyed as soon as it has lifted; only
//! its overlay controller is kept, never the button (see `CornerMask`). Its frames are
//! posted tasks on the UI thread, which run only while the cover lifts, and never wait.

use super::*;
use crate::ui::startup;

/// The cover while it is on the window.
pub(super) struct StartupCover {
    overlay: OverlayController,
    /// When the UI page reported its first frame: the cover is lifting.
    lifting: Option<Instant>,
    /// A frame task is pending, so another chain is not started.
    ticking: bool,
}

/// About a frame at 60 Hz.
const FRAME: Duration = Duration::from_millis(16);
const FRAME_MS: i64 = FRAME.as_millis() as i64;

/// Longest the cover stays if the UI page never reports its first frame: it takes
/// every click on the window while it is there.
const COVER_DEADLINE_MS: i64 = 5000;

/// Covers `window` with the ground before it is shown, so its first frame shows the
/// ground rather than an empty sidebar, a white page and the page moving when the top
/// bar arrives. A cover that cannot be added is only a warning: the window then shows
/// what it showed before.
pub(super) fn add_startup_cover(w: WindowId, window: &Window) {
    let overlay = (|| {
        let button = label_button_create(Some(&mut CoverButtonDelegate::new()), None)?;
        button.set_ink_drop_enabled(0);
        let mut view = View::from(&button);
        view.set_insets(Some(&Insets::default()));
        view.set_focusable(0);
        view.set_background_color(background());
        window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)
    })();
    let Some(overlay) = overlay else {
        eprintln!(
            "warning: cannot cover the window while the browser UI loads; it shows as it draws"
        );
        return;
    };
    let old = with_window(w, |win| {
        win.startup_cover.replace(StartupCover {
            overlay,
            lifting: None,
            ticking: false,
        })
    });
    if let Some(old) = old.flatten() {
        old.overlay.destroy();
    }
    fit_startup_cover(w);
    schedule(CoverDeadlineTask::new(w), COVER_DEADLINE_MS);
}

/// Sizes the cover to the window's client area; the window may be resized right after
/// it appears (a tiling compositor).
pub(super) fn fit_startup_cover(w: WindowId) {
    let (overlay, window) = with_shell(|s| {
        let win = s.win(w);
        (
            win.startup_cover.as_ref().map(|c| c.overlay.clone()),
            win.window.clone(),
        )
    });
    let (Some(overlay), Some(window)) = (overlay, window) else {
        return;
    };
    let area = client_origin(&window);
    let size = Size {
        width: area.width,
        height: area.height,
    };
    let button = overlay
        .contents_view()
        .and_then(|v| v.as_button())
        .and_then(|b| b.as_label_button());
    if let Some(button) = button {
        button.set_minimum_size(Some(&size));
        button.set_maximum_size(Some(&size));
    }
    overlay.set_bounds(Some(&Rect {
        x: 0,
        y: 0,
        width: area.width,
        height: area.height,
    }));
    overlay.set_visible(1);
}

/// The UI page has drawn its first frame: the cover lifts (at once with reduced motion).
pub(super) fn ui_drawn(w: WindowId) {
    let start = with_window(w, |win| match &mut win.startup_cover {
        Some(cover) if cover.lifting.is_none() => {
            // The first frame of the lift is already its second step: the interface
            // starts to show in the next frame the window draws.
            let now = Instant::now();
            cover.lifting = Some(now.checked_sub(FRAME).unwrap_or(now));
            !std::mem::replace(&mut cover.ticking, true)
        }
        _ => false,
    });
    if start == Some(true) {
        cover_frame(w);
    }
}

/// Repaints the cover's ground after the window's ground changed (see `repaint_ground`).
pub(super) fn repaint_startup_cover(w: WindowId) {
    let overlay = with_shell(|s| {
        s.win(w)
            .startup_cover
            .as_ref()
            .filter(|c| c.lifting.is_none())
            .map(|c| c.overlay.clone())
    });
    if let Some(view) = overlay.and_then(|o| o.contents_view()) {
        view.set_background_color(background());
    }
}

/// Removes the cover at once: the window is closing, or the UI page never drew.
pub(super) fn remove_startup_cover(w: WindowId) {
    if let Some(cover) = with_window(w, |win| win.startup_cover.take()).flatten() {
        cover.overlay.destroy();
    }
}

/// Draws one frame of the cover and posts the next while the cover lifts; removes the
/// cover once it has lifted.
fn cover_frame(w: WindowId) {
    let reduced = REDUCED_MOTION.load(Ordering::Relaxed);
    let Some((overlay, lifting)) = with_shell(|s| {
        s.win(w)
            .startup_cover
            .as_ref()
            .map(|c| (c.overlay.clone(), c.lifting))
    }) else {
        return;
    };
    if let Some(since) = lifting.map(|l| l.elapsed())
        && startup::lifted(since, reduced)
    {
        return remove_startup_cover(w);
    }
    let cover = lifting.map_or(1.0, |l| startup::lift_opacity(l.elapsed(), reduced));
    let ground = argb_colour(background());
    let button = overlay
        .contents_view()
        .and_then(|v| v.as_button())
        .and_then(|b| b.as_label_button());
    if let Some(button) = &button {
        View::from(button).set_background_color(startup::faded_argb(ground, cover));
    }
    // Still: nothing changes until the cover lifts.
    if lifting.is_none() {
        with_window(w, |win| {
            if let Some(cover) = &mut win.startup_cover {
                cover.ticking = false;
            }
        });
        return;
    }
    schedule(CoverFrameTask::new(w), FRAME_MS);
}

wrap_task! {
    struct CoverFrameTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            cover_frame(self.window);
        }
    }
}

wrap_task! {
    struct CoverDeadlineTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            if with_shell(|s| s.win(self.window).startup_cover.as_ref().is_some_and(|c| c.lifting.is_none())) {
                eprintln!(
                    "warning: the browser UI did not report its first frame within {COVER_DEADLINE_MS} ms; the window is shown as it is"
                );
                remove_startup_cover(self.window);
            }
        }
    }
}

wrap_button_delegate! {
    struct CoverButtonDelegate {}

    impl ViewDelegate {
        // CEF resets view colours to the theme (see `MainWindowDelegate::on_theme_changed`).
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(background());
            }
        }
    }

    impl ButtonDelegate {}
}
