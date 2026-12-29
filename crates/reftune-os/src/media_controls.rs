use reftune_core::{PlaybackState, Result, Track};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;
use tracing::{debug, error, info};

pub struct MediaControlsIntegration {
    controls: Option<MediaControls>,
}

impl MediaControlsIntegration {
    pub fn new(hwnd: Option<*mut std::ffi::c_void>) -> Result<Self> {
        #[cfg(target_os = "windows")]
        let config = PlatformConfig {
            dbus_name: "reftune",
            display_name: "RefTune",
            hwnd,
        };

        #[cfg(not(target_os = "windows"))]
        let config = PlatformConfig {
            dbus_name: "reftune",
            display_name: "RefTune",
            hwnd: None,
        };

        match MediaControls::new(config) {
            Ok(controls) => {
                info!("SMTC / OS Media Controls initialized successfully");
                Ok(Self {
                    controls: Some(controls),
                })
            }
            Err(e) => {
                error!("Failed to initialize OS media controls: {:?}", e);
                // Return instance with None so app continues gracefully even if OS media controls fail
                Ok(Self { controls: None })
            }
        }
    }

    pub fn attach_event_handler<F>(&mut self, handler: F)
    where
        F: Fn(MediaControlEvent) + Send + 'static,
    {
        if let Some(controls) = &mut self.controls {
            if let Err(e) = controls.attach(handler) {
                error!("Failed to attach media controls handler: {:?}", e);
            }
        }
    }

    pub fn update_metadata(&mut self, track: &Track) {
        if let Some(controls) = &mut self.controls {
            let meta = MediaMetadata {
                title: Some(&track.title),
                artist: Some(&track.artist_name),
                album: track.album_name.as_deref(),
                duration: Some(Duration::from_millis(track.duration_ms)),
                cover_url: track.thumbnail_url.as_deref(),
            };

            if let Err(e) = controls.set_metadata(meta) {
                debug!("Failed to update SMTC metadata: {:?}", e);
            }
        }
    }

    pub fn update_playback(&mut self, state: &PlaybackState, pos_ms: u64) {
        if let Some(controls) = &mut self.controls {
            let progress = Some(MediaPosition(Duration::from_millis(pos_ms)));
            let playback = match state {
                PlaybackState::Playing => MediaPlayback::Playing { progress },
                PlaybackState::Paused => MediaPlayback::Paused { progress },
                PlaybackState::Buffering => MediaPlayback::Playing { progress },
                _ => MediaPlayback::Stopped,
            };

            if let Err(e) = controls.set_playback(playback) {
                debug!("Failed to update SMTC playback state: {:?}", e);
            }
        }
    }
}
