//! The startup cover over the whole window, from the moment it appears until the UI page
//! has drawn its first frame (see `ui::startup` for what it shows and when).
//!
//! One overlay: a label button (the only CEF view that shows an image, see the corner
//! masks) whose background is the window's ground and whose image is the mark. Overlays
//! are hit-tested on every pointer motion, so it is destroyed as soon as it has lifted;
//! only its overlay controller is kept, never the button (see `CornerMask`). Its frames
//! are posted tasks on the UI thread, which run only while the mark shows or the cover
//! lifts, and never wait.

use super::*;
use crate::ui::startup;

/// The cover while it is on the window.
pub(super) struct StartupCover {
    overlay: OverlayController,
    /// When it was added, just before the window was shown.
    added: Instant,
    /// When the UI page reported its first frame: the cover is lifting.
    lifting: Option<Instant>,
    /// The mark's pixels at each scale in `MARK_SCALES` at full opacity, once it is due.
    mark: Option<Vec<(f32, usize, Vec<u8>)>>,
    /// A frame task is pending, so another chain is not started.
    ticking: bool,
}

/// Scale factors the mark is drawn for; CEF picks the closest one.
const MARK_SCALES: [f32; 2] = [1.0, 2.0];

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
        button.set_horizontal_alignment(HorizontalAlignment::CENTER);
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
            added: Instant::now(),
            lifting: None,
            mark: None,
            ticking: false,
        })
    });
    if let Some(old) = old.flatten() {
        old.overlay.destroy();
    }
    fit_startup_cover(w);
    schedule(MarkDueTask::new(w), startup::MARK_AFTER.as_millis() as i64);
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

/// Draws one frame of the cover and posts the next while the mark shows or the cover
/// lifts; removes the cover once it has lifted.
fn cover_frame(w: WindowId) {
    let reduced = REDUCED_MOTION.load(Ordering::Relaxed);
    let Some((overlay, added, lifting, mark)) = with_shell(|s| {
        s.win(w)
            .startup_cover
            .as_ref()
            .map(|c| (c.overlay.clone(), c.added, c.lifting, c.mark.clone()))
    }) else {
        return;
    };
    if let Some(since) = lifting.map(|l| l.elapsed())
        && startup::lifted(since, reduced)
    {
        return remove_startup_cover(w);
    }
    let cover = lifting.map_or(1.0, |l| startup::lift_opacity(l.elapsed(), reduced));
    let mark_opacity =
        cover * startup::mark_opacity(added.elapsed().saturating_sub(startup::MARK_AFTER), reduced);
    let ground = argb_colour(background());
    let button = overlay
        .contents_view()
        .and_then(|v| v.as_button())
        .and_then(|b| b.as_label_button());
    if let Some(button) = &button {
        View::from(button).set_background_color(startup::faded_argb(ground, cover));
        if let Some(mark) = &mark
            && !paint_mark(button, mark, mark_opacity)
        {
            eprintln!("warning: cannot build the startup cover's mark; the cover shows without it");
            with_window(w, |win| {
                if let Some(cover) = &mut win.startup_cover {
                    cover.mark = None;
                }
            });
        }
    }
    // Still: nothing changes until the cover lifts.
    let still = lifting.is_none() && (reduced || mark.is_none());
    if still {
        with_window(w, |win| {
            if let Some(cover) = &mut win.startup_cover {
                cover.ticking = false;
            }
        });
        return;
    }
    schedule(CoverFrameTask::new(w), FRAME_MS);
}

/// Shows the mark's pixels at `opacity` in every state of `button`; `false` if CEF
/// cannot build the image.
fn paint_mark(button: &LabelButton, mark: &[(f32, usize, Vec<u8>)], opacity: f64) -> bool {
    let Some(mut image) = image_create() else {
        return false;
    };
    for (scale, side, pixels) in mark {
        // `side` is MARK_SIZE scaled by at most 2, so it fits in i32.
        let side = *side as i32;
        let pixels = startup::with_opacity(pixels, opacity);
        if image.add_bitmap(
            *scale,
            side,
            side,
            ColorType::RGBA_8888,
            AlphaType::POSTMULTIPLIED,
            Some(&pixels),
        ) == 0
        {
            return false;
        }
    }
    for state in [
        ButtonState::NORMAL,
        ButtonState::HOVERED,
        ButtonState::PRESSED,
        ButtonState::DISABLED,
    ] {
        button.set_image(state, Some(&mut image));
    }
    true
}

/// The mark's pixels at each scale, in the look's colours: a ring in the faint text
/// colour around a dot in the accent.
fn mark_pixels() -> Vec<(f32, usize, Vec<u8>)> {
    let look = with_shell(|s| look_of(s));
    let ring = look.colour(theme::Colour::Text3);
    let dot = look.colour(theme::Colour::Accent);
    MARK_SCALES
        .iter()
        .map(|&scale| {
            // MARK_SIZE is a small positive constant, so the scaled size fits in usize.
            let side = (startup::MARK_SIZE as f32 * scale).round() as usize;
            (scale, side, startup::mark_pixels(side, ring, dot))
        })
        .collect()
}

wrap_task! {
    struct MarkDueTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let due = with_shell(|s| {
                s.win(w).startup_cover.as_ref().is_some_and(|c| c.lifting.is_none() && c.mark.is_none())
            });
            if !due {
                return;
            }
            let mark = mark_pixels();
            let start = with_window(w, |win| match &mut win.startup_cover {
                Some(cover) => {
                    cover.mark = Some(mark);
                    !std::mem::replace(&mut cover.ticking, true)
                }
                None => false,
            });
            if start == Some(true) {
                cover_frame(w);
            }
        }
    }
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
