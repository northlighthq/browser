//! Which tabs play audio, for the tab list's speaker icon.

use super::*;

wrap_audio_handler! {
    pub(super) struct AudioActivityHandler;

    impl AudioHandler {
        // Called on the UI thread whenever the page starts an audio stream. Returning
        // false keeps normal playback (true would capture and mute it); the call itself
        // tells us the tab plays audio, which protects it from freezing and discarding.
        fn audio_parameters(&self, browser: Option<&mut Browser>, _params: Option<&mut AudioParameters>) -> i32 {
            mark_tab(browser, |e| {
                e.played_audio = true;
                e.last_audible = Some(Instant::now());
            });
            0
        }

        fn on_audio_stream_started(&self, browser: Option<&mut Browser>, _params: Option<&AudioParameters>, _channels: i32) {
            set_audible(browser, true);
        }

        fn on_audio_stream_stopped(&self, browser: Option<&mut Browser>) {
            set_audible(browser, false);
        }
    }
}

/// Records whether a tab plays audio and reports a change.
fn set_audible(browser: Option<&mut Browser>, audible: bool) {
    let tab = browser.as_deref().and_then(tab_of);
    let mut changed = false;
    update_tab(browser, |e| {
        changed = e.audible != audible;
        e.audible = audible;
    });
    if let (Some(tab), true) = (tab, changed) {
        emit(EventKind::TabAudible, || Event::TabAudible { tab, audible });
    }
}
