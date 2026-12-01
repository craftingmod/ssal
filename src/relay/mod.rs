pub mod allowlist;
pub mod daemon;

use std::path::{Path, PathBuf};

pub const RELAY_CONTROL_SOCK: &str = "run/relayd.sock";
pub const RELAY_CAMERA_SOCK: &str = "run/relay-camera.sock";
pub const RELAY_MIC_SOCK: &str = "run/relay-mic.sock";
pub const RELAY_NOTIFICATION_SOCK: &str = "run/relay-notification.sock";
pub const RELAY_APP_SOCK: &str = "run/relay-app.sock";

pub fn control_socket_path(root: &Path) -> PathBuf {
    root.join(RELAY_CONTROL_SOCK)
}

pub fn camera_socket_path(root: &Path) -> PathBuf {
    root.join(RELAY_CAMERA_SOCK)
}

pub fn mic_socket_path(root: &Path) -> PathBuf {
    root.join(RELAY_MIC_SOCK)
}

pub fn notification_socket_path(root: &Path) -> PathBuf {
    root.join(RELAY_NOTIFICATION_SOCK)
}

pub fn app_socket_path(root: &Path) -> PathBuf {
    root.join(RELAY_APP_SOCK)
}
