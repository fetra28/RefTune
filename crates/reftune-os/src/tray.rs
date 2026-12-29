use reftune_core::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    ShowWindow,
    TogglePlayPause,
    NextTrack,
    PreviousTrack,
    Quit,
}

impl TrayEvent {
    const MENU: [Self; 5] = [Self::ShowWindow, Self::TogglePlayPause, Self::NextTrack, Self::PreviousTrack, Self::Quit];
}

/// Ikon di system tray. Harus dibuat dan disimpan di thread yang menjalankan jendela.
// shortcut: Linux butuh GTK di thread terpisah dan belum didukung; tambahkan saat paket Linux dibuat.
#[cfg(any(windows, target_os = "macos"))]
pub struct TrayIntegration {
    icon: tray_icon::TrayIcon,
    items: Vec<tray_icon::menu::MenuItem>,
}

#[cfg(any(windows, target_os = "macos"))]
impl TrayIntegration {
    /// `labels` mengikuti urutan `TrayEvent`; `rgba` adalah gambar persegi.
    pub fn new(labels: [&str; 5], rgba: Vec<u8>, size: u32, on_event: impl Fn(TrayEvent) + Send + Sync + Clone + 'static) -> Result<Self> {
        use tray_icon::menu::{Menu, MenuEvent, MenuItem};
        use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

        let error = |e: String| CoreError::InvalidState(format!("tray: {e}"));
        let menu = Menu::new();
        let items: Vec<MenuItem> = labels.iter().map(|label| MenuItem::new(label, true, None)).collect();
        for item in &items {
            menu.append(item).map_err(|e| error(e.to_string()))?;
        }
        let icon = TrayIconBuilder::new()
            .with_tooltip("RefTune")
            .with_icon(Icon::from_rgba(rgba, size, size).map_err(|e| error(e.to_string()))?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| error(e.to_string()))?;

        let ids: Vec<_> = items.iter().map(|item| item.id().clone()).collect();
        let on_menu = on_event.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if let Some(index) = ids.iter().position(|id| *id == event.id) {
                on_menu(TrayEvent::MENU[index]);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                on_event(TrayEvent::ShowWindow);
            }
        }));
        Ok(Self { icon, items })
    }

    pub fn set_labels(&self, labels: [&str; 5]) {
        for (item, label) in self.items.iter().zip(labels) {
            item.set_text(label);
        }
    }

    pub fn set_tooltip(&self, text: &str) {
        let _ = self.icon.set_tooltip(Some(text));
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct TrayIntegration;

#[cfg(not(any(windows, target_os = "macos")))]
impl TrayIntegration {
    pub fn new(_: [&str; 5], _: Vec<u8>, _: u32, _: impl Fn(TrayEvent) + Send + Sync + Clone + 'static) -> Result<Self> {
        Err(CoreError::InvalidState("tray belum didukung di sistem ini".into()))
    }
    pub fn set_labels(&self, _: [&str; 5]) {}
    pub fn set_tooltip(&self, _: &str) {}
}

/// Menyembunyikan jendela tanpa menutupnya, supaya media key tetap terhubung ke jendela yang sama.
#[cfg(windows)]
pub fn set_window_visible(hwnd: isize, visible: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW};
    let hwnd = hwnd as *mut std::ffi::c_void;
    // SAFETY: hanya mengirim handle ke fungsi Win32; handle yang sudah tidak berlaku membuatnya gagal tanpa efek.
    unsafe {
        if !visible {
            ShowWindow(hwnd, SW_HIDE);
            return;
        }
        ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(hwnd);
    }
}

/// Kotak pesan bawaan Windows, untuk kesalahan sebelum jendela aplikasi ada.
#[cfg(windows)]
pub fn show_error(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: kedua teks diakhiri nol dan hidup sampai kotak pesan ditutup.
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), MB_ICONERROR) };
}

/// Tanda bagi installer bahwa RefTune sedang terbuka; hilang sendiri saat aplikasi berhenti. Namanya sama dengan `AppMutex` di `installer/reftune.iss`.
#[cfg(windows)]
pub fn announce_running() {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "RefTune.Running\0".encode_utf16().collect();
    // SAFETY: nama diakhiri nol. Handle sengaja tidak ditutup supaya mutex ada selama aplikasi berjalan.
    unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}
