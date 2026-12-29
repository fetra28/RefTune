//! Yang disiapkan sebelum jendela dibuka: log, dan satu aplikasi per folder data.
use anyhow::{Context as _, Result};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_LOG: u64 = 1024 * 1024;
static LOG: OnceLock<PathBuf> = OnceLock::new();

pub fn log_path() -> Option<&'static Path> {
    LOG.get().map(PathBuf::as_path)
}

/// Versi rilis tidak punya konsol, jadi log dan pesan crash ditulis ke file.
pub fn start_log(dir: &Path) -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,reftune_player=info,reftune=info".into());
    let log = tracing_subscriber::fmt().with_env_filter(filter);
    if cfg!(debug_assertions) {
        log.init();
    } else {
        let path = dir.join("reftune.log");
        log.with_ansi(false).with_writer(Mutex::new(open_log(&path)?)).init();
        let _ = LOG.set(path);
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("crash: {info}");
        default(info);
    }));
    tracing::info!("RefTune {}", env!("CARGO_PKG_VERSION"));
    Ok(())
}

// shortcut: ukuran hanya diperiksa saat aplikasi dibuka; batasi juga saat berjalan bila log pernah membengkak.
fn open_log(path: &Path) -> std::io::Result<File> {
    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG) {
        fs::rename(path, path.with_extension("old.log"))?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Kunci yang lepas sendiri saat aplikasi berhenti, juga saat crash.
pub struct Instance {
    _lock: File,
    window: PathBuf,
}

impl Instance {
    /// `None` bila folder data ini sedang dipakai; jendela aplikasi itu dimunculkan.
    pub fn acquire(dir: &Path) -> Result<Option<Self>> {
        let lock = File::create(dir.join("instance.lock")).context("folder data tidak dapat ditulis")?;
        let window = dir.join("instance.window");
        match lock.try_lock() {
            Ok(()) => {
                // Jendela milik sesi sebelumnya sudah tidak ada.
                let _ = fs::remove_file(&window);
                Ok(Some(Self { _lock: lock, window }))
            }
            Err(TryLockError::WouldBlock) => {
                #[cfg(windows)]
                if let Some(hwnd) = fs::read_to_string(&window).ok().and_then(|text| text.parse().ok()) {
                    // Dilakukan dari sini karena Windows hanya mengizinkan aplikasi yang baru dibuka pengguna mengambil fokus.
                    reftune_os::set_window_visible(hwnd, true);
                }
                Ok(None)
            }
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }

    pub fn set_window(&self, hwnd: isize) {
        if let Err(e) = fs::write(&self.window, hwnd.to_string()) {
            tracing::warn!("instance window: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_folder_is_used_once_and_big_logs_are_replaced() {
        let dir = std::env::temp_dir().join(format!("reftune-startup-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let first = Instance::acquire(&dir).unwrap();
        assert!(first.is_some() && Instance::acquire(&dir).unwrap().is_none());
        drop(first);
        assert!(Instance::acquire(&dir).unwrap().is_some());

        let log = dir.join("reftune.log");
        fs::write(&log, vec![b'x'; MAX_LOG as usize + 1]).unwrap();
        assert_eq!(open_log(&log).unwrap().metadata().unwrap().len(), 0);
        assert!(dir.join("reftune.old.log").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
