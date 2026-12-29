pub mod discord;
pub mod login;
pub mod media_controls;
pub mod tray;

pub use discord::{Discord, NowPlaying};
pub use login::sign_in;
#[cfg(windows)]
pub use login::{load_secret, save_secret};
pub use media_controls::MediaControlsIntegration;
pub use souvlaki::{MediaControlEvent, SeekDirection};
#[cfg(windows)]
pub use tray::{announce_running, set_window_visible, show_error};
pub use tray::{TrayEvent, TrayIntegration};
