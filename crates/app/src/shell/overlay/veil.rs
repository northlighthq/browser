//! The veil: an overlay above the surface that shows the backdrop the UI page drew, for the
//! few frames after the surface gets its size and before the page has painted at it.
//!
//! Without it the surface would flash its old contents at the new size. The veil hides
//! itself when the UI page says it has drawn, or after a deadline.

use super::*;

/// Adds the veil: an overlay above the surface showing, for the few frames after the
/// surface moves onto the window, the same pixels the surface's backdrop has. CEF clips
/// an overlay to the window, so the surface's page gets its size only when it is moved
/// there, and its first frame at that size comes later: until then the window showed
/// the bare window colour over the menu's place (or the previous frame stretched), a
/// visible flick. A label button is the only CEF view that shows an image (see the
/// corner masks); it cannot take the focus and is hidden between uses. Only its overlay
/// controller is kept (see `CornerMask`).
pub(super) fn add_veil(w: WindowId, window: &Window) {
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
    let old = with_shell(|s| std::mem::replace(&mut s.win_mut(w).veil, veil));
    if let Some(old) = old {
        old.destroy();
    }
}

/// Shows the veil over `cover` with `jpeg` (the backdrop the UI page drew for it), so
/// that the surface moving there shows nothing else until it has drawn at its size.
/// `false` when there is no veil or the image is not one of `cover` at `scale`.
pub(super) fn show_veil(
    w: WindowId,
    token: u32,
    cover: &surface::Area,
    jpeg: &str,
    scale: f32,
) -> bool {
    let image = (|| {
        let jpeg = veil_bytes(jpeg)?;
        let size = surface::jpeg_size(&jpeg).ok_or("not a JPEG")?;
        if !surface::snapshot_fits(size, cover, scale) {
            return Err(format!(
                "{}x{} pixels for {}x{} DIP at scale {scale}",
                size.0, size.1, cover.width, cover.height
            ));
        }
        let image = image_create().ok_or("cannot create an image")?;
        if image.add_jpeg(scale, Some(&jpeg)) == 0 {
            return Err("cannot decode the image".to_string());
        }
        Ok(image)
    })();
    let shown = image.and_then(|mut image| veil_image(w, token, cover, &mut image));
    if let Err(e) = shown {
        eprintln!(
            "warning: cannot show the menu surface's veil: {e}; the menu may flicker as it opens"
        );
        return false;
    }
    schedule(VeilDeadlineTask::new(w, token), VEIL_DEADLINE_MS);
    true
}

/// Shows the veil over `cover` with `image` for use `token` (a surface use, or another
/// owner's token such as Search's skeleton).
pub(in crate::shell) fn veil_image(
    w: WindowId,
    token: u32,
    cover: &surface::Area,
    image: &mut Image,
) -> Result<(), String> {
    let veil = with_shell(|s| s.win(w).veil.clone()).ok_or("there is no veil")?;
    let shown = (|| {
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
            button.set_image(state, Some(&mut *image));
        }
        let size = Size {
            width: cover.width,
            height: cover.height,
        };
        button.set_minimum_size(Some(&size));
        button.set_maximum_size(Some(&size));
        Ok::<_, String>(())
    })();
    shown?;
    veil.set_bounds(Some(&Rect {
        x: cover.x,
        y: cover.y,
        width: cover.width,
        height: cover.height,
    }));
    veil.set_visible(1);
    with_shell(|s| s.win_mut(w).veil_token = Some(token));
    Ok(())
}

/// The bytes of `jpeg`, a veil's `data:` URL.
fn veil_bytes(jpeg: &str) -> Result<Vec<u8>, String> {
    let data = jpeg
        .strip_prefix("data:image/jpeg;base64,")
        .ok_or("not a JPEG data URL")?;
    if data.len() > VEIL_MAX_LEN {
        return Err("too large".to_string());
    }
    let bytes = base64_decode(Some(&CefString::from(data))).ok_or("not base64")?;
    let mut jpeg = vec![0; bytes.size()];
    bytes.data(Some(&mut jpeg), 0);
    Ok(jpeg)
}

/// Whether `jpeg`, a veil the UI page drew, is an image of another size than `cover` at
/// `scale`: drawn for a size the surface had before (the suggestions grew while the UI
/// page drew them). A veil that cannot be read is not stale; showing it warns.
pub(super) fn veil_is_stale(cover: &surface::Area, jpeg: &str, scale: f32) -> bool {
    veil_bytes(jpeg)
        .ok()
        .and_then(|bytes| surface::jpeg_size(&bytes))
        .is_some_and(|size| !surface::snapshot_fits(size, cover, scale))
}

/// Hides the veil (of use `token` only, if given) and drops its image, which shows page
/// pixels.
pub(in crate::shell) fn hide_veil(w: WindowId, token: Option<u32>) {
    let veil = with_shell(|s| {
        if token.is_some() && s.win(w).veil_token != token {
            return None;
        }
        s.win_mut(w).veil_token = None;
        s.win(w).veil.clone()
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
    struct VeilDeadlineTask {
        window: WindowId,
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            if with_shell(|s| s.win(w).veil_token == Some(self.token)) {
                eprintln!(
                    "warning: the menu surface did not report its first frame within {VEIL_DEADLINE_MS} ms; it is shown as it is"
                );
                hide_veil(w, Some(self.token));
            }
        }
    }
}

wrap_button_delegate! {
    struct VeilButtonDelegate {}

    impl ViewDelegate {}

    impl ButtonDelegate {}
}

/// Longest the veil may cover the surface if the UI page does not say it has drawn it.
const VEIL_DEADLINE_MS: i64 = 300;

/// Largest veil image the UI page may send, base64-encoded.
const VEIL_MAX_LEN: usize = 16 << 20;
