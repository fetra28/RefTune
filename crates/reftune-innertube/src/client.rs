use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE, ORIGIN, REFERER};
use reqwest::Client;
use serde_json::json;
use std::sync::{Arc, OnceLock, RwLock};
use tokio::sync::Mutex;

pub const INNERTUBE_API_BASE: &str = "https://music.youtube.com/youtubei/v1";
pub const WEB_REMIX_VERSION: &str = "1.20240101.01.00";

#[derive(Clone)]
pub struct InnerTubeClient {
    pub(crate) http: Client,
    pub(crate) region: String,
    pub(crate) language: String,
    pub(crate) origin: String,
    /// Identitas pengunjung anonim, diambil sekali lalu dipakai ulang.
    pub(crate) visitor: Arc<Mutex<Option<String>>>,
    /// Identitas pengunjung katalog. Tanpa ini halaman lanjutan playlist mengulang halaman pertama.
    pub(crate) catalog_visitor: Arc<OnceLock<String>>,
    pub(crate) account: Arc<RwLock<Option<crate::account::Account>>>,
}

pub fn detect_system_region() -> (String, String) {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetUserDefaultGeoName(geo_name: *mut u16, geo_name_count: i32) -> i32;
        }
        let mut buf = [0u16; 16];
        let len = unsafe { GetUserDefaultGeoName(buf.as_mut_ptr(), buf.len() as i32) };
        if len > 1 {
            let name = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
            let trimmed = name.trim().to_uppercase();
            if !trimmed.is_empty() {
                let lang = match trimmed.as_str() {
                    "ID" => "id".to_string(),
                    "JP" => "ja".to_string(),
                    "KR" => "ko".to_string(),
                    "FR" => "fr".to_string(),
                    "DE" => "de".to_string(),
                    "ES" => "es".to_string(),
                    _ => "en".to_string(),
                };
                return (trimmed, lang);
            }
        }
    }

    ("ID".to_string(), "id".to_string())
}

impl InnerTubeClient {
    pub fn new() -> Self {
        let (region, language) = detect_system_region();
        Self::with_locale(region, language)
    }

    pub fn with_locale(region: impl Into<String>, language: impl Into<String>) -> Self {
        let mut default_headers = HeaderMap::new();
        default_headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        default_headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        default_headers.insert(ORIGIN, HeaderValue::from_static("https://music.youtube.com"));
        default_headers.insert(REFERER, HeaderValue::from_static("https://music.youtube.com/"));

        let http = Client::builder()
            .default_headers(default_headers)
            .build()
            .expect("Failed to build HTTP client");

        Self {
            http,
            region: region.into(),
            language: language.into(),
            origin: "https://music.youtube.com".to_string(),
            visitor: Arc::default(),
            catalog_visitor: Arc::default(),
            account: Arc::default(),
        }
    }

    /// Mengarahkan pemutaran dan katalog ke server lain, untuk pengujian tanpa internet.
    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = origin.into();
        self
    }

    /// Melanjutkan sebagai pengunjung yang sama seperti terakhir kali.
    pub fn with_visitor(mut self, visitor: Option<String>) -> Self {
        self.visitor = Arc::new(Mutex::new(visitor));
        self
    }

    pub fn http(&self) -> &Client {
        &self.http
    }

    pub fn region(&self) -> &str {
        &self.region
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    /// Web Remix client context - best for searching and catalog browsing
    pub fn web_remix_context(&self) -> serde_json::Value {
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": WEB_REMIX_VERSION,
                "platform": "DESKTOP",
                "hl": self.language,
                "gl": self.region
            }
        })
    }

    pub fn default_web_remix_context() -> serde_json::Value {
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": WEB_REMIX_VERSION,
                "platform": "DESKTOP",
                "hl": "id",
                "gl": "ID"
            }
        })
    }
}

impl Default for InnerTubeClient {
    fn default() -> Self {
        Self::new()
    }
}
