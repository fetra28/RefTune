//! Jendela utama, pemutar mini, tray, dan media key.
use crate::i18n::T;
use crate::mini::MiniPlayer;
use crate::shell::Shell;
use crate::startup::Instance;
use crate::store::{act, store};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use reftune_os::{MediaControlsIntegration, TrayEvent, TrayIntegration};

const MINI_SIZE: Size<Pixels> = Size { width: px(360.), height: px(150.) };

#[derive(Default)]
struct Windows {
    main: Option<AnyWindowHandle>,
    hwnd: Option<isize>,
    mini: Option<AnyWindowHandle>,
    tray: Option<TrayIntegration>,
    instance: Option<Instance>,
}
impl Global for Windows {}

pub fn has_tray(cx: &App) -> bool {
    cx.try_global::<Windows>().is_some_and(|w| w.tray.is_some())
}

pub fn open_main(instance: Instance, cx: &mut App) {
    cx.set_global(Windows { instance: Some(instance), ..Default::default() });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1240.), px(780.)), cx))),
        window_min_size: Some(size(px(640.), px(620.))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title("RefTune");
        let hwnd = hwnd(window);
        let handle = window.window_handle();
        cx.update_global::<Windows, _>(|w, _| {
            (w.main, w.hwnd) = (Some(handle), hwnd);
            if let (Some(instance), Some(hwnd)) = (&w.instance, hwnd) {
                instance.set_window(hwnd);
            }
        });
        window.on_window_should_close(cx, |_, cx| {
            if has_tray(cx) && store(cx).read(cx).prefs.close_to_tray {
                hide_main(cx);
                return false;
            }
            quit(cx);
            false
        });
        attach_media(hwnd, cx);
        cx.new(|cx| Shell::new(window, cx))
    })
    .detach_and_log_err(cx);
}

fn hwnd(_window: &Window) -> Option<isize> {
    #[cfg(windows)]
    if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(_window) {
        if let raw_window_handle::RawWindowHandle::Win32(handle) = handle.as_raw() {
            return Some(handle.hwnd.get());
        }
    }
    None
}

fn attach_media(hwnd: Option<isize>, cx: &mut App) {
    let Ok(mut media) = MediaControlsIntegration::new(hwnd.map(|h| h as *mut _)) else { return };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    media.attach_event_handler(move |event| {
        let _ = tx.send(event);
    });
    act(cx, |s, _| s.attach_media(media));
    cx.spawn(async move |cx| {
        while let Some(event) = rx.recv().await {
            cx.update(|cx| act(cx, |s, cx| s.media_event(event, cx)));
        }
    })
    .detach();
}

/// Keluar setelah waktu dengar lagu terakhir tersimpan.
pub fn quit(cx: &mut App) {
    let engine = store(cx).update(cx, |s, _| s.take_engine());
    cx.update_global::<Windows, _>(|w, _| w.tray = None);
    let stopped = engine.map(|engine| tokio::spawn(engine.shutdown()));
    cx.spawn(async move |cx| {
        if let Some(stopped) = stopped {
            let _ = stopped.await;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Win32 mengirim pesan ke jendela saat itu juga, jadi dijalankan setelah pembaruan GPUI selesai.
fn set_main_visible(visible: bool, cx: &mut App) {
    let (main, _hwnd) = {
        let windows = cx.global::<Windows>();
        (windows.main, windows.hwnd)
    };
    cx.spawn(async move |cx| {
        #[cfg(windows)]
        if let Some(hwnd) = _hwnd {
            reftune_os::set_window_visible(hwnd, visible);
            return;
        }
        if let Some(main) = main {
            let _ = main.update(cx, |_, window, _| if visible { window.activate_window() } else { window.minimize_window() });
        }
    })
    .detach();
}

pub fn hide_main(cx: &mut App) {
    set_main_visible(false, cx);
}

pub fn show_main(cx: &mut App) {
    if let Some(mini) = cx.update_global::<Windows, _>(|w, _| w.mini.take()) {
        let _ = mini.update(cx, |_, window, _| window.remove_window());
    }
    set_main_visible(true, cx);
}

pub fn open_mini(cx: &mut App) {
    if cx.global::<Windows>().mini.is_some() {
        return;
    }
    let bounds = cx.primary_display().map(|display| {
        let area = display.bounds();
        let corner = area.bottom_right() - point(MINI_SIZE.width + px(24.), MINI_SIZE.height + px(72.));
        Bounds::new(corner, MINI_SIZE)
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds.unwrap_or_else(|| Bounds::centered(None, MINI_SIZE, cx)))),
        kind: WindowKind::PopUp,
        is_resizable: false,
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title("RefTune");
        let handle = window.window_handle();
        cx.update_global::<Windows, _>(|w, _| w.mini = Some(handle));
        window.on_window_should_close(cx, |_, cx| {
            // Jendela utama tersembunyi, jadi harus kembali tampil.
            cx.defer(show_main);
            false
        });
        hide_main(cx);
        cx.new(|cx| MiniPlayer::new(window, cx))
    })
    .detach_and_log_err(cx);
}

fn tray_labels() -> [&'static str; 5] {
    [T::ShowWindow.s(), T::PlayPause.s(), T::Next.s(), T::Previous.s(), T::Quit.s()]
}

pub fn create_tray(cx: &mut App) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (logo, width) = crate::logo::tray();
    let tray = TrayIntegration::new(tray_labels(), logo, width, move |event| {
        let _ = tx.send(event);
    });
    match tray {
        Ok(tray) => cx.update_global::<Windows, _>(|w, _| w.tray = Some(tray)),
        Err(e) => return tracing::warn!("{e}"),
    }
    cx.spawn(async move |cx| {
        while let Some(event) = rx.recv().await {
            cx.update(|cx| match event {
                TrayEvent::ShowWindow => show_main(cx),
                TrayEvent::TogglePlayPause => act(cx, |s, cx| s.toggle_play(cx)),
                TrayEvent::NextTrack => act(cx, |s, _| s.next()),
                TrayEvent::PreviousTrack => act(cx, |s, _| s.previous()),
                TrayEvent::Quit => quit(cx),
            });
        }
    })
    .detach();
    // Tooltip mengikuti lagu, dan menu mengikuti bahasa.
    let mut shown = (String::new(), crate::i18n::language());
    cx.observe(&store(cx), move |store, cx| {
        let tooltip = store.read(cx).track.as_ref().map_or("RefTune".to_string(), |t| format!("{} · {}", t.title, t.artist_name));
        let next = (tooltip.chars().take(120).collect(), crate::i18n::language());
        if next != shown {
            shown = next;
            if let Some(tray) = &cx.global::<Windows>().tray {
                tray.set_tooltip(&shown.0);
                tray.set_labels(tray_labels());
            }
        }
    })
    .detach();
}
