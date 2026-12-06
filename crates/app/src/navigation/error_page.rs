//! The browser's own pages: the error page for failed navigations, the page of a tab
//! whose renderer ended, and the new tab page.
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.
//! Both pages follow the browser's theme (its resolved look). The error page runs no script; the
//! new tab page runs only its clock, allowed by hash in its Content-Security-Policy.

use crate::navigation::history;
use crate::navigation::search::Template;
use ipc::delivery::SizeClass;
use plugins::widgets;
use theme::{Colour, Look, Variant};

/// The site a failed address names, as the error page shows it: the host (with its port)
/// of a web address, "this file" for a file, otherwise the address itself. Not escaped.
fn site_of(url: &str) -> &str {
    if url.starts_with("file://") {
        return "this file";
    }
    let Some((_, rest)) = url.split_once("://") else {
        return url;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // User and password before an `@` are not the site.
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.is_empty() { url } else { host }
}

/// What a failed navigation means, in words: a heading naming the site (`{site}`) and
/// what the user can do. Codes are Chromium's (`net/base/net_error_list.h`); any other
/// gets a plain heading, and the page still shows Chromium's own name for the error.
fn explain(error_code: i32) -> (&'static str, &'static str) {
    match error_code {
        // NAME_NOT_RESOLVED, NAME_RESOLUTION_FAILED
        -105 | -137 => (
            "Cannot find {site}",
            "The address may be mistyped, or the site may no longer exist.",
        ),
        // INTERNET_DISCONNECTED
        -106 => (
            "You are offline",
            "Check the network connection, then try again.",
        ),
        // NETWORK_CHANGED
        -21 => (
            "The network changed",
            "The connection was cut while the network changed. Try again.",
        ),
        // CONNECTION_REFUSED
        -102 => (
            "{site} refused to connect",
            "Nothing answers at this address. The site may be down, or the port may be wrong.",
        ),
        // TIMED_OUT, CONNECTION_TIMED_OUT
        -7 | -118 => (
            "{site} took too long to answer",
            "The site may be busy or down, or the network slow.",
        ),
        // CONNECTION_CLOSED, CONNECTION_RESET, EMPTY_RESPONSE
        -100 | -101 | -324 => (
            "{site} closed the connection",
            "The site stopped answering before it sent the page.",
        ),
        // CONNECTION_FAILED, ADDRESS_UNREACHABLE
        -104 | -109 => (
            "Cannot reach {site}",
            "The network has no way to this address.",
        ),
        // UNSAFE_PORT
        -312 => (
            "The browser does not open {site}",
            "Its port belongs to other services, such as mail, so browsers refuse it.",
        ),
        // FILE_NOT_FOUND
        -6 => (
            "Cannot find {site}",
            "It may have been moved, renamed or deleted.",
        ),
        // TOO_MANY_REDIRECTS
        -310 => (
            "{site} sends the browser in circles",
            "It keeps redirecting to another address. Clearing its cookies may help.",
        ),
        _ => (
            "{site} did not load",
            "Something went wrong on the way to the page.",
        ),
    }
}

/// The symbol the error page shows for what went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Symbol {
    /// The address leads nowhere: no such name or file.
    NotFound,
    /// No network, or it changed.
    Offline,
    /// The site was too slow.
    Slow,
    /// Anything else.
    Broken,
    /// The page's process ended (`crashed`).
    Crashed,
    /// The browser stopped the address (`stopped`).
    Stopped,
}

/// Whether the error says the address leads nowhere (no such host), the only failure
/// for which "Did you mean" is worth asking.
pub fn is_not_found(error_code: i32) -> bool {
    matches!(error_code, -105 | -137)
}

fn symbol(error_code: i32) -> Symbol {
    match error_code {
        -105 | -137 | -6 => Symbol::NotFound,
        -106 | -21 => Symbol::Offline,
        -7 | -118 => Symbol::Slow,
        _ => Symbol::Broken,
    }
}

/// Line drawings in the text colour, one per [`Symbol`].
fn symbol_svg(symbol: Symbol) -> &'static str {
    match symbol {
        Symbol::NotFound => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"10.5\" cy=\"10.5\" r=\"6.5\"/>\
             <path d=\"m15.5 15.5 5 5M8.6 8.7a2 2 0 1 1 2.6 2.4c-.5.2-.7.6-.7 1.1M10.5 14h.01\"/></svg>"
        }
        Symbol::Offline => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M2.5 8.8a14 14 0 0 1 4.7-3M10.6 5a14 14 0 0 1 10.9 3.8\
             M5.6 12.2a9.5 9.5 0 0 1 3.7-2.3M15 10.1a9.5 9.5 0 0 1 3.4 2.1M8.8 15.6a4.5 4.5 0 0 1 6.4 0M12 19.5h.01M3 3l18 18\"/></svg>"
        }
        Symbol::Slow => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"12\" cy=\"12\" r=\"8.5\"/><path d=\"M12 7.5V12l3 2\"/></svg>"
        }
        Symbol::Broken => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M12 3.8 2.8 19.5h18.4L12 3.8zM12 10v4M12 17h.01\"/></svg>"
        }
        Symbol::Crashed => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M6.5 3.5h7l4 4v13h-11z\
             M13.5 3.5v4h4M9 11.5l1.5 1.5L9 14.5M15 11.5l-1.5 1.5 1.5 1.5M9.5 18c1.4-1 3.6-1 5 0\"/></svg>"
        }
        Symbol::Stopped => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M12 3 4.5 6v5.5c0 4.5 3.2 8.2 7.5 9.5\
             4.3-1.3 7.5-5 7.5-9.5V6L12 3zM9.5 9.5l5 5M14.5 9.5l-5 5\"/></svg>"
        }
    }
}

/// `failed_url` with its mistyped site `typed` (a registrable domain, as in its host)
/// replaced by `meant`, keeping the path: what "Did you mean" links to.
fn corrected(failed_url: &str, typed: &str, meant: &str) -> String {
    let Some((scheme, rest)) = failed_url.split_once("://") else {
        return format!("https://{meant}/");
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    let lower = host.to_ascii_lowercase();
    let typed = typed.trim_end_matches('.').to_ascii_lowercase();
    match lower.rfind(&typed) {
        Some(at) => format!(
            "{scheme}://{}{meant}{}{tail}",
            &host[..at],
            &host[at + typed.len()..]
        ),
        None => format!("{scheme}://{meant}/"),
    }
}

/// Builds the HTML for a failed navigation over the new tab page's photo: a symbol, what
/// happened in words (`explain`), "Did you mean" when `meant` names the site the address
/// most likely mistypes (with the site typed: `(typed, meant)`), Try again, and
/// Chromium's name and code for the error folded under Details.
pub fn render(
    failed_url: &str,
    error_text: &str,
    error_code: i32,
    look: &Look,
    meant: Option<(&str, &str)>,
) -> String {
    let url = escape(failed_url);
    let text = escape(error_text);
    let site = escape(site_of(failed_url));
    let (heading, advice) = explain(error_code);
    let heading = heading.replace("{site}", &site);
    let icon = symbol_svg(symbol(error_code));
    let suggestion = match meant {
        Some((typed, meant)) if retryable(failed_url) => format!(
            "<p class=\"meant\">Did you mean <a href=\"{}\">{}</a>?</p>",
            escape(&corrected(failed_url, typed, meant)),
            escape(meant)
        ),
        _ => String::new(),
    };
    let retry = if retryable(failed_url) {
        format!("<a class=\"retry\" href=\"{url}\">Try again</a>")
    } else {
        String::new()
    };
    card_page(
        "Page not available",
        look,
        ".meant{margin-top:16px;color:var(--text)}\
         .meant a{color:inherit;font-weight:600;text-underline-offset:3px}\
         details{margin-top:22px;color:var(--text-4);font-size:12px}\
         summary{cursor:pointer;list-style:none}summary::-webkit-details-marker{display:none}\
         summary:hover{color:var(--text-3)}\
         .detail{margin-top:8px;color:var(--text-4);font:12px/1.5 ui-monospace,monospace;word-break:break-all}",
        &format!(
            "<span class=\"symbol\">{icon}</span><h1>{heading}</h1>\
             <p>{advice}</p>{suggestion}{retry}<details><summary>Details</summary>\
             <p class=\"detail\">{url}<br>{text} ({error_code})</p></details>"
        ),
    )
}

/// The frame of the browser's own pages in place of an address: the new tab page's
/// photo, blurred, behind a glass card holding `body`. `title` is the page's title and
/// must be escaped; `css` styles what `body` adds. No script runs and nothing loads but
/// the photo.
fn card_page(title: &str, look: &Look, css: &str, body: &str) -> String {
    let style = page_style(look);
    // The photo stays dark under a dark look and is lifted under a light one, so the
    // card's text keeps its contrast with the glass over it.
    let photo_filter = match look.variant {
        Variant::Dark => "blur(32px) brightness(.5) saturate(1.1)",
        Variant::Light => "blur(32px) brightness(1.15) saturate(.85)",
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src {PHOTO_URL}\">\
         <title>{title}</title><style>{style}\
         body::before{{content:\"\";position:fixed;inset:-64px;z-index:-1;\
         background:var(--ground) url(\"{PHOTO_URL}\") center/cover;filter:{photo_filter}}}\
         main{{width:min(460px,calc(100% - 48px));box-sizing:border-box;padding:36px 36px 28px;\
         border-radius:22px;background:var(--glass);backdrop-filter:blur(24px) saturate(1.2);\
         box-shadow:inset 0 1px 0 var(--sheen),0 24px 60px rgba(0,0,0,.28);text-align:center}}\
         .symbol{{display:grid;place-items:center;width:52px;height:52px;margin:0 auto 18px;\
         border-radius:16px;background:var(--fill);color:var(--text-2)}}\
         .symbol svg{{width:26px;height:26px;fill:none;stroke:currentColor;stroke-width:1.7;\
         stroke-linecap:round;stroke-linejoin:round}}\
         h1{{margin:0 0 8px;font-size:24px;font-weight:650;letter-spacing:-.015em;line-height:1.25;overflow-wrap:anywhere}}\
         p{{margin:0;color:var(--text-2)}}\
         .retry{{display:inline-block;margin-top:24px;padding:8px 18px;border-radius:10px;\
         background:var(--fill);color:var(--text);text-decoration:none;transition:background-color .15s}}\
         .retry:hover{{background:var(--fill-hover)}}\
         {css}</style></head><body><main>{body}</main></body></html>"
    )
}

/// Builds the page shown in place of `url` after the process that drew it ended: it
/// crashed, or the system stopped it, for example to free memory. Chromium in Alloy style
/// would keep the dead page's last frame on screen, which looks alive and takes no input.
pub fn crashed(url: &str, look: &Look) -> String {
    let escaped = escape(url);
    let reload = if retryable(url) {
        format!("<a class=\"retry\" href=\"{escaped}\">Reload</a>")
    } else {
        String::new()
    };
    let icon = symbol_svg(Symbol::Crashed);
    card_page(
        "Page crashed",
        look,
        ".address{margin-top:18px;color:var(--text-4);font:12px/1.5 ui-monospace,monospace;word-break:break-all}",
        &format!(
            "<span class=\"symbol\">{icon}</span><h1>This page stopped working</h1>\
             <p>The process that showed it ended: it crashed, or the system stopped it, \
             for example to free memory. What was typed into the page is lost.</p>\
             {reload}<p class=\"address\">{escaped}</p>"
        ),
    )
}

/// Address prefixes the browser's own pages may load again (their retry link, Reload):
/// web and file addresses only, since anything else could be a scheme the address bar
/// refuses on purpose.
const RETRY_PREFIXES: &[&str] = &["http://", "https://", "file://"];

fn retryable(url: &str) -> bool {
    RETRY_PREFIXES.iter().any(|p| url.starts_with(p))
}

/// The address Reload loads in a tab whose main frame shows `shown` while the tab's
/// address is `address`. The browser's own pages (error pages) are `data:` URLs loaded in
/// place of the address; reloading one would only show it again, so Reload loads the
/// address instead, when it is one the page could retry. `None` means an ordinary
/// reload of what is shown.
pub fn retry_address<'a>(shown: &str, address: &'a str) -> Option<&'a str> {
    (shown.starts_with("data:") && retryable(address)).then_some(address)
}

/// The browser's own page in place of an address it stopped: the address and why. What
/// to do (go back, continue) is offered in the sidebar, never as a link here, so the
/// page has nothing a script or a stray click could follow.
pub fn stopped(blocked_url: &str, heading: &str, text: &str, look: &Look) -> String {
    let url = escape(blocked_url);
    let heading = escape(heading);
    let text = escape(text);
    let icon = symbol_svg(Symbol::Stopped);
    card_page(
        &heading,
        look,
        "p+p{margin-top:8px}\
         code{display:block;margin-top:24px;color:var(--text-4);font:12px/1.5 ui-monospace,monospace;word-break:break-all}",
        &format!(
            "<span class=\"symbol\">{icon}</span><h1>{heading}</h1>\
             <p>{text}</p><p>The sidebar offers to go back or to continue.</p><code>{url}</code>"
        ),
    )
}

/// A site as the new tab page links it: a bookmark or a pinned tab.
pub struct Pinned<'a> {
    pub title: &'a str,
    pub url: &'a str,
    /// A PNG `data:` URL; anything else is left out and the site's initial shows.
    pub favicon: Option<&'a str>,
}

/// Prefix of the favicons the browser re-encodes (`FaviconCallback` in `shell/handlers/display.rs`).
const FAVICON_PREFIX: &str = "data:image/png;base64,";

/// Whether `favicon` is a PNG `data:` URL made only of base64 characters, so it cannot
/// end the attribute it is written into or name anything but an inline image.
fn safe_favicon(favicon: &str) -> bool {
    favicon.strip_prefix(FAVICON_PREFIX).is_some_and(|data| {
        !data.is_empty()
            && data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    })
}

/// The first letter of `host`, upper case, for a site without a favicon.
fn initial(host: &str) -> String {
    host.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// What the new tab page reports about the session, all counted by the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NewTabStats {
    /// Ads and trackers blocked on the pages open now.
    pub blocked: u32,
    /// Tabs frozen or discarded (asleep), and all tabs.
    pub asleep: usize,
    pub tabs: usize,
}

/// A plugin's widget placed in the new tab page's grid, as the page shows it.
pub struct PluginTile<'a> {
    /// The plugin's name, shown on the tile, which the plugin cannot leave out.
    pub plugin: &'a str,
    pub title: &'a str,
    /// One of the grid's sizes (`1x1`, `2x1`, `2x2`).
    pub size: SizeClass,
    /// Its HTML, written by the browser from its tree (`plugins::newtab::render`), or
    /// why it cannot be shown.
    pub body: Result<&'a str, &'a str>,
}

/// What plugins add to the browser's new tab page: nothing in private tabs and
/// containers, where the caller passes the default.
#[derive(Default)]
pub struct FromPlugins<'a> {
    /// The plugin the user chose to draw the page, and why its page is not shown, when
    /// it is not: the browser's page then says so.
    pub instead: Option<(&'a str, &'a str)>,
    /// Its grid's widgets, in the order they were placed.
    pub tiles: Vec<PluginTile<'a>>,
}

/// The new tab page's only script: it shows the local time and date and updates them.
/// The page's Content-Security-Policy allows it by its hash (`CLOCK_HASH`) and nothing
/// else; it reads and sends nothing.
const CLOCK_SCRIPT: &str = "const t=document.getElementById('clock'),d=document.getElementById('date');function f(){const n=new Date();t.textContent=n.toLocaleTimeString([],{hour:'2-digit',minute:'2-digit'});d.textContent=n.toLocaleDateString([],{weekday:'long',day:'numeric',month:'long'})}f();setInterval(f,10000);";
/// Base64 SHA-256 of `CLOCK_SCRIPT` (checked by a test).
const CLOCK_HASH: &str = "2bmbrjaZFMxk2XIAhYrfBeJRwt1YM3YW1zH9Z+DE028=";

/// The search box's suggestions: while the user types (60 ms after the last key, an
/// older request aborted; an input asked about before is answered from the page's own
/// memory at once), the page asks the browser at [`SUGGEST_URL`] and lists the answer
/// below the box as text, joined to it; arrows choose, Enter or a click searches. Allowed by
/// its hash (`SUGGEST_HASH`), and only on a page with the search form; the browser
/// decides what may be sent (`shell::suggestions::answer_new_tab`).
/// Wrapped in a block: classic scripts share one top-level scope, and `CLOCK_SCRIPT`
/// declares names of its own there.
const SUGGEST_SCRIPT: &str = "{const f=document.querySelector('form'),i=f&&f.querySelector('input[type=search]'),l=document.getElementById('suggest');let c=null,t=0,n=-1,a=[],typed='';const seen=new Map();function show(s){a=s;n=-1;l.replaceChildren(...s.map((x,k)=>{const o=document.createElement('li');o.textContent=x;o.id='s'+k;o.setAttribute('role','option');o.addEventListener('mousedown',e=>{e.preventDefault();i.value=x;f.submit()});return o}));l.hidden=!s.length;f.classList.toggle('open',s.length>0);i.setAttribute('aria-expanded',String(s.length>0));i.removeAttribute('aria-activedescendant')}function mark(k){n=k;for(const o of l.children)o.classList.toggle('on',o.id==='s'+k);if(k<0){i.value=typed;i.removeAttribute('aria-activedescendant')}else{i.value=a[k];i.setAttribute('aria-activedescendant','s'+k)}}function ask(q){c=new AbortController();fetch('https://new-tab.invalid/suggest?q='+encodeURIComponent(q),{signal:c.signal}).then(r=>r.json()).then(s=>{const v=Array.isArray(s)?s.filter(x=>typeof x==='string').slice(0,7):[];if(seen.size>50)seen.clear();seen.set(q,v);if(i.value===q)show(v)}).catch(()=>{})}if(i){i.addEventListener('input',()=>{clearTimeout(t);if(c)c.abort();typed=i.value;const q=typed;if(!q.trim()){show([]);return}if(seen.has(q)){show(seen.get(q));return}t=setTimeout(()=>ask(q),60)});i.addEventListener('keydown',e=>{if(l.hidden)return;if(e.key==='ArrowDown'){e.preventDefault();mark(n+1<a.length?n+1:-1)}else if(e.key==='ArrowUp'){e.preventDefault();mark(n<0?a.length-1:n-1)}else if(e.key==='Escape'){mark(-1);show([])}});i.addEventListener('focus',()=>{if(seen.has(i.value))show(seen.get(i.value))});i.addEventListener('blur',()=>show([]))}}";
/// Base64 SHA-256 of `SUGGEST_SCRIPT` (checked by a test).
const SUGGEST_HASH: &str = "B7VUb18Sif+ZPjWIQygXn24CRXnKstuyl7otKZyhcKg=";

/// Where the new tab page asks for search suggestions, with the input as `q`. Answered
/// by the browser itself, for its own pages only (`shell/handlers/request.rs`).
pub const SUGGEST_URL: &str = "https://new-tab.invalid/suggest?q=";

/// The input of a suggestion request to [`SUGGEST_URL`]: `q` percent-decoded as UTF-8,
/// or `None` for any other address or an input that does not decode.
pub fn suggest_query(url: &str) -> Option<String> {
    let raw = url.strip_prefix(SUGGEST_URL)?;
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(b) = rest.next() {
        match b {
            b'%' => {
                let hex = [rest.next()?, rest.next()?];
                let hex = std::str::from_utf8(&hex).ok()?;
                bytes.push(u8::from_str_radix(hex, 16).ok()?);
            }
            // Never written by `encodeURIComponent`; a request with them is not the page's.
            b'&' | b'#' => return None,
            _ => bytes.push(b),
        }
    }
    String::from_utf8(bytes).ok()
}

/// Address of the new tab page's background photo (`assets/new-tab-cabin.jpg`, CC0).
/// The `.invalid` top-level domain never resolves (RFC 2606): the browser answers this
/// address itself, for its own pages only (`shell/handlers/request.rs`), so each new tab
/// refers to one copy of the photo instead of carrying it in its `data:` URL.
pub const PHOTO_URL: &str = "https://new-tab.invalid/cabin.jpg";

/// The photo's credit, shown under it (`assets/README.md` has the source).
const PHOTO_CREDIT: &str = "Photo: Lukas Neasi, CC0";

/// What a site shows when it has no usable favicon: its host's initial.
fn site_icon(url: &str, favicon: Option<&str>) -> String {
    match favicon.filter(|f| safe_favicon(f)) {
        Some(src) => format!("<img alt=\"\" src=\"{src}\">"),
        None => escape(&initial(history::host_of(url))),
    }
}

/// One site as its logo with its name below: bookmarks and pinned tabs.
fn tile(url: &str, label: &str, favicon: Option<&str>) -> String {
    format!(
        "<a class=\"tile\" href=\"{url}\" title=\"{label}\"><span class=\"tile-icon\">{icon}</span>\
         <span class=\"tile-name\">{label}</span></a>",
        icon = site_icon(url, favicon),
        url = escape(url),
        label = escape(label),
    )
}

/// A titled group of links, or nothing when it has none.
fn section(title: &str, class: &str, links: &str) -> String {
    if links.is_empty() {
        return String::new();
    }
    format!(
        "<section><h2>{title}</h2><nav class=\"{class}\" aria-label=\"{title}\">{links}</nav></section>"
    )
}

/// Page shown in a new tab, centred over the photo at [`PHOTO_URL`] (the page's plain
/// colour shows until it loads): the time and date, a search box that submits to the
/// search engine (`engine` names it), the bookmarks and pinned tabs as tiles with their
/// logos (only web addresses are linked) and, in one line at the bottom, what the
/// browser counted (`stats`). Its only script is the clock (`CLOCK_SCRIPT`); the
/// form is plain HTML, so it exists only when the engine's template can be expressed
/// as a form (`Template::form`). Otherwise the page points to the address bar.
pub fn new_tab(
    template: Template<'_>,
    engine: &str,
    bookmarks: &[Pinned<'_>],
    pinned: &[Pinned<'_>],
    stats: NewTabStats,
    plugins: &FromPlugins<'_>,
    look: &Look,
) -> String {
    let origin = escape(template.origin());
    let engine = escape(engine);
    let style = page_style(look);
    let search = match template.form() {
        Some(form) => {
            let hidden: String = form
                .hidden
                .iter()
                .map(|(name, value)| {
                    format!(
                        "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
                        escape(name),
                        escape(value)
                    )
                })
                .collect();
            format!(
                "<form action=\"{}\" method=\"get\" role=\"search\">{SEARCH_ICON}{hidden}\
                 <input name=\"{}\" type=\"search\" placeholder=\"Search the web\" aria-label=\"Search with {engine}\" autocomplete=\"off\" \
                 role=\"combobox\" aria-autocomplete=\"list\" aria-controls=\"suggest\" aria-expanded=\"false\">\
                 <span class=\"engine\">{engine}</span><ul id=\"suggest\" role=\"listbox\" aria-label=\"Suggestions\" hidden></ul></form>",
                escape(form.action),
                escape(form.param)
            )
        }
        None => "<p class=\"hint\">Type in the address bar to search</p>".to_string(),
    };
    // Suggestions only where there is a box to show them under.
    let (suggest_src, suggest_script) = if template.form().is_some() {
        (
            format!(" 'sha256-{SUGGEST_HASH}'"),
            format!("<script>{SUGGEST_SCRIPT}</script>"),
        )
    } else {
        (String::new(), String::new())
    };
    let label = |p: &Pinned<'_>| {
        if p.title.is_empty() {
            history::host_of(p.url).to_string()
        } else {
            p.title.to_string()
        }
    };
    let tiles = |sites: &[Pinned<'_>]| -> String {
        sites
            .iter()
            .filter(|p| is_web(p.url))
            .map(|p| tile(p.url, &label(p), p.favicon))
            .collect()
    };
    let marks = section("Bookmarks", "tiles", &tiles(bookmarks));
    let pins = section("Pinned tabs", "tiles", &tiles(pinned));
    let blocked = if stats.blocked == 1 {
        "ad or tracker"
    } else {
        "ads and trackers"
    };
    let tabs = if stats.tabs == 1 { "tab" } else { "tabs" };
    let note = match plugins.instead {
        Some((plugin, why)) => format!(
            "<p class=\"plugin-note\" role=\"status\">{}'s new tab page is not shown: {}.</p>",
            escape(plugin),
            escape(why)
        ),
        None => String::new(),
    };
    let tiles = plugin_tiles(&plugins.tiles);
    let plugin_style = plugin_style(look);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'sha256-{CLOCK_HASH}'{suggest_src}; img-src data: {PHOTO_URL}; connect-src {suggest_origin}; form-action {origin}\">\
         <title>New tab</title><style>{style}\
         body{{display:block;overflow-x:hidden;background:#12161c;color:#fff}}\
         .photo{{position:fixed;inset:0;z-index:-2;width:100%;height:100%;object-fit:cover;animation:fade .6s ease-out}}\
         body::before{{content:\"\";position:fixed;inset:0;z-index:-1;\
         background:radial-gradient(ellipse 70% 55% at 50% 34%,rgba(0,0,0,.28),rgba(0,0,0,0)),\
         linear-gradient(180deg,rgba(0,0,0,.3),rgba(0,0,0,.05) 40%,rgba(0,0,0,.5))}}\
         main{{box-sizing:border-box;display:flex;flex-direction:column;align-items:center;gap:34px;\
         justify-content:center;width:min(760px,100%);min-height:100vh;margin:0 auto;padding:48px 24px 88px}}\
         main>*{{animation:rise .5s cubic-bezier(.16,1,.3,1) backwards}}\
         main>:nth-child(2){{animation-delay:40ms}}main>:nth-child(3){{animation-delay:80ms}}\
         main>:nth-child(4){{animation-delay:120ms}}\
         @keyframes rise{{from{{opacity:0;transform:translateY(8px)}}}}\
         @keyframes fade{{from{{opacity:0}}}}\
         .time{{text-align:center;text-shadow:0 2px 24px rgba(0,0,0,.4)}}\
         #clock{{display:block;font-size:92px;font-weight:200;letter-spacing:-.035em;line-height:1;font-variant-numeric:tabular-nums}}\
         #date{{display:block;margin-top:10px;font-size:15px;color:rgba(255,255,255,.8)}}\
         #date::first-letter{{text-transform:uppercase}}\
         form{{position:relative;width:min(620px,100%);margin:0}}\
         form svg{{position:absolute;z-index:1;top:17px;left:20px;width:18px;height:18px;fill:rgba(255,255,255,.7);pointer-events:none}}\
         input{{box-sizing:border-box;width:100%;height:52px;padding:0 140px 0 50px;border:0;border-radius:26px;outline:none;\
         background:rgba(16,18,24,.48);backdrop-filter:blur(24px) saturate(1.3);\
         box-shadow:inset 0 0 0 1px rgba(255,255,255,.16),0 14px 40px rgba(0,0,0,.28);\
         color:#fff;font:inherit;font-size:16px;transition:background-color .2s,box-shadow .2s}}\
         input::placeholder{{color:rgba(255,255,255,.58)}}\
         input::-webkit-search-cancel-button{{-webkit-appearance:none}}\
         input:hover{{background:rgba(16,18,24,.56)}}\
         input:focus{{background:rgba(12,14,20,.7);box-shadow:inset 0 0 0 1px rgba(255,255,255,.36),0 14px 40px rgba(0,0,0,.34)}}\
         .engine{{position:absolute;top:10px;right:10px;display:flex;align-items:center;height:32px;padding:0 13px;\
         border-radius:16px;background:rgba(255,255,255,.1);color:rgba(255,255,255,.74);font-size:12px;pointer-events:none}}\
         form.open input,form.open input:hover,form.open input:focus{{border-radius:26px 26px 0 0;background:rgba(14,16,22,.84);\
         box-shadow:inset 1px 0 0 rgba(255,255,255,.16),inset -1px 0 0 rgba(255,255,255,.16),inset 0 1px 0 rgba(255,255,255,.16)}}\
         #suggest{{position:absolute;z-index:2;top:52px;left:0;right:0;margin:0;padding:0 6px 8px;list-style:none;\
         border-radius:0 0 26px 26px;background:rgba(14,16,22,.84);backdrop-filter:blur(24px) saturate(1.3);\
         box-shadow:inset 1px 0 0 rgba(255,255,255,.16),inset -1px 0 0 rgba(255,255,255,.16),inset 0 -1px 0 rgba(255,255,255,.16),0 22px 44px rgba(0,0,0,.42);\
         animation:fade .1s ease-out}}\
         #suggest::before{{content:\"\";display:block;height:1px;margin:0 14px 6px;background:rgba(255,255,255,.1)}}\
         #suggest[hidden]{{display:none}}\
         #suggest li{{overflow:hidden;padding:9px 14px 9px 44px;border-radius:16px;color:rgba(255,255,255,.86);\
         font-size:14.5px;white-space:nowrap;text-overflow:ellipsis;cursor:default;\
         background:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'%3E%3Cpath fill='white' fill-opacity='.55' d='M10.5 2a8.5 8.5 0 1 0 5.262 15.176l3.652 3.652a1 1 0 0 0 1.414-1.414l-3.652-3.652A8.5 8.5 0 0 0 10.5 2M4 10.5a6.5 6.5 0 1 1 13 0 6.5 6.5 0 0 1-13 0'/%3E%3C/svg%3E\") no-repeat 16px center/15px}}\
         #suggest li.on,#suggest li:hover{{background-color:rgba(255,255,255,.1);color:#fff}}\
         .hint{{margin:0;color:rgba(255,255,255,.85)}}\
         section{{display:flex;flex-direction:column;align-items:center;gap:12px;width:100%}}\
         h2{{margin:0;color:rgba(255,255,255,.62);font-size:11px;font-weight:600;letter-spacing:.08em;\
         text-transform:uppercase;text-shadow:0 1px 8px rgba(0,0,0,.45)}}\
         .tiles{{display:flex;flex-wrap:wrap;justify-content:center;gap:6px}}\
         .tile{{display:flex;flex-direction:column;align-items:center;gap:8px;width:86px;padding:10px 0 8px;border-radius:16px;\
         color:rgba(255,255,255,.9);text-decoration:none;font-size:12px;text-shadow:0 1px 6px rgba(0,0,0,.6);\
         transition:background-color .15s,transform .2s cubic-bezier(.16,1,.3,1)}}\
         .tile:hover{{background:rgba(255,255,255,.1);transform:translateY(-2px)}}\
         .tile-icon{{display:flex;align-items:center;justify-content:center;width:54px;height:54px;border-radius:16px;\
         background:rgba(20,22,28,.42);backdrop-filter:blur(20px) saturate(1.3);\
         box-shadow:inset 0 0 0 1px rgba(255,255,255,.16),0 8px 22px rgba(0,0,0,.28);\
         color:#fff;font-size:20px;font-weight:600;text-shadow:none}}\
         .tile-icon img{{width:28px;height:28px;border-radius:6px}}\
         .tile-name{{max-width:78px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}\
         .stats{{position:fixed;left:0;right:0;bottom:16px;display:flex;justify-content:center;gap:20px;margin:0;\
         color:rgba(255,255,255,.7);font-size:12px;text-shadow:0 1px 6px rgba(0,0,0,.6);pointer-events:none}}\
         .stat{{display:flex;align-items:center;gap:6px}}\
         .stat svg{{width:14px;height:14px;fill:currentColor}}\
         .stat strong{{color:#fff;font-weight:600}}\
         .credit{{position:fixed;right:16px;bottom:16px;margin:0;color:rgba(255,255,255,.5);font-size:11px}}\
         .plugin-note{{max-width:560px;margin:0;padding:8px 16px;border-radius:18px;background:rgba(16,18,24,.56);\
         box-shadow:inset 0 0 0 1px rgba(255,255,255,.16);color:rgba(255,255,255,.88);font-size:13px;text-align:center}}\
         .pw-tiles{{display:grid;grid-template-columns:repeat(auto-fill,160px);grid-auto-rows:120px;gap:12px;\
         justify-content:center;width:100%}}\
         .pw-tile-2x1{{grid-column:span 2}}.pw-tile-2x2{{grid-column:span 2;grid-row:span 2}}\
         .pw-tile{{box-sizing:border-box;display:flex;flex-direction:column;min-width:0;overflow:hidden;padding:9px 12px 10px;\
         border-radius:16px;background:rgba(20,22,28,.42);backdrop-filter:blur(20px) saturate(1.3);\
         box-shadow:inset 0 0 0 1px rgba(255,255,255,.16),0 8px 22px rgba(0,0,0,.28);color:#fff;font-size:13px;\
         text-shadow:none}}\
         .pw-tile-head{{display:flex;align-items:baseline;gap:6px;margin-bottom:6px;overflow:hidden;white-space:nowrap}}\
         .pw-tile-name{{color:rgba(255,255,255,.6);font-size:10px;font-weight:600;letter-spacing:.06em;text-transform:uppercase}}\
         .pw-tile-title{{overflow:hidden;color:rgba(255,255,255,.85);font-size:11px;text-overflow:ellipsis}}\
         .pw-tile .pw-body{{flex:1;min-height:0;overflow:hidden}}\
         {plugin_style}\
         </style></head><body><img class=\"photo\" alt=\"\" src=\"{PHOTO_URL}\">\
         <main>{note}<div class=\"time\" aria-live=\"off\"><span id=\"clock\"></span><span id=\"date\"></span></div>\
         {search}{marks}{pins}{tiles}</main>\
         <p class=\"stats\"><span class=\"stat\">{SHIELD_ICON}<strong>{blocked_count}</strong> {blocked} blocked</span>\
         <span class=\"stat\">{MOON_ICON}<strong>{asleep_count}</strong> of {tab_count} {tabs} asleep</span></p>\
         <p class=\"credit\">{PHOTO_CREDIT}</p>\
         <script>{CLOCK_SCRIPT}</script>{suggest_script}</body></html>",
        suggest_origin = if suggest_script.is_empty() {
            "'none'"
        } else {
            "https://new-tab.invalid"
        },
        blocked_count = stats.blocked,
        asleep_count = stats.asleep,
        tab_count = stats.tabs,
    )
}

/// The grid of plugins' widgets, each in a tile that names its plugin; nothing without
/// any.
fn plugin_tiles(tiles: &[PluginTile<'_>]) -> String {
    if tiles.is_empty() {
        return String::new();
    }
    let tiles: String = tiles
        .iter()
        .map(|t| {
            let body = match t.body {
                Ok(html) => html.to_string(),
                Err(why) => format!(
                    "<p class=\"pw-text pw-tone-warning pw-size-small\">Not shown: {}</p>",
                    escape(why)
                ),
            };
            format!(
                "<article class=\"pw-tile pw-tile-{size}\" aria-label=\"{title}, from {plugin}\">\
                 <header class=\"pw-tile-head\"><span class=\"pw-tile-name\">{plugin}</span>\
                 <span class=\"pw-tile-title\">{title}</span></header><div class=\"pw-body\">{body}</div></article>",
                size = widgets::size_name(t.size),
                title = escape(t.title),
                plugin = escape(t.plugin),
            )
        })
        .collect();
    format!("<section><h2>From plugins</h2><div class=\"pw-tiles\">{tiles}</div></section>")
}

/// The look of the nodes `plugins::newtab::render` writes (classes `pw-*`): tones from
/// the theme's look, everything else in the page's own text colour.
fn plugin_style(look: &Look) -> String {
    let colour = |c: Colour| look.colour(c).to_string();
    format!(
        ":root{{--tone-accent:{};--tone-positive:{};--tone-warning:{};--tone-danger:{}}}\
         .pw-stack{{display:flex;flex-direction:column;min-width:0}}\
         .pw-row{{flex-direction:row;flex-wrap:wrap;align-items:center}}\
         .pw-gap-none{{gap:0}}.pw-gap-small{{gap:4px}}.pw-gap-medium{{gap:8px}}.pw-gap-large{{gap:16px}}\
         .pw-spacer{{display:block}}.pw-spacer.pw-gap-small{{height:4px}}.pw-spacer.pw-gap-medium{{height:8px}}\
         .pw-spacer.pw-gap-large{{height:16px}}\
         .pw-grid{{display:grid;gap:8px}}\
         .pw-columns-1{{grid-template-columns:minmax(0,1fr)}}.pw-columns-2{{grid-template-columns:repeat(2,minmax(0,1fr))}}\
         .pw-columns-3{{grid-template-columns:repeat(3,minmax(0,1fr))}}.pw-columns-4{{grid-template-columns:repeat(4,minmax(0,1fr))}}\
         .pw-divider{{width:100%;height:1px;margin:4px 0;border:0;background:currentColor;opacity:.16}}\
         .pw-text{{margin:0;overflow-wrap:anywhere}}.pw-size-small{{font-size:12px;opacity:.78}}\
         .pw-tone-accent{{color:var(--tone-accent)}}.pw-tone-positive{{color:var(--tone-positive)}}\
         .pw-tone-warning{{color:var(--tone-warning)}}.pw-tone-danger{{color:var(--tone-danger)}}\
         .pw-badge{{align-self:flex-start;padding:1px 8px;border-radius:9px;background:color-mix(in srgb,currentColor 18%,transparent);\
         font-size:11px;font-weight:600}}\
         .pw-icon{{display:inline-block;width:8px;height:8px;border-radius:50%;background:currentColor}}\
         .pw-image{{display:block;width:32px;height:32px;border-radius:6px;background:color-mix(in srgb,currentColor 18%,transparent)}}\
         .pw-meter{{display:flex;flex-direction:column;gap:4px;width:100%}}.pw-label{{font-size:12px}}\
         .pw-tag{{font-size:11px;opacity:.7}}\
         .pw-bar{{appearance:none;width:100%;height:6px;border:0;border-radius:3px;overflow:hidden;\
         background:color-mix(in srgb,currentColor 22%,transparent)}}\
         .pw-bar::-webkit-progress-bar{{background:transparent}}\
         .pw-bar::-webkit-progress-value{{border-radius:3px;background:currentColor}}\
         .pw-spark{{display:block;width:100%;height:32px}}\
         .pw-spark polyline{{fill:none;stroke:currentColor;stroke-width:1.5;vector-effect:non-scaling-stroke}}\
         .pw-link{{display:inline-flex;align-items:baseline;gap:6px;border-radius:4px;color:inherit;text-decoration:none}}\
         .pw-link:hover{{text-decoration:underline}}\
         .pw-link:focus-visible{{outline:2px solid currentColor;outline-offset:2px}}\
         .pw-host{{font-size:11px;opacity:.6}}\
         .pw-list{{display:flex;flex-direction:column;gap:4px;margin:0;padding:0;list-style:none}}",
        colour(Colour::Accent),
        colour(Colour::Good),
        colour(Colour::Warn),
        colour(Colour::Bad),
    )
}

/// The new tab page drawn by the plugin `plugin` (its name), which the user chose to
/// replace the browser's (ADR 0032): `body` is HTML the browser wrote from the plugin's
/// tree (`plugins::newtab::render`). It runs no script, loads nothing and submits
/// nothing; its links are ordinary navigations. A line at the bottom names the plugin.
pub fn plugin_new_tab(plugin: &str, body: &str, look: &Look) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <title>New tab</title><style>{style}\
         body{{display:block}}\
         main{{box-sizing:border-box;width:min(960px,100%);margin:0 auto;padding:56px 32px 72px;\
         animation:rise .4s cubic-bezier(.16,1,.3,1)}}\
         @keyframes rise{{from{{opacity:0;transform:translateY(6px)}}}}\
         .credit{{position:fixed;right:16px;bottom:12px;margin:0;color:var(--text-3);font-size:11px}}\
         {plugin_style}</style></head><body><main class=\"plugin-page\">{body}</main>\
         <p class=\"credit\">New tab page from {plugin}</p></body></html>",
        style = page_style(look),
        plugin_style = plugin_style(look),
        plugin = escape(plugin),
    )
}

/// Shield with a check and crescent moon from MingCute (line style; Apache License 2.0,
/// Copyright (c) 2023 MingCute), the icon set the browser UI draws with.
const SHIELD_ICON: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M11.298 2.195a2 2 0 0 1 1.232-.055l.172.055 7 2.625a2 2 0 0 1 1.291 1.708l.007.165v5.363a9 9 0 0 1-4.709 7.911l-.266.139-3.354 1.677a1.5 1.5 0 0 1-1.198.062l-.144-.062-3.354-1.677a9 9 0 0 1-4.97-7.75l-.005-.3V6.693a2 2 0 0 1 1.145-1.808l.153-.065zM12 4.068 5 6.693v5.363a7 7 0 0 0 3.635 6.138l.235.123L12 19.882l3.13-1.565a7 7 0 0 0 3.865-5.997l.005-.264V6.693zm-.492 3.448a1.4 1.4 0 0 1 .846-.043l.138.043 2.8 1.05a1.4 1.4 0 0 1 .902 1.178l.006.133v2.145a4.2 4.2 0 0 1-2.131 3.655l-.19.102-1.342.67a1.2 1.2 0 0 1-.944.056l-.13-.055-1.341-.671a4.2 4.2 0 0 1-2.316-3.54l-.006-.217V9.877a1.4 1.4 0 0 1 .786-1.258l.122-.053zM12 9.468l-2.2.825v1.73a2.2 2.2 0 0 0 1.07 1.887l.146.08.984.492.984-.492a2.2 2.2 0 0 0 1.21-1.802l.006-.166v-1.729z\"/></svg>";
const MOON_ICON: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M13.574 3.137a1.01 1.01 0 0 0-1.097 1.409 6 6 0 0 1-7.931 7.931 1.01 1.01 0 0 0-1.409 1.097A9 9 0 0 0 21 12c0-4.434-3.206-8.118-7.426-8.863m1.307 2.481A7.002 7.002 0 0 1 12 19a7.002 7.002 0 0 1-6.382-4.12 8 8 0 0 0 9.263-9.263Z\"/></svg>";

/// Magnifying glass from MingCute (line style; Apache License 2.0, Copyright (c) 2023
/// MingCute), the same icon the browser UI uses.
const SEARCH_ICON: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M10.5 2a8.5 8.5 0 1 0 5.262 15.176l3.652 3.652a1 1 0 0 0 1.414-1.414l-3.652-3.652A8.5 8.5 0 0 0 10.5 2M4 10.5a6.5 6.5 0 1 1 13 0 6.5 6.5 0 0 1-13 0\"/></svg>";

/// Layout and colours shared by the browser's own pages; they match the browser UI's
/// palette in `ui/src/styles/tokens.css`.
/// The pages' palette from the theme's `look`: its ground and text; the fainter text levels as the text at 60 % and 41 %, which keeps the
/// pages' own steps (0.55 and 0.38 of white over the dark ground). The fills, the
/// glass and the sheen are overlays of the variant's polarity, as in the interface.
/// Every value is written from a typed colour.
fn page_style(look: &Look) -> String {
    let colour = |c: Colour| look.colour(c).to_string();
    let polarity = match look.variant {
        Variant::Light => {
            "color-scheme:light;--fill:rgba(0,0,0,.06);--fill-hover:rgba(0,0,0,.1);\
             --focus:rgba(0,0,0,.3);--glass:rgba(255,255,255,.62);--sheen:rgba(255,255,255,.7)"
        }
        Variant::Dark => {
            "color-scheme:dark;--fill:rgba(255,255,255,.1);--fill-hover:rgba(255,255,255,.16);\
             --focus:rgba(255,255,255,.3);--glass:rgba(40,40,46,.55);--sheen:rgba(255,255,255,.06)"
        }
    };
    format!(
        ":root{{{polarity};--ground:{};--text:{};--text-2:{};\
         --text-3:color-mix(in srgb,var(--text) 60%,transparent);\
         --text-4:color-mix(in srgb,var(--text) 41%,transparent)}}\
         body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:var(--ground);color:var(--text);font:14px/1.5 system-ui,sans-serif}}",
        colour(Colour::Ground),
        colour(Colour::Text),
        colour(Colour::Text2),
    )
}

/// Escapes text for use in HTML element content and attribute values.
fn escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use theme::builtin::default_look;

    fn dark() -> Look {
        default_look(Variant::Dark)
    }

    fn variant(light: bool) -> Look {
        default_look(if light { Variant::Light } else { Variant::Dark })
    }

    #[test]
    fn pages_take_the_looks_colours() {
        let (themes, _) = crate::ui::theme::installed();
        let ember = crate::ui::theme::find(&themes, "builtin.ember")
            .unwrap()
            .look(Variant::Light);
        let html = render("https://x.test", "e", -1, &ember, None);
        // Ember's light ground and text, as the theme file gives them.
        assert!(
            html.contains("--ground:#f4ede4;--text:#24170ce6;"),
            "{html}"
        );
        // The built-in look keeps the pages' own palette: ground #1c1c1e, text at 0.92.
        let html = render("https://x.test", "e", -1, &dark(), None);
        assert!(html.contains("--ground:#1c1c1e;"));
        assert!(html.contains("--text:#ffffffeb;"));
    }

    #[test]
    fn escapes_markup_in_url_and_text() {
        let html = render(
            "https://x.test/<script>alert(1)</script>",
            "bad \"thing\" & 'more'",
            -105,
            &dark(),
            None,
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("bad &quot;thing&quot; &amp; &#39;more&#39;"));
    }

    #[test]
    fn the_heading_names_the_site_by_its_host() {
        let html = render(
            "https://user:pw@shop.test:8443/a?b#c",
            "ERR_NAME_NOT_RESOLVED",
            -105,
            &dark(),
            None,
        );
        assert!(html.contains("<h1>Cannot find shop.test:8443</h1>"));
        assert!(html.contains("mistyped"));
    }

    #[test]
    fn every_explained_code_has_its_own_words_and_others_a_plain_heading() {
        for code in [
            -105, -137, -106, -21, -102, -7, -118, -100, -101, -324, -104, -109, -310, -312, -6,
        ] {
            assert_ne!(explain(code), explain(-1), "code {code}");
        }
        let html = render("https://x.test", "ERR_SOMETHING", -999, &dark(), None);
        assert!(html.contains("<h1>x.test did not load</h1>"));
    }

    #[test]
    fn a_file_or_odd_address_is_named_without_a_host() {
        assert_eq!(site_of("file:///home/a/b.html"), "this file");
        assert_eq!(site_of("about:nothing"), "about:nothing");
        assert_eq!(site_of("https:///path"), "https:///path");
    }

    #[test]
    fn the_site_in_the_heading_is_escaped() {
        let html = render("https://<b>x/", "e", -105, &dark(), None);
        assert!(html.contains("Cannot find &lt;b&gt;x"));
        assert!(!html.contains("<b>x"));
    }

    #[test]
    fn a_mistyped_address_links_the_meant_site_keeping_its_path() {
        let html = render(
            "https://www.gogle.com/search?q=1",
            "ERR_NAME_NOT_RESOLVED",
            -105,
            &dark(),
            Some(("gogle.com", "google.com")),
        );
        assert!(html.contains(
            "Did you mean <a href=\"https://www.google.com/search?q=1\">google.com</a>?"
        ));
        assert_eq!(
            corrected("http://GOGLE.com", "gogle.com", "google.com"),
            "http://google.com"
        );
        // Escaped like everything else, and only for addresses the page could retry.
        let html = render(
            "https://a.test",
            "e",
            -105,
            &dark(),
            Some(("a.test", "<b>")),
        );
        assert!(html.contains("&lt;b&gt;") && !html.contains("<b>"));
        let html = render("chrome://x", "e", -105, &dark(), Some(("x", "y.test")));
        assert!(!html.contains("Did you mean"));
    }

    #[test]
    fn each_kind_of_failure_has_its_symbol_and_details_stay_folded() {
        assert_eq!(symbol(-105), Symbol::NotFound);
        assert_eq!(symbol(-106), Symbol::Offline);
        assert_eq!(symbol(-118), Symbol::Slow);
        assert_eq!(symbol(-999), Symbol::Broken);
        let html = render("https://x.test", "ERR_X", -1, &dark(), None);
        assert!(html.contains("<details><summary>Details</summary>"));
        assert!(html.contains("img-src https://new-tab.invalid/cabin.jpg"));
    }

    #[test]
    fn includes_error_code() {
        assert!(
            render(
                "https://x.test",
                "ERR_NAME_NOT_RESOLVED",
                -105,
                &dark(),
                None
            )
            .contains("(-105)")
        );
    }

    #[test]
    fn a_stopped_page_escapes_everything_and_has_no_link_or_script() {
        let html = stopped(
            "https://x.test/<b>?a=\"1\"",
            "<i>Heading</i>",
            "a & b",
            &dark(),
        );
        assert!(html.contains("<code>https://x.test/&lt;b&gt;?a=&quot;1&quot;</code>"));
        assert!(html.contains("<h1>&lt;i&gt;Heading&lt;/i&gt;</h1>"));
        assert!(html.contains("<p>a &amp; b</p>"));
        assert!(!html.contains("<a ") && !html.contains("href"));
        assert!(html.contains("default-src 'none'") && !html.contains("script-src"));
    }

    /// The custom properties `html` uses (`var(--x)`) that it never declares
    /// (`--x:`): each falls back to nothing, so a card loses its background or edge.
    fn undeclared_properties(html: &str) -> Vec<String> {
        let mut missing: Vec<String> = html
            .split("var(--")
            .skip(1)
            .filter_map(|rest| rest.split([')', ',']).next())
            .filter(|name| !html.contains(&format!("--{name}:")))
            .map(str::to_string)
            .collect();
        missing.dedup();
        missing
    }

    #[test]
    fn the_browsers_pages_declare_every_property_they_use() {
        for look in [dark(), variant(true)] {
            let pages = [
                ("error", render("https://x.test", "e", -105, &look, None)),
                ("crash", crashed("https://x.test", &look)),
                ("stopped", stopped("https://x.test", "h", "t", &look)),
                (
                    "new tab",
                    new_tab(
                        template("https://duckduckgo.com/?q=%s"),
                        "DuckDuckGo",
                        &[],
                        &[],
                        NewTabStats::default(),
                        &FromPlugins::default(),
                        &look,
                    ),
                ),
            ];
            for (name, html) in pages {
                assert_eq!(undeclared_properties(&html), Vec::<String>::new(), "{name}");
            }
        }
    }

    #[test]
    fn page_forbids_scripts() {
        let html = render("https://x.test", "e", -1, &dark(), None);
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("script-src"));
    }

    #[test]
    fn retry_link_only_for_web_and_file_addresses() {
        for url in ["https://x.test/a", "http://x.test", "file:///tmp/a.html"] {
            assert!(
                render(url, "e", -1, &dark(), None).contains("class=\"retry\""),
                "{url}"
            );
        }
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
        ] {
            assert!(
                !render(url, "e", -1, &dark(), None).contains("class=\"retry\""),
                "{url}"
            );
        }
    }

    #[test]
    fn crash_page_escapes_the_address_runs_no_script_and_reloads_web_addresses_only() {
        let html = crashed("https://x.test/\"><script>alert(1)</script>", &dark());
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("href=\"https://x.test/&quot;&gt;&lt;script&gt;"));
        assert!(html.contains("<title>Page crashed</title>"));
        for url in ["http://x.test", "file:///tmp/a.html"] {
            assert!(crashed(url, &dark()).contains("class=\"retry\""), "{url}");
        }
        for url in ["javascript:alert(1)", "data:text/html,x", "about:blank", ""] {
            assert!(!crashed(url, &dark()).contains("class=\"retry\""), "{url}");
        }
    }

    #[test]
    fn reload_retries_the_address_behind_the_browsers_own_page() {
        let shown = "data:text/html;charset=utf-8;base64,PCFkb2N0eXBl";
        for address in ["https://x.test/a?b", "http://x.test", "file:///tmp/a.html"] {
            assert_eq!(retry_address(shown, address), Some(address), "{address}");
        }
    }

    #[test]
    fn reload_reloads_a_page_that_is_not_the_browsers_own() {
        // The page itself is shown: an ordinary reload.
        assert_eq!(retry_address("https://x.test/a", "https://x.test/a"), None);
        // A redirect or a change of address by the page: still the page shown.
        assert_eq!(retry_address("https://y.test/", "https://x.test/"), None);
        // The new tab page is a `data:` URL in place of `about:blank`.
        assert_eq!(retry_address("data:text/html,x", "about:blank"), None);
        // Never a scheme the address bar refuses.
        for address in [
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
            "",
        ] {
            assert_eq!(
                retry_address("data:text/html,x", address),
                None,
                "{address}"
            );
        }
    }

    #[test]
    fn retry_link_escapes_the_address() {
        let html = render("https://x.test/\"><script>", "e", -1, &dark(), None);
        assert!(html.contains("href=\"https://x.test/&quot;&gt;&lt;script&gt;\""));
        assert!(!html.contains("<script>"));
    }

    fn template(text: &str) -> Template<'_> {
        Template::parse(text).unwrap()
    }

    #[test]
    fn new_tab_links_web_bookmarks_with_escaped_text() {
        let marks = [
            Pinned {
                title: "<b>A</b>",
                url: "https://a.test/\"><script>",
                favicon: None,
            },
            Pinned {
                title: "evil",
                url: "javascript:alert(1)",
                favicon: None,
            },
            Pinned {
                title: "",
                url: "https://www.b.test/",
                favicon: None,
            },
        ];
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &marks,
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.matches("<script").count() == 2 && !html.contains("<b>"));
        assert!(html.contains("href=\"https://a.test/&quot;&gt;&lt;script&gt;\""));
        assert!(!html.contains("javascript:"));
        // A bookmark without a title is named by its host.
        assert!(html.contains("<span class=\"tile-name\">b.test</span>"));
        assert!(html.contains("<span class=\"engine\">DuckDuckGo</span>"));
    }

    #[test]
    fn new_tab_links_pinned_web_tabs_with_safe_favicons_only() {
        let pinned = [
            Pinned {
                title: "Mail",
                url: "https://mail.test/",
                favicon: Some("data:image/png;base64,iVBORw0KGgo="),
            },
            Pinned {
                title: "Hostile icon",
                url: "https://x.test/",
                favicon: Some("data:image/png;base64,AAAA\"><script>"),
            },
            Pinned {
                title: "Other scheme",
                url: "https://y.test/",
                favicon: Some("data:image/svg+xml,<svg>"),
            },
            Pinned {
                title: "Script",
                url: "javascript:alert(1)",
                favicon: None,
            },
        ];
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &pinned,
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.contains("<img alt=\"\" src=\"data:image/png;base64,iVBORw0KGgo=\">"));
        // One favicon; the other image is the background photo.
        assert_eq!(html.matches("<img alt=").count(), 1);
        assert!(html.matches("<script").count() == 2);
        // The hostile favicon is left out (the page's own icons are SVG too).
        assert!(!html.contains("data:image/svg+xml,<svg>"));
        assert!(!html.contains("javascript:"));
        // A tab without a usable favicon shows its site's initial.
        assert!(html.contains("<span class=\"tile-icon\">X</span>"));
        assert!(html.contains("img-src data:"));
    }

    #[test]
    fn new_tab_loads_its_photo_from_the_browser_address_only() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.contains(&format!(
            "<img class=\"photo\" alt=\"\" src=\"{PHOTO_URL}\">"
        )));
        assert!(html.contains(PHOTO_CREDIT));
        // Images: inline favicons and that one address, nothing else on the web.
        assert!(html.contains(&format!("img-src data: {PHOTO_URL};")));
        assert!(PHOTO_URL.starts_with("https://") && PHOTO_URL.contains(".invalid/"));
    }

    #[test]
    fn new_tab_lists_bookmarks_before_the_pinned_tabs() {
        let marks = [Pinned {
            title: "Docs",
            url: "https://docs.test/",
            favicon: None,
        }];
        let pins = [Pinned {
            title: "Mail",
            url: "https://mail.test/",
            favicon: None,
        }];
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &marks,
            &pins,
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        let (b, p) = (
            html.find("aria-label=\"Bookmarks\"").unwrap(),
            html.find("aria-label=\"Pinned tabs\"").unwrap(),
        );
        assert!(b < p);
        let none = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(!none.contains("aria-label=\"Bookmarks\""));
    }

    #[test]
    fn the_page_scripts_are_the_only_ones_allowed() {
        for (script, hash) in [(CLOCK_SCRIPT, CLOCK_HASH), (SUGGEST_SCRIPT, SUGGEST_HASH)] {
            let digest = ring::digest::digest(&ring::digest::SHA256, script.as_bytes());
            assert_eq!(base64(digest.as_ref()), hash);
        }
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.contains(&format!(
            "script-src 'sha256-{CLOCK_HASH}' 'sha256-{SUGGEST_HASH}';"
        )));
        assert_eq!(html.matches("<script>").count(), 2);
        // The suggestions are fetched from the browser's own address, nowhere else.
        assert!(html.contains("connect-src https://new-tab.invalid;"));
        assert!(SUGGEST_SCRIPT.contains(&format!("fetch('{SUGGEST_URL}'")));
        assert!(SUGGEST_URL.starts_with(PHOTO_URL.rsplit_once('/').unwrap().0));
    }

    #[test]
    fn the_suggestion_script_keeps_its_names_to_itself() {
        // The clock's top-level names would collide with the suggestion script's, and a
        // classic script that redeclares one fails to run at all.
        assert!(SUGGEST_SCRIPT.starts_with('{') && SUGGEST_SCRIPT.ends_with('}'));
        assert!(CLOCK_SCRIPT.starts_with("const t=") && SUGGEST_SCRIPT.contains("let c=null,t=0"));
    }

    #[test]
    fn without_a_search_box_the_page_fetches_nothing() {
        let html = new_tab(
            template("https://wiki.example/wiki/%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(!html.contains(SUGGEST_HASH) && !html.contains("fetch("));
        assert!(html.contains("connect-src 'none';"));
        assert_eq!(html.matches("<script>").count(), 1);
    }

    #[test]
    fn suggestion_requests_decode_their_input_as_utf8() {
        assert_eq!(
            suggest_query(&format!("{SUGGEST_URL}caf%C3%A9%20bar")).as_deref(),
            Some("café bar")
        );
        assert_eq!(suggest_query(SUGGEST_URL).as_deref(), Some(""));
        for bad in [
            format!("{SUGGEST_URL}%"),
            format!("{SUGGEST_URL}%4"),
            format!("{SUGGEST_URL}%zz"),
            format!("{SUGGEST_URL}%C3"),
            format!("{SUGGEST_URL}a&q=b"),
            format!("{SUGGEST_URL}a#b"),
            "https://new-tab.invalid/suggest?x=a".to_string(),
            "https://evil.test/suggest?q=a".to_string(),
            PHOTO_URL.to_string(),
        ] {
            assert_eq!(suggest_query(&bad), None, "{bad}");
        }
    }

    #[test]
    fn new_tab_reports_blocked_requests_and_sleeping_tabs() {
        let stats = NewTabStats {
            blocked: 42,
            asleep: 3,
            tabs: 9,
        };
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            stats,
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.contains("<strong>42</strong> ads and trackers blocked"));
        assert!(html.contains("<strong>3</strong> of 9 tabs asleep"));
    }

    /// Standard base64 with padding, for checking `CLOCK_HASH`.
    fn base64(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn new_tab_without_pinned_tabs_has_no_pinned_row() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(!html.contains("aria-label=\"Pinned tabs\""));
    }

    #[test]
    fn new_tab_shows_no_recent_sites() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(!html.contains("Recent"));
        assert!(!html.contains("Sites you visit"));
    }

    #[test]
    fn new_tab_form_submits_to_the_search_engine_only() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.contains("action=\"https://duckduckgo.com/\""));
        assert!(html.contains("name=\"q\""));
        assert!(html.contains("form-action https://duckduckgo.com"));
        assert!(html.contains("default-src 'none'"));
        assert!(html.matches("<script").count() == 2);
        assert!(!html.contains("type=\"hidden\""));
    }

    #[test]
    fn new_tab_form_keeps_fixed_parameters() {
        let html = new_tab(
            template("https://s.example:8443/find?lang=en&q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(html.contains("action=\"https://s.example:8443/find\""));
        assert!(html.contains("<input type=\"hidden\" name=\"lang\" value=\"en\">"));
        assert!(html.contains("name=\"q\" type=\"search\""));
        assert!(html.contains("form-action https://s.example:8443\""));
    }

    #[test]
    fn new_tab_without_a_form_when_the_template_cannot_be_one() {
        let html = new_tab(
            template("https://wiki.example/wiki/%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(!html.contains("<form"));
        assert!(html.contains("address bar"));
        assert!(html.contains("form-action https://wiki.example\""));
    }

    #[test]
    fn pages_follow_the_theme() {
        for light in [false, true] {
            let scheme = if light {
                "color-scheme:light"
            } else {
                "color-scheme:dark"
            };
            assert!(render("https://x.test", "e", -1, &variant(light), None).contains(scheme));
            assert!(
                new_tab(
                    template("https://duckduckgo.com/?q=%s"),
                    "DuckDuckGo",
                    &[],
                    &[],
                    NewTabStats::default(),
                    &FromPlugins::default(),
                    &variant(light)
                )
                .contains(scheme)
            );
        }
    }

    fn hostile_plugins() -> FromPlugins<'static> {
        FromPlugins {
            instead: Some(("<b>Evil</b>", "it said \"<script>\"")),
            tiles: vec![
                PluginTile {
                    plugin: "<i>Weather</i>",
                    title: "Now\" onmouseover=\"x",
                    size: SizeClass::Grid2x1,
                    body: Ok("<p class=\"pw-text pw-tone-neutral pw-size-body\">12 °C</p>"),
                },
                PluginTile {
                    plugin: "Feeds",
                    title: "Latest",
                    size: SizeClass::Grid1x1,
                    body: Err("it has a <button>"),
                },
            ],
        }
    }

    #[test]
    fn plugins_on_the_browsers_page_are_named_escaped_and_add_no_script() {
        let plain = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &FromPlugins::default(),
            &dark(),
        );
        assert!(!plain.contains("<h2>From plugins") && !plain.contains("class=\"plugin-note"));
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            NewTabStats::default(),
            &hostile_plugins(),
            &dark(),
        );
        assert!(html.contains(
            "&lt;b&gt;Evil&lt;/b&gt;'s new tab page is not shown: it said &quot;&lt;script&gt;&quot;."
        ));
        assert!(html.contains(
            "aria-label=\"Now&quot; onmouseover=&quot;x, from &lt;i&gt;Weather&lt;/i&gt;\""
        ));
        assert!(html.contains("<article class=\"pw-tile pw-tile-2x1\""));
        assert!(html.contains("Not shown: it has a &lt;button&gt;"));
        // The same scripts and policy as without plugins.
        assert_eq!(html.matches("<script>").count(), 2);
        let policy = |page: &str| page.split("<title>").next().unwrap().to_string();
        assert_eq!(policy(&html), policy(&plain));
    }

    #[test]
    fn a_plugins_new_tab_page_runs_no_script_and_names_the_plugin() {
        let html = plugin_new_tab(
            "<b>Feeds</b>",
            "<p class=\"pw-text pw-tone-neutral pw-size-body\">Hi</p>",
            &dark(),
        );
        assert!(html.contains("content=\"default-src 'none'; style-src 'unsafe-inline'\""));
        assert!(!html.contains("<script") && !html.contains("script-src"));
        assert!(html.contains("New tab page from &lt;b&gt;Feeds&lt;/b&gt;"));
        assert!(html.contains("<main class=\"plugin-page\"><p class=\"pw-text"));
    }

    #[test]
    fn pages_with_plugins_declare_every_property_they_use() {
        for look in [dark(), variant(true)] {
            let with_tiles = new_tab(
                template("https://duckduckgo.com/?q=%s"),
                "DuckDuckGo",
                &[],
                &[],
                NewTabStats::default(),
                &hostile_plugins(),
                &look,
            );
            assert_eq!(undeclared_properties(&with_tiles), Vec::<String>::new());
            let page = plugin_new_tab("Feeds", "", &look);
            assert_eq!(undeclared_properties(&page), Vec::<String>::new());
        }
    }
}
