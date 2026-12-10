//! `magnetite-panel URL [TITLE]`: a server's web panel (crates/horizon-server/panel) in a window of its own, the
//! launcher's Servers page opens it with a login link. The window holds the system's WebView (WebView2 on
//! Windows, WKWebView on macOS), not a browser engine of its own, so the panel looks and works as it does in a
//! browser, from the same page the server serves: one design, one code. Its cookies (the panel's session) are
//! kept apart from the browser's, under the local data folder. On Linux, where the WebView would need
//! webkit2gtk, it opens the link in the browser.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(url) = args
        .next()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
    else {
        eprintln!("usage: magnetite-panel http://ADDRESS/login?code=... [TITLE]");
        std::process::exit(2);
    };
    let title = args
        .next()
        .unwrap_or_else(|| "Magnetite · server panel".to_owned());
    if let Err(e) = run(&url, &title) {
        eprintln!("magnetite-panel: {e}");
        std::process::exit(1);
    }
}

/// The window's icon: Magnetite's mark.
#[cfg(any(windows, target_os = "macos"))]
fn icon() -> Option<winit::window::Icon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(
        &include_bytes!("../../../packaging/icons/magnetite/release.png")[..],
    ));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        _ => return None,
    };
    winit::window::Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// Where the WebView keeps its cookies and cache: the panel's own, not the browser's.
#[cfg(any(windows, target_os = "macos"))]
fn data_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join("Library/Application Support"));
    Some(base?.join("magnetite").join("panel-webview"))
}

#[cfg(any(windows, target_os = "macos"))]
fn run(url: &str, title: &str) -> Result<(), String> {
    use winit::application::ApplicationHandler;
    use winit::dpi::LogicalSize;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::window::{Window, WindowId};

    struct App {
        url: String,
        title: String,
        context: wry::WebContext,
        window: Option<Window>,
        webview: Option<wry::WebView>,
        error: Option<String>,
    }

    impl ApplicationHandler for App {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }
            let attributes = Window::default_attributes()
                .with_title(&self.title)
                .with_inner_size(LogicalSize::new(1280.0, 820.0))
                .with_min_inner_size(LogicalSize::new(480.0, 360.0))
                .with_window_icon(icon());
            let window = match event_loop.create_window(attributes) {
                Ok(w) => w,
                Err(e) => {
                    self.error = Some(format!("no window: {e}"));
                    event_loop.exit();
                    return;
                }
            };
            // The panel's dark page colour, so the window doesn't flash white while the page loads.
            match wry::WebViewBuilder::new_with_web_context(&mut self.context)
                .with_url(&self.url)
                .with_background_color((17, 17, 21, 255))
                .build(&window)
            {
                Ok(webview) => self.webview = Some(webview),
                Err(e) => {
                    self.error = Some(format!("no WebView: {e}"));
                    event_loop.exit();
                }
            }
            self.window = Some(window);
        }

        fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
            match event {
                WindowEvent::CloseRequested => event_loop.exit(),
                WindowEvent::Resized(size) => {
                    if let Some(webview) = &self.webview {
                        let _ = webview.set_bounds(wry::Rect {
                            position: winit::dpi::PhysicalPosition::new(0, 0).into(),
                            size: size.into(),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    let mut app = App {
        url: url.to_owned(),
        title: title.to_owned(),
        context: wry::WebContext::new(data_dir()),
        window: None,
        webview: None,
        error: None,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error {
        // No WebView (WebView2 missing): the browser still shows the panel.
        Some(e) => open_in_browser(url).map_err(|b| format!("{e}; the browser: {b}")),
        None => Ok(()),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run(url: &str, _title: &str) -> Result<(), String> {
    open_in_browser(url)
}

/// The desktop's handler for the link.
fn open_in_browser(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = {
        // rundll32 hands the link to the default browser without a command interpreter reading its `&`s.
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    command.spawn().map(drop).map_err(|e| e.to_string())
}
