use crate::client::InnerTubeClient;
use reftune_core::{AudioCodec, AudioFormat, CoreError, Result, StreamInfo};
use serde_json::json;
use url::Url;

/// Dipakai untuk meminta URL audio dan untuk memutarnya.
pub const STREAM_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";

impl InnerTubeClient {
    /// URL audio langsung dari klien VISIONOS, tanpa cipher.
    pub async fn get_stream_info(&self, video_id: &str) -> Result<StreamInfo> {
        match self.request_player(video_id).await {
            // Identitas pengunjung kadang ditolak; satu kali saja dicoba dengan yang baru.
            Err(CoreError::Api { status: 400, .. }) => {
                *self.visitor.lock().await = None;
                self.request_player(video_id).await
            }
            result => result,
        }
    }

    /// Identitas pengunjung yang sedang dipakai, untuk dipakai lagi saat aplikasi dibuka berikutnya.
    pub async fn visitor(&self) -> Option<String> {
        self.visitor.lock().await.clone()
    }

    async fn request_player(&self, video_id: &str) -> Result<StreamInfo> {
        let visitor = {
            let mut saved = self.visitor.lock().await;
            match &*saved {
                Some(visitor) => visitor.clone(),
                None => saved.insert(self.fetch_visitor().await?).clone(),
            }
        };
        let body = json!({
            "context": {"client": {
                "clientName": "VISIONOS",
                "clientVersion": "0.1",
                "osName": "visionOS",
                "deviceMake": "Apple",
                "deviceModel": "RealityDevice14,1",
                "visitorData": visitor
            }},
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true
        });

        let response = self
            .http
            .post(format!("{}/youtubei/v1/player?prettyPrint=false", self.origin))
            .header(reqwest::header::USER_AGENT, STREAM_USER_AGENT)
            .header("x-goog-visitor-id", &visitor)
            .json(&body)
            .send()
            .await
            .map_err(|e| CoreError::Network(format!("Player request failed: {}", e)))?;

        if !response.status().is_success() {
            return Err(CoreError::Api {
                status: response.status().as_u16(),
                message: format!("Player API error: {}", response.status()),
            });
        }

        let json_val: serde_json::Value = response
            .json()
            .await
            .map_err(|e| CoreError::Network(format!("Failed to parse player JSON response: {}", e)))?;
        Self::parse_player(video_id, &json_val)
    }

    async fn fetch_visitor(&self) -> Result<String> {
        let error = |e: reqwest::Error| CoreError::Network(format!("Visitor request failed: {}", e));
        let home = self
            .http
            .get(format!("{}/", self.origin))
            .header(reqwest::header::USER_AGENT, STREAM_USER_AGENT)
            .send()
            .await
            .map_err(error)?
            .text()
            .await
            .map_err(error)?;
        home.split_once("\"VISITOR_DATA\":\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(visitor, _)| visitor.to_string())
            .ok_or_else(|| CoreError::Extraction("YouTube Music did not return visitor data".to_string()))
    }

    fn parse_player(video_id: &str, json_val: &serde_json::Value) -> Result<StreamInfo> {
        let playability_status = json_val
            .pointer("/playabilityStatus/status")
            .and_then(|s| s.as_str())
            .unwrap_or("UNKNOWN");

        if playability_status != "OK" {
            let reason = json_val
                .pointer("/playabilityStatus/reason")
                .and_then(|r| r.as_str())
                .unwrap_or("Track is not playable");
            // Statusnya bisa LOGIN_REQUIRED atau UNPLAYABLE, jadi alasannya yang diperiksa.
            if reason.contains("not a bot") {
                return Err(CoreError::BotCheck(reason.to_string()));
            }
            return Err(CoreError::Extraction(format!(
                "Track unplayable ({}): {}",
                playability_status, reason
            )));
        }

        let title = json_val
            .pointer("/videoDetails/title")
            .and_then(|t| t.as_str())
            .unwrap_or("Unknown Title")
            .to_string();

        let duration_secs: u64 = json_val
            .pointer("/videoDetails/lengthSeconds")
            .and_then(|s| s.as_str())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let duration_ms = duration_secs * 1000;

        // VISIONOS menaruh loudness di setiap format, bukan di playerConfig.
        let loudness_db = json_val
            .pointer("/playerConfig/audioConfig/loudnessDb")
            .or_else(|| {
                let formats = json_val.pointer("/streamingData/adaptiveFormats")?.as_array()?;
                formats.iter().find_map(|f| f.get("loudnessDb"))
            })
            .and_then(|v| v.as_f64())
            .map(|f| f as f32);

        let mut audio_formats = Vec::new();
        if let Some(formats) = json_val
            .pointer("/streamingData/adaptiveFormats")
            .and_then(|f| f.as_array())
        {
            for fmt in formats {
                let mime_type = fmt.get("mimeType").and_then(|m| m.as_str()).unwrap_or("");
                if !mime_type.starts_with("audio/") {
                    continue;
                }

                let stream_url = if let Some(url_str) = fmt.get("url").and_then(|u| u.as_str()) {
                    url_str.to_string()
                } else {
                    continue;
                };

                let itag = fmt.get("itag").and_then(|i| i.as_u64()).unwrap_or(0) as u32;
                let bitrate = fmt.get("bitrate").and_then(|b| b.as_u64()).unwrap_or(0) as u32;

                let sample_rate = fmt
                    .get("audioSampleRate")
                    .and_then(|s| s.as_str())
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(48000);

                let channels = fmt.get("audioChannels").and_then(|c| c.as_u64()).unwrap_or(2) as u16;

                let content_length = fmt
                    .get("contentLength")
                    .and_then(|c| c.as_str())
                    .and_then(|c| c.parse::<u64>().ok());

                let codec = if mime_type.contains("opus") {
                    AudioCodec::Opus
                } else if mime_type.contains("mp4a") || mime_type.contains("aac") {
                    AudioCodec::Aac
                } else {
                    AudioCodec::Unknown
                };

                audio_formats.push(AudioFormat {
                    itag,
                    mime_type: mime_type.to_string(),
                    codec,
                    bitrate,
                    sample_rate,
                    channels,
                    content_length,
                    url: stream_url,
                });
            }
        }

        if audio_formats.is_empty() {
            return Err(CoreError::Extraction("No direct audio streams in response".to_string()));
        }

        let expires_at = audio_formats.first().and_then(|f| {
            Url::parse(&f.url).ok().and_then(|parsed| {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == "expire")
                    .and_then(|(_, v)| v.parse::<u64>().ok())
            })
        });

        Ok(StreamInfo {
            video_id: video_id.to_string(),
            title,
            duration_ms,
            formats: audio_formats,
            loudness_db,
            expires_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_response_is_parsed() {
        let info = InnerTubeClient::parse_player("abc", &json!({
            "playabilityStatus": {"status": "OK"},
            "videoDetails": {"title": "Judul", "lengthSeconds": "213"},
            "streamingData": {"adaptiveFormats": [
                {"itag": 137, "mimeType": "video/mp4", "url": "https://x/v"},
                {"itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 160000, "url": "https://x/o?expire=9"},
                {"itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 128000, "contentLength": "42", "loudnessDb": 5.5, "url": "https://x/a?expire=9"}
            ]}
        })).unwrap();
        assert_eq!((info.duration_ms, info.loudness_db, info.expires_at), (213_000, Some(5.5), Some(9)));
        assert_eq!(info.formats.len(), 2);
        let best = info.best_audio_format().unwrap();
        assert_eq!((best.itag, best.content_length), (140, Some(42)));
    }

    #[test]
    fn bot_check_is_recognised_whatever_the_status() {
        for status in ["LOGIN_REQUIRED", "UNPLAYABLE"] {
            let res = InnerTubeClient::parse_player("abc", &json!({
                "playabilityStatus": {"status": status, "reason": "Sign in to confirm you\u{2019}re not a bot"}
            }));
            assert!(matches!(res, Err(CoreError::BotCheck(_))));
        }
        let gone = InnerTubeClient::parse_player("abc", &json!({"playabilityStatus": {"status": "ERROR", "reason": "Video unavailable"}}));
        assert!(matches!(gone, Err(CoreError::Extraction(_))));
    }

    #[tokio::test]
    #[ignore = "menghubungi YouTube; jalankan seperlunya"]
    async fn live_stream_info() {
        let info = InnerTubeClient::new().get_stream_info("5F28ye50-Kc").await.unwrap();
        assert!(info.best_audio_format().is_some());
    }
}
