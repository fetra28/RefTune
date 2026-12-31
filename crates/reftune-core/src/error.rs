use thiserror::Error;

#[derive(Error, Debug)]
pub enum CoreError {
    #[error("Network error: {0}")]
    Network(String),

    #[error("API error ({status}): {message}")]
    Api { status: u16, message: String },

    #[error("Extraction error: {0}")]
    Extraction(String),

    /// YouTube meminta verifikasi. Hanya dicoba ulang setelah jeda, dan tidak berkali-kali.
    #[error("YouTube asks for bot verification: {0}")]
    BotCheck(String),

    /// Sesi akun habis atau dicabut; pengguna perlu login lagi.
    #[error("Your YouTube Music session has ended. Sign in again.")]
    SignedOut,

    #[error("Audio decode error: {0}")]
    AudioDecode(String),

    #[error("Audio output error: {0}")]
    AudioOutput(String),

    #[error("Storage error: {0}")]
    Storage(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Invalid state: {0}")]
    InvalidState(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
