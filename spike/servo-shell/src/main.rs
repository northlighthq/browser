//! Minimal Servo shell used to evaluate Servo as a replacement engine.
//!
//! One winit window, one `WindowRenderingContext`, several `WebView`s (tabs) of which
//! only the active one is shown and painted. Tabs are switched from the keyboard.
//! Everything else is forwarded to the active web view. This is a throwaway prototype:
//! it follows the shape of Servo's `winit_minimal` example and servoshell, not the
//! browser's own conventions.
//!
//! Usage:
//!   servo-shell [--multiprocess] [--sandbox] [--profile DIR] [--urls-file FILE] [URL|PATH]...
//!
//! Keys: Ctrl+Tab / Ctrl+Shift+Tab next/previous tab, Ctrl+1..9 select tab,
//! Ctrl+T new tab (about:blank), Ctrl+W close tab, Ctrl+L print the active URL,
//! Ctrl+R reload, Alt+Left/Right history.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use euclid::Scale;
use servo::{
    Code, CreateNewWebViewRequest, DevicePoint, EventLoopWaker, InputEvent, Key, KeyState,
    KeyboardEvent, LoadStatus, Location, Modifiers, MouseButton, MouseButtonAction,
    MouseButtonEvent, MouseMoveEvent, NamedKey, Opts, PermissionRequest, RenderingContext, Servo,
    ServoBuilder, WebView, WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode,
    WindowRenderingContext,
};
use url::Url;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey as WinitNamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Window, WindowId};

struct Args {
    multiprocess: bool,
    sandbox: bool,
    profile: Option<PathBuf>,
    urls: Vec<Url>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        multiprocess: false,
        sandbox: false,
        profile: None,
        urls: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--multiprocess" => args.multiprocess = true,
            "--sandbox" => args.sandbox = true,
            "--profile" => {
                let dir = it.next().ok_or("--profile needs a directory")?;
                args.profile = Some(PathBuf::from(dir));
            }
            "--urls-file" => {
                let file = it.next().ok_or("--urls-file needs a file")?;
                let text = std::fs::read_to_string(&file)
                    .map_err(|err| format!("cannot read {file}: {err}"))?;
                for line in text.lines().map(str::trim) {
                    if !line.is_empty() && !line.starts_with('#') {
                        args.urls.push(parse_url(line)?);
                    }
                }
            }
            other => args.urls.push(parse_url(other)?),
        }
    }
    if args.urls.is_empty() {
        args.urls
            .push(Url::parse("about:blank").map_err(|err| err.to_string())?);
    }
    Ok(args)
}

/// Accepts absolute URLs and local file paths (turned into `file://` URLs).
fn parse_url(input: &str) -> Result<Url, String> {
    if Path::new(input).exists() {
        let path = std::fs::canonicalize(input)
            .map_err(|err| format!("cannot resolve path {input}: {err}"))?;
        return Url::from_file_path(&path).map_err(|()| format!("not a file URL: {input}"));
    }
    Url::parse(input).map_err(|err| format!("invalid URL {input}: {err}"))
}

fn main() -> Result<(), Box<dyn Error>> {
    // Servo re-runs this executable for every content process when multiprocess mode is
    // on (`servo-constellation` passes `--content-process <token>`).
    let raw: Vec<String> = std::env::args().collect();
    if raw.get(1).map(String::as_str) == Some("--content-process") {
        let token = raw
            .get(2)
            .cloned()
            .ok_or("--content-process needs a token")?;
        servo::run_content_process(token);
        return Ok(());
    }

    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| "cannot install the rustls crypto provider")?;

    let args = parse_args()?;
    let event_loop = EventLoop::<WakeEvent>::with_user_event().build()?;
    let mut app = App::Starting {
        proxy: event_loop.create_proxy(),
        args,
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[derive(Debug)]
struct WakeEvent;

#[derive(Clone)]
struct Waker(EventLoopProxy<WakeEvent>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        let _ = self.0.send_event(WakeEvent);
    }
}

enum App {
    Starting {
        proxy: EventLoopProxy<WakeEvent>,
        args: Args,
    },
    Running(Rc<Shell>),
    Done,
}

struct Shell {
    window: Window,
    servo: Servo,
    rendering_context: Rc<WindowRenderingContext>,
    tabs: RefCell<Vec<WebView>>,
    active: Cell<usize>,
    modifiers: Cell<ModifiersState>,
    cursor: Cell<DevicePoint>,
    this: RefCell<Weak<Shell>>,
}

impl Shell {
    fn delegate(&self) -> Rc<dyn WebViewDelegate> {
        let this = self.this.borrow().upgrade();
        // The shell outlives every web view: it owns them and is dropped last.
        this.map(|shell| shell as Rc<dyn WebViewDelegate>)
            .unwrap_or_else(|| unreachable!("shell dropped while web views exist"))
    }

    fn open_tab(&self, url: Url) {
        let webview = WebViewBuilder::new(&self.servo, self.rendering_context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
            .delegate(self.delegate())
            .build();
        webview.hide();
        self.tabs.borrow_mut().push(webview);
    }

    fn active_webview(&self) -> Option<WebView> {
        self.tabs.borrow().get(self.active.get()).cloned()
    }

    fn select(&self, index: usize) {
        let tabs = self.tabs.borrow();
        if index >= tabs.len() {
            return;
        }
        if let Some(old) = tabs.get(self.active.get()) {
            old.hide();
            old.set_focused(false);
        }
        self.active.set(index);
        let new = &tabs[index];
        new.show();
        new.set_focused(true);
        new.resize(self.window.inner_size());
        drop(tabs);
        self.update_title();
        self.window.request_redraw();
        eprintln!("tab: selected {}", index + 1);
    }

    fn close_active(&self) {
        let index = self.active.get();
        let removed = {
            let mut tabs = self.tabs.borrow_mut();
            if index < tabs.len() {
                Some(tabs.remove(index))
            } else {
                None
            }
        };
        drop(removed);
        let len = self.tabs.borrow().len();
        if len == 0 {
            return;
        }
        self.active.set(usize::MAX);
        self.select(index.min(len - 1));
    }

    fn update_title(&self) {
        let tabs = self.tabs.borrow();
        let index = self.active.get();
        let title = tabs
            .get(index)
            .and_then(WebView::page_title)
            .unwrap_or_default();
        self.window.set_title(&format!(
            "servo-shell [{}/{}] {}",
            index + 1,
            tabs.len(),
            title
        ));
    }

    fn index_of(&self, webview: &WebView) -> Option<usize> {
        self.tabs
            .borrow()
            .iter()
            .position(|tab| tab.id() == webview.id())
    }

    /// Returns true when the key was a shell shortcut and must not reach the page.
    fn handle_shortcut(&self, key: &WinitKey, pressed: bool) -> bool {
        let mods = self.modifiers.get();
        if !mods.control_key() && !mods.alt_key() {
            return false;
        }
        let len = self.tabs.borrow().len();
        let active = self.active.get();
        let action: Option<Box<dyn Fn() + '_>> = match key {
            WinitKey::Named(WinitNamedKey::Tab) if mods.control_key() => {
                let next = if mods.shift_key() {
                    (active + len - 1) % len
                } else {
                    (active + 1) % len
                };
                Some(Box::new(move || self.select(next)))
            }
            WinitKey::Named(WinitNamedKey::ArrowLeft) if mods.alt_key() => Some(Box::new(|| {
                if let Some(webview) = self.active_webview() {
                    webview.go_back(1);
                }
            })),
            WinitKey::Named(WinitNamedKey::ArrowRight) if mods.alt_key() => Some(Box::new(|| {
                if let Some(webview) = self.active_webview() {
                    webview.go_forward(1);
                }
            })),
            WinitKey::Character(c) if mods.control_key() => match c.as_str() {
                "t" => Some(Box::new(|| {
                    if let Ok(url) = Url::parse("about:blank") {
                        self.open_tab(url);
                        self.select(self.tabs.borrow().len() - 1);
                    }
                })),
                "w" => Some(Box::new(|| self.close_active())),
                "r" => Some(Box::new(|| {
                    if let Some(webview) = self.active_webview() {
                        webview.reload();
                    }
                })),
                "l" => Some(Box::new(|| {
                    if let Some(url) = self.active_webview().and_then(|w| w.url()) {
                        eprintln!(
                            "tab {}: {}",
                            self.active.get() + 1,
                            url.origin().ascii_serialization()
                        );
                    }
                })),
                digit if digit.len() == 1 && ("1"..="9").contains(&digit) => {
                    let index = digit.parse::<usize>().unwrap_or(1) - 1;
                    Some(Box::new(move || self.select(index)))
                }
                _ => None,
            },
            _ => None,
        };
        match action {
            Some(action) => {
                if pressed {
                    action();
                }
                true
            }
            None => false,
        }
    }

    fn forward_key(&self, key: &WinitKey, pressed: bool, repeat: bool) {
        let Some(webview) = self.active_webview() else {
            return;
        };
        let key = match key {
            WinitKey::Character(c) => Key::Character(c.to_string()),
            WinitKey::Named(named) => match named {
                WinitNamedKey::Enter => Key::Named(NamedKey::Enter),
                WinitNamedKey::Backspace => Key::Named(NamedKey::Backspace),
                WinitNamedKey::Delete => Key::Named(NamedKey::Delete),
                WinitNamedKey::Tab => Key::Named(NamedKey::Tab),
                WinitNamedKey::Escape => Key::Named(NamedKey::Escape),
                WinitNamedKey::ArrowUp => Key::Named(NamedKey::ArrowUp),
                WinitNamedKey::ArrowDown => Key::Named(NamedKey::ArrowDown),
                WinitNamedKey::ArrowLeft => Key::Named(NamedKey::ArrowLeft),
                WinitNamedKey::ArrowRight => Key::Named(NamedKey::ArrowRight),
                WinitNamedKey::Home => Key::Named(NamedKey::Home),
                WinitNamedKey::End => Key::Named(NamedKey::End),
                WinitNamedKey::PageUp => Key::Named(NamedKey::PageUp),
                WinitNamedKey::PageDown => Key::Named(NamedKey::PageDown),
                WinitNamedKey::Space => Key::Character(" ".into()),
                _ => return,
            },
            _ => return,
        };
        let mods = self.modifiers.get();
        let mut modifiers = Modifiers::empty();
        modifiers.set(Modifiers::CONTROL, mods.control_key());
        modifiers.set(Modifiers::SHIFT, mods.shift_key());
        modifiers.set(Modifiers::ALT, mods.alt_key());
        modifiers.set(Modifiers::META, mods.super_key());
        let state = if pressed {
            KeyState::Down
        } else {
            KeyState::Up
        };
        webview.notify_input_event(InputEvent::Keyboard(KeyboardEvent::new_without_event(
            state,
            key,
            Code::Unidentified,
            Location::Standard,
            modifiers,
            repeat,
            false,
        )));
    }
}

impl WebViewDelegate for Shell {
    fn notify_new_frame_ready(&self, webview: WebView) {
        if self
            .active_webview()
            .is_some_and(|active| active.id() == webview.id())
        {
            self.window.request_redraw();
        }
    }

    fn notify_page_title_changed(&self, webview: WebView, _title: Option<String>) {
        if self
            .active_webview()
            .is_some_and(|active| active.id() == webview.id())
        {
            self.update_title();
        }
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        if matches!(status, LoadStatus::Complete) {
            let index = self.index_of(&webview).map_or(0, |i| i + 1);
            let origin = webview
                .url()
                .map(|url| url.origin().ascii_serialization())
                .unwrap_or_default();
            eprintln!("tab {index}: load complete {origin}");
        }
    }

    fn notify_crashed(&self, webview: WebView, reason: String, _backtrace: Option<String>) {
        let index = self.index_of(&webview).map_or(0, |i| i + 1);
        eprintln!("error: tab {index} crashed: {reason}");
    }

    fn request_create_new(&self, _parent: WebView, request: CreateNewWebViewRequest) {
        // Popups become new tabs, like the browser does.
        let webview = request
            .builder(self.rendering_context.clone())
            .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
            .delegate(self.delegate())
            .build();
        webview.hide();
        self.tabs.borrow_mut().push(webview);
        eprintln!("tab: popup opened as tab {}", self.tabs.borrow().len());
    }

    fn request_permission(&self, _webview: WebView, request: PermissionRequest) {
        // Fail closed, as the browser's permission handler does for unknown requests.
        eprintln!("warning: denied permission request {:?}", request.feature());
        request.deny();
    }
}

impl ApplicationHandler<WakeEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let App::Starting { proxy, args } = std::mem::replace(self, App::Done) else {
            return;
        };
        match start(event_loop, proxy, args) {
            Ok(shell) => *self = App::Running(shell),
            Err(err) => {
                eprintln!("error: {err}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: WakeEvent) {
        if let App::Running(shell) = self {
            shell.servo.spin_event_loop();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let App::Running(shell) = self else {
            return;
        };
        shell.servo.spin_event_loop();
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Some(webview) = shell.active_webview() {
                    webview.paint();
                    shell.rendering_context.present();
                }
            }
            WindowEvent::Resized(size) => {
                for webview in shell.tabs.borrow().iter() {
                    webview.resize(size);
                }
                shell.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => shell.modifiers.set(mods.state()),
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if !shell.handle_shortcut(&event.logical_key, pressed) {
                    shell.forward_key(&event.logical_key, pressed, event.repeat);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let point = DevicePoint::new(position.x as f32, position.y as f32);
                shell.cursor.set(point);
                if let Some(webview) = shell.active_webview() {
                    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
                        point.into(),
                    )));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    winit::event::MouseButton::Left => MouseButton::Primary,
                    winit::event::MouseButton::Right => MouseButton::Secondary,
                    winit::event::MouseButton::Middle => MouseButton::Auxiliary,
                    winit::event::MouseButton::Back => MouseButton::Back,
                    winit::event::MouseButton::Forward => MouseButton::Forward,
                    winit::event::MouseButton::Other(n) => MouseButton::Other(n),
                };
                let action = match state {
                    ElementState::Pressed => MouseButtonAction::Down,
                    ElementState::Released => MouseButtonAction::Up,
                };
                if let Some(webview) = shell.active_webview() {
                    webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                        action,
                        button,
                        shell.cursor.get().into(),
                    )));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => {
                        ((dx * 76.0) as f64, (dy * 76.0) as f64, WheelMode::DeltaLine)
                    }
                    MouseScrollDelta::PixelDelta(d) => (d.x, d.y, WheelMode::DeltaPixel),
                };
                if let Some(webview) = shell.active_webview() {
                    webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                        WheelDelta { x, y, z: 0.0, mode },
                        shell.cursor.get().into(),
                    )));
                }
            }
            _ => {}
        }
    }
}

fn start(
    event_loop: &ActiveEventLoop,
    proxy: EventLoopProxy<WakeEvent>,
    args: Args,
) -> Result<Rc<Shell>, Box<dyn Error>> {
    let display_handle = event_loop.display_handle()?;
    let window = event_loop.create_window(
        Window::default_attributes()
            .with_title("servo-shell")
            .with_inner_size(winit::dpi::PhysicalSize::new(1280, 800)),
    )?;
    let window_handle = window.window_handle()?;
    let rendering_context = Rc::new(
        WindowRenderingContext::new(display_handle, window_handle, window.inner_size())
            .map_err(|err| format!("cannot create the rendering context: {err:?}"))?,
    );
    rendering_context
        .make_current()
        .map_err(|err| format!("cannot make the GL context current: {err:?}"))?;

    let opts = Opts {
        multiprocess: args.multiprocess,
        sandbox: args.sandbox,
        config_dir: args.profile.clone(),
        ..Opts::default()
    };
    let servo = ServoBuilder::default()
        .opts(opts)
        .event_loop_waker(Box::new(Waker(proxy)))
        .build();
    servo.setup_logging();

    let shell = Rc::new(Shell {
        window,
        servo,
        rendering_context,
        tabs: RefCell::new(Vec::new()),
        active: Cell::new(usize::MAX),
        modifiers: Cell::new(ModifiersState::empty()),
        cursor: Cell::new(DevicePoint::zero()),
        this: RefCell::new(Weak::new()),
    });
    *shell.this.borrow_mut() = Rc::downgrade(&shell);
    for url in args.urls {
        shell.open_tab(url);
    }
    shell.select(0);
    Ok(shell)
}
