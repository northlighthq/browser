//! Printing (ADR 0043): every print job, whether a page called `window.print()`, the PDF
//! viewer's print button was pressed or the user chose Print, is saved as a PDF in the
//! download folder, after the user agreed in a sheet that says printing to a printer is
//! not supported yet.
//!
//! CEF on Linux leaves the print dialog and the printer to the browser: it asks for
//! default settings (`on_print_settings`), for the dialog (`on_print_dialog`), then
//! renders the job into a PDF file and hands over its path (`on_print_job`), which it
//! deletes once the job's callback runs. The file is copied on the downloads thread
//! first. The cef crate's defaults would answer 0 to the dialog and the job, which
//! cancels printing without a word.

use super::*;
use crate::navigation::printing::{self, Paper};

/// The device the settings name: the only one there is.
const SAVE_AS_PDF: &str = "Save as PDF";

/// Fills `settings` with the defaults print jobs are laid out with: the locale's paper
/// at `printing::DPI`, portrait, in colour, one copy, the whole page printable (the
/// layout's margins are Chromium's).
pub(in crate::shell) fn default_print_settings(settings: &mut PrintSettings) {
    let paper = Paper::of_locale(|name| std::env::var(name).ok());
    let (width, height) = paper.size_at(printing::DPI);
    settings.set_device_name(Some(&CefString::from(SAVE_AS_PDF)));
    settings.set_dpi(printing::DPI);
    settings.set_orientation(0);
    settings.set_printer_printable_area(
        Some(&Size { width, height }),
        Some(&Rect {
            x: 0,
            y: 0,
            width,
            height,
        }),
        0,
    );
    settings.set_color_model(ColorModel::COLOR);
    settings.set_copies(1);
    settings.set_collate(0);
    settings.set_duplex_mode(DuplexMode::SIMPLEX);
}

/// The question a print job asks: printing to a printer is not supported, and saving
/// a PDF is what the browser can do instead.
const SAVE_QUESTION: &str =
    "Printing to a printer is not supported yet. Save this page as a PDF in the download folder?";

/// Prints `browser`'s page because the user asked (Print, `Ctrl+P`). Its job is asked
/// about even on a page whose own dialogs are no longer shown, and does not count as
/// one of the page's dialogs (`dialog_allowed`). False when the page has no host to
/// print with.
pub(in crate::shell) fn print_page(browser: &Browser) -> bool {
    let Some(host) = browser.host() else {
        return false;
    };
    if let Some(tab) = tab_of(browser) {
        with_shell(|s| s.user_prints.insert(tab));
    }
    host.print();
    true
}

/// Asks the user whether tab `tab`'s print job is saved as a PDF, in place of the print
/// dialog; `callback` gets the answer (`prompt_queue`). False when nothing is asked: a
/// page whose dialogs are no longer shown (`dialog_allowed`) prints nothing, unless the
/// user asked for the job (`print_page`).
fn ask_to_save_print(tab: TabId, callback: PrintDialogCallback) -> bool {
    let asked_by_user = with_shell(|s| s.user_prints.remove(&tab));
    if !asked_by_user && !dialog_allowed(tab) {
        return false;
    }
    let url = with_shell(|s| s.entries.get(&tab).map(|e| e.url.clone())).unwrap_or_default();
    queue_prompt(
        tab,
        PromptKind::Print,
        governor::origin(&url).unwrap_or(&url).to_string(),
        SAVE_QUESTION.to_string(),
        String::new(),
        PromptReply::Print(callback),
    );
    true
}

wrap_print_handler! {
    pub(super) struct SaveAsPdfHandler {}

    impl PrintHandler {
        fn on_print_start(&self, _browser: Option<&mut Browser>) {}

        fn on_print_settings(
            &self,
            _browser: Option<&mut Browser>,
            settings: Option<&mut PrintSettings>,
            get_defaults: i32,
        ) {
            // Without defaults Chromium has no paper to lay the job out on. Settings
            // that are not defaults come from the dialog, which keeps them as they are.
            if let Some(settings) = settings.filter(|_| get_defaults == 1) {
                default_print_settings(settings);
            }
        }

        fn on_print_dialog(
            &self,
            browser: Option<&mut Browser>,
            _has_selection: i32,
            callback: Option<&mut PrintDialogCallback>,
        ) -> i32 {
            let (Some(browser), Some(callback)) = (browser, callback) else {
                eprintln!("error: printing cancelled: CEF gave no print dialog to answer");
                return 0;
            };
            let Some(tab) = tab_of(browser) else {
                eprintln!("warning: printing cancelled: only a tab's page can be printed");
                return 0;
            };
            i32::from(ask_to_save_print(tab, callback.clone()))
        }

        fn on_print_job(
            &self,
            browser: Option<&mut Browser>,
            document_name: Option<&CefString>,
            pdf_file_path: Option<&CefString>,
            callback: Option<&mut PrintJobCallback>,
        ) -> i32 {
            let (Some(path), Some(callback)) = (pdf_file_path, callback) else {
                eprintln!("error: printing cancelled: CEF gave no file to save");
                return 0;
            };
            let name = printing::file_name(&document_name.map(|n| n.to_string()).unwrap_or_default());
            // A print of a private tab's page, or of a page the browser cannot place,
            // is never reported to plugins.
            let tab = browser.as_deref().and_then(tab_of);
            let hidden = tab.is_none_or(is_private_tab);
            save_print_job(name, std::path::PathBuf::from(path.to_string()), callback.clone(), hidden, tab);
            1
        }

        fn on_print_reset(&self, _browser: Option<&mut Browser>) {}
    }
}
