//! Persisted user preferences with OS-backed token encryption on Windows (DPAPI).

use crate::theme::config_dir;
use nexus_audio::DspConfig;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// User token (encrypted with Windows DPAPI when stored on disk).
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
    pub show_typing: bool,
    pub highlight_mentions: bool,
    pub notify_flash: bool,
    pub notify_sound: bool,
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
            show_typing: true,
            highlight_mentions: true,
            notify_flash: true,
            notify_sound: false,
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
        let mut prefs: Prefs = match std::fs::read_to_string(&path) {
            Ok(src) => serde_json::from_str(&src).unwrap_or_else(|e| {
                tracing::warn!(%e, path = %path.display(), "prefs were unreadable, using defaults");
                Prefs::default()
            }),
            Err(_) => Prefs::default(),
        };
        if !prefs.token.is_empty() {
            if let Some(plain) = decrypt_token(&prefs.token) {
                let was_plaintext = !prefs.token.starts_with("dpapi:");
                prefs.token = plain;
                if was_plaintext && cfg!(target_os = "windows") {
                    prefs.save();
                }
            } else {
                tracing::warn!("could not decrypt stored token; clearing it");
                prefs.token.clear();
            }
        }
        prefs
    }

    pub fn parsed_read_marks(&self) -> std::collections::HashMap<nexus_core::Id, u64> {
        self.read_marks
            .iter()
            .filter_map(|(k, &v)| k.parse::<u64>().ok().map(|id| (nexus_core::Id(id), v)))
            .collect()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut to_write = self.clone();
        if !self.remember_token || self.token.trim().is_empty() {
            to_write.token.clear();
        } else {
            to_write.token = encrypt_token(&self.token);
        }
        match serde_json::to_string_pretty(&to_write) {
            Ok(json) => {
                let tmp = path.with_extension("json.tmp");
                if let Err(e) = std::fs::write(&tmp, &json) {
                    tracing::warn!(%e, "could not write temp prefs");
                    return;
                }
                restrict_permissions(&tmp);
                if let Err(e) = std::fs::rename(&tmp, &path) {
                    // Fallback on Windows if rename over existing fails.
                    let _ = std::fs::remove_file(&tmp);
                    if let Err(e2) = std::fs::write(&path, json) {
                        tracing::warn!(%e, %e2, "could not save prefs");
                    } else {
                        restrict_permissions(&path);
                    }
                }
            }
            Err(e) => tracing::warn!(%e, "could not serialise prefs"),
        }
    }
}

#[cfg(target_os = "windows")]
mod dpapi {
    use base64::Engine;
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    pub fn encrypt(plain: &str) -> String {
        let mut bytes = plain.as_bytes().to_vec();
        let in_blob = DataBlob {
            cb_data: bytes.len() as u32,
            pb_data: bytes.as_mut_ptr(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pb_data.is_null() {
            return String::new();
        }
        let slice =
            unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) };
        let b64 = base64::engine::general_purpose::STANDARD.encode(slice);
        unsafe {
            LocalFree(out_blob.pb_data as *mut c_void);
        }
        format!("dpapi:{b64}")
    }

    pub fn decrypt(stored: &str) -> Option<String> {
        let Some(b64) = stored.strip_prefix("dpapi:") else {
            // Legacy plaintext token: return as-is so load() can migrate it.
            return Some(stored.to_string());
        };
        let mut raw = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        let in_blob = DataBlob {
            cb_data: raw.len() as u32,
            pb_data: raw.as_mut_ptr(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pb_data.is_null() {
            return None;
        }
        let slice =
            unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) };
        let res = String::from_utf8(slice.to_vec()).ok();
        unsafe {
            LocalFree(out_blob.pb_data as *mut c_void);
        }
        res
    }
}

fn encrypt_token(plain: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        dpapi::encrypt(plain)
    }
    #[cfg(not(target_os = "windows"))]
    {
        plain.to_string()
    }
}

fn decrypt_token(stored: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        dpapi::decrypt(stored)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Some(stored.strip_prefix("dpapi:").unwrap_or(stored).to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_encrypt_decrypt_roundtrip() {
        let secret = "mfa.example_secret_token_value";
        let encrypted = encrypt_token(secret);
        #[cfg(target_os = "windows")]
        {
            assert!(encrypted.starts_with("dpapi:"));
            assert_ne!(encrypted, secret);
        }
        assert_eq!(decrypt_token(&encrypted).as_deref(), Some(secret));
    }

    #[test]
    fn corrupted_dpapi_returns_none() {
        #[cfg(target_os = "windows")]
        {
            assert!(decrypt_token("dpapi:not-valid-ciphertext").is_none());
        }
    }

    #[test]
    fn read_marks_json_schema_and_parsed_mirror() {
        let mut prefs = Prefs::default();
        prefs.read_marks.insert("123456789".into(), 987654321);
        prefs.read_marks.insert("invalid_key".into(), 42);
        let json = serde_json::to_string(&prefs).unwrap();
        let decoded: Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.read_marks.get("123456789"), Some(&987654321));
        let parsed = decoded.parsed_read_marks();
        assert_eq!(parsed.get(&nexus_core::Id(123456789)), Some(&987654321));
        assert_eq!(parsed.len(), 1);
    }
}
