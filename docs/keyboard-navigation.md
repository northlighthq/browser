# Keyboard navigation

Everything in the browser can be reached without a pointer. This page lists the keys
and how they behave. Every key below can be changed in Settings › Keyboard › Shortcuts.

## Moving between the parts of the window

| Keys | What they do |
| --- | --- |
| F6, Shift+F6 | Move the focus to the next or previous part of the window: the address bar, the tab list, an open sheet, the find bar, docked developer tools and the page. From a page, F6 reaches the address bar first. |
| Ctrl+L, Alt+D | Focus the address bar. |
| Escape | Gives the page the focus back from the tab list, the find bar (which it closes) and the address bar once nothing is left to undo there. In a page it stops loading. |
| Shift+F10, Menu key | Open the context menu of what has the focus in the interface (a tab, a group). |

The parts F6 visits and their order are decided in `crates/app/src/input/regions.rs`.

## The tab list

Only the active tab is a stop in the Tab order (a collapsed folder still shows it); the
arrow keys reach the other tabs and the folder rows.

| Keys | What they do |
| --- | --- |
| Up, Down, Home, End | Move between pinned tabs, tabs and folder rows as they are shown. |
| Enter | Shows the focused tab and gives its page the focus. On a folder row, opens or closes the folder. |
| Space | Shows the focused tab and keeps the focus in the list. On a folder row, opens or closes the folder. |
| Left, Right | Close and open a folder (on its row). F2 renames it. |

## Caret browsing

F7 shows a caret in pages' text, moved with the arrow keys; Shift with them selects. As
in Chromium, F7 asks before turning it on until told not to. It applies to every
session, private and container tabs included, and stays on between runs. It is
Chromium's own caret browsing (the `settings.a11y.caretbrowsing.enabled` preference);
if Chromium refuses the preference, the browser turns it off again and says so.

## Link hints

Ctrl+Shift+Space puts a short letter label on every link, button and field in view,
in the page and in the sidebar and top bar. Typing a label clicks its target or
focuses its field; typing its last letter with Shift opens a link in a new tab, in the
same session and group as the page. Backspace takes a letter back; Escape, any other
key or a click takes the labels away. "Show link hints, opening links in a new tab"
has no default key (Vim mode gives it F).

Labels are made of the home row first (`s a d f j k l`, then `e w c m p g h`), are as
short as the number of targets allows, and none is the start of another, so a target is
chosen as soon as its label is complete (`crates/app/src/input/hints.rs`). One set of
labels covers the page and the interface, the page's first.

Ctrl+Shift+Space was chosen because no browser, desktop or input method on Linux uses it
(Ctrl+Space and Alt+Space belong to the input method and the window menu). It reaches
the browser before the page, so that a page that takes every key cannot keep keyboard
users from its links.

How the page side works, and what a page can see:

- The labels are drawn by a script in an isolated world of the page's main frame,
  created through the tab's DevTools channel for each use. The page's own scripts
  cannot see or change that world, and nothing runs in the page's world.
- The labels live in a closed shadow root on one element appended to the page's
  document while they are shown, styled only through the CSSOM, so the page's
  Content-Security-Policy and style sheets neither block nor reach them. When the
  labels go, the element and the script's functions go too; the page's document is as
  it was (an end-to-end check compares it).
- While labels are shown, a page can notice that one element was added to its document
  (with a `MutationObserver`), and can remove it. It cannot read the labels or call
  into the script.
- Only the main frame is labelled: links inside frames from other sites get no label.

## Vim mode

Off by default; Settings › Keyboard › Vim mode turns it on. Single keys then act in
pages, as in Vimium:

| Keys | What they do |
| --- | --- |
| j, k | Scroll a line down or up. |
| d, u | Scroll half a page down or up. |
| gg, G | Scroll to the top or the bottom. |
| H, L | Go back or forward. |
| J, K | Show the previous or next tab. |
| f, F | Show link hints; with F, links open in a new tab. |
| / | Find in the page. |
| x | Close the tab. |
| o | Focus the address bar. |
| t | Open a tab. |
| i | Insert mode: every key goes to the page until Escape. |

Vim keys never act while a field or editor of the page has the focus, while the page is
fullscreen (it may have locked the keyboard), while link hints are shown, in insert
mode, or with Ctrl, Alt or Meta held. The page hears every key first: a key it handles
itself is never taken. Keys are read as the keyboard layout types them, so `/` works
on layouts where it needs Shift. A two-key sequence waits one second for its second
key, as Vim's `timeoutlen`.

Each binding can be changed or removed in the settings: one or two visible characters
per binding, and no binding may be the start of another (`g` and `gg` cannot both be
bound). Escape always leaves insert mode and is not a binding. The rules are in
`crates/app/src/input/vim.rs`.

Pages are scrolled by a script in an isolated world of the main frame, kept for the
document's life; nothing runs in the page's own world, whose scrolling functions the
page could replace. The element scrolled is the one under the focus or the middle of
the window that scrolls, else the document; scrolling is smooth unless the system asks
for reduced motion.

## High contrast

While the system asks for more contrast or forces its colours, the browser draws with
its High contrast theme. See [themes.md](themes.md).
