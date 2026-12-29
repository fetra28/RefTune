//! Menjalankan jendela login dan menyimpan hasilnya terenkripsi.
use reftune_core::{CoreError, Result};
use std::path::Path;

/// Membuka jendela login dan menunggu sampai selesai. `None` bila pengguna menutupnya.
pub fn sign_in() -> Result<Option<String>> {
    let failed = |e: String| CoreError::InvalidState(format!("Sign-in window: {e}"));
    let program = std::env::current_exe().map_err(|e| failed(e.to_string()))?.with_file_name(format!("reftune-login{}", std::env::consts::EXE_SUFFIX));
    let done = std::process::Command::new(program).stdin(std::process::Stdio::null()).output().map_err(|e| failed(e.to_string()))?;
    match done.status.code() {
        Some(0) => String::from_utf8(done.stdout).map(Some).map_err(|_| failed("unreadable answer".into())),
        Some(1) => Ok(None),
        _ => Err(failed(String::from_utf8_lossy(&done.stderr).trim().to_string())),
    }
}

/// Hanya pengguna Windows yang sama yang dapat membacanya lagi.
#[cfg(windows)]
pub fn save_secret(path: &Path, secret: &str) -> Result<()> {
    let sealed = crypt(secret.as_bytes(), true)?;
    std::fs::write(path, sealed).map_err(|e| CoreError::Storage(e.to_string()))
}

/// `None` bila belum ada, atau disimpan oleh pengguna Windows lain.
#[cfg(windows)]
pub fn load_secret(path: &Path) -> Option<String> {
    String::from_utf8(crypt(&std::fs::read(path).ok()?, false).ok()?).ok()
}

#[cfg(not(windows))]
pub fn save_secret(_: &Path, _: &str) -> Result<()> {
    Err(CoreError::InvalidState("signing in is only available on Windows".into()))
}

#[cfg(not(windows))]
pub fn load_secret(_: &Path) -> Option<String> {
    None
}

#[cfg(windows)]
fn crypt(data: &[u8], seal: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` menunjuk ke `data` yang masih hidup dan hanya dibaca. `output` diisi Windows,
    // lalu disalin dan dibebaskan sekali.
    unsafe {
        let ok = if seal {
            CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        if ok == 0 {
            return Err(CoreError::Storage(format!("Windows data protection: {}", std::io::Error::last_os_error())));
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_unreadable_on_disk() {
        let path = std::env::temp_dir().join(format!("reftune-secret-{}", std::process::id()));
        assert_eq!(load_secret(&path), None);
        let secret = "SAPISID=rahasia; ".repeat(400);
        save_secret(&path, &secret).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"rahasia"));
        assert_eq!(load_secret(&path).as_deref(), Some(secret.as_str()));
        std::fs::write(&path, b"rusak").unwrap();
        assert_eq!(load_secret(&path), None);
        std::fs::remove_file(path).unwrap();
    }
}
