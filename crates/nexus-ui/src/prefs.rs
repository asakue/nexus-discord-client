//! Persisted user preferences.

use crate::theme::config_dir;
use nexus_audio::DspConfig;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// User token. Written to `prefs.json` next to the themes; see README.
    pub token: String,
    pub remember_token: bool,
    pub theme: String,
    pub volume: f32,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub dsp: DspConfig,
    pub show_members: bool,
    pub push_to_talk: bool,
    pub jitter_target: usize,
    pub window: [f32; 2],
    /// `false` until the welcome screen has been completed once.
    pub onboarded: bool,
    /// Interface element switches and layout knobs from the Client settings.
    pub ui: UiPrefs,
    /// Last read message id per channel, so unread markers survive a restart.
    pub read_marks: std::collections::HashMap<String, u64>,
}

/// Everything about the window that is not part of the colour theme: which
/// elements exist, how dense they are and how text is drawn.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub show_rail: bool,
    pub show_user_panel: bool,
    pub show_avatars: bool,
    pub show_timestamps: bool,
    pub show_hover_toolbar: bool,
    pub show_reactions: bool,
    pub show_member_groups: bool,
    pub show_topic: bool,
    /// Cozy keeps Discord's spacing, compact shrinks every row.
    pub compact: bool,
    /// Interface scale, applied as pixels-per-point.
    pub scale: f32,
    /// Multiplier on the message font only.
    pub message_font_scale: f32,
    pub clock_24h: bool,
    pub reduce_motion: bool,
    /// Draw the accent glow on the selected server.
    pub rail_glow: bool,
    /// Show the tiny "Nexus" wordmark in the channel header.
    pub show_wordmark: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs {
            show_rail: true,
            show_user_panel: true,
            show_avatars: true,
            show_timestamps: true,
            show_hover_toolbar: true,
            show_reactions: true,
            show_member_groups: true,
            show_topic: true,
            compact: false,
            scale: 1.0,
            message_font_scale: 1.0,
            clock_24h: true,
            reduce_motion: false,
            rail_glow: true,
            show_wordmark: false,
        }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            token: String::new(),
            remember_token: true,
            theme: "Discord Dark".into(),
            volume: 1.0,
            input_device: None,
            output_device: None,
            dsp: DspConfig::default(),
            show_members: true,
            push_to_talk: false,
            jitter_target: 2,
            window: [1360.0, 860.0],
            onboarded: false,
            ui: UiPrefs::default(),
            read_marks: std::collections::HashMap::new(),
        }
    }
}

impl Prefs {
    pub fn path() -> PathBuf {
        config_dir().join("prefs.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(src) => serde_json::from_str(&src).unwrap_or_else(|e| {
                tracing::warn!(%e, path = %path.display(), "prefs were unreadable, using defaults");
                Prefs::default()
            }),
            Err(_) => Prefs::default(),
        }
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let to_write = if self.remember_token {
            self.clone()
        } else {
            let mut clone = self.clone();
            clone.token.clear();
            clone
        };
        match serde_json::to_string_pretty(&to_write) {
            Ok(json) => {
                if let Err(e) = std::fs::write(&path, json) {
                    tracing::warn!(%e, "could not write prefs");
                } else {
                    restrict_permissions(&path);
                }
            }
            Err(e) => tracing::warn!(%e, "could not serialise prefs"),
        }
    }
}

/// Best-effort tightening of the credential file (no-op on Windows for ACLs).
#[cfg(unix)]
fn restrict_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perm = meta.permissions();
        perm.set_mode(0o600);
        let _ = std::fs::set_permissions(path, perm);
    }
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &std::path::Path) {}
