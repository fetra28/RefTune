//! Jendela login Google, satu-satunya halaman web di RefTune. Berjalan sebagai proses terpisah:
//! cookie YouTube Music ditulis ke stdout, lalu proses ini selesai. Kata sandi tidak pernah dibaca.
//! Kode keluar: 0 berhasil, 1 jendela ditutup, 2 WebView2 tidak ada atau gagal dibuka.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("Login baru tersedia di Windows");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = login() {
        eprintln!("{e}");
        std::process::exit(2);
    }
}

#[cfg(windows)]
fn login() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::windows::IconExtWindows;
    use tao::window::{Icon, WindowBuilder};
    use wry::{PageLoadEvent, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

    const MUSIC: &str = "https://music.youtube.com/";
    const LOGIN: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";

    let events = EventLoopBuilder::<(PageLoadEvent, String)>::with_user_event().build();
    let window = WindowBuilder::new().with_title("RefTune").with_inner_size(LogicalSize::new(520., 720.)).with_window_icon(Icon::from_resource(1, None).ok()).build(&events)?;
    // Sesi yang terikat perangkat hanya dapat diperbarui browser ini, jadi habis beberapa jam setelah jendelanya ditutup.
    // Tiga fitur pertama dimatikan bawaan wry, yang tergantikan oleh opsi ini.
    const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,DeviceBoundSessions,EnableBoundSessionCredentials";
    // Mode incognito: sesi Google hanya hidup selama jendela ini, tidak tersimpan di disk.
    let mut context = WebContext::new(Some(std::env::temp_dir().join("reftune-login")));
    let pages = events.create_proxy();
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_incognito(true)
        .with_additional_browser_args(BROWSER_ARGS)
        .with_url(LOGIN)
        .with_on_page_load_handler(move |event, url| {
            let _ = pages.send_event((event, url));
        })
        .build(&window)
        .map_err(|e| format!("this page needs Microsoft Edge WebView2, from https://developer.microsoft.com/microsoft-edge/webview2/ ({e})"))?;

    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent((event, url)) => {
                // Alamat situs selalu terlihat, supaya pengguna tahu di mana kata sandinya diketik.
                let host = url.split('/').nth(2).unwrap_or_default();
                window.set_title(&format!("RefTune · {host}"));
                if !matches!(event, PageLoadEvent::Finished) || !url.starts_with(MUSIC) {
                    return;
                }
                let cookies = webview.cookies_for_url(MUSIC).unwrap_or_default();
                if cookies.iter().any(|c| c.name() == "SAPISID") {
                    let line: Vec<_> = cookies.iter().map(|c| format!("{}={}", c.name(), c.value())).collect();
                    let sent = std::io::stdout().write_all(line.join("; ").as_bytes()).is_ok();
                    *flow = ControlFlow::ExitWithCode(if sent { 0 } else { 2 });
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::ExitWithCode(1),
            _ => {}
        }
    })
}
