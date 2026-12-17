//! Bounded avatar, server-icon, and attachment image cache.
//!
//! Discord serves images from its CDN. They are downloaded on a worker thread,
//! decoded with `image`, kept in an LRU-bounded disk cache under `%TEMP%`, and
//! uploaded as bounded egui textures during the next frame.

use eframe::egui::{self, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_DIMENSION: u32 = 1024;
const MAX_TEXTURES: usize = 256;
const MAX_DISK_FILES: usize = 400;
const MAX_DISK_BYTES: u64 = 100 * 1024 * 1024;

struct TextureEntry {
    handle: TextureHandle,
    size: egui::Vec2,
    last_used: u64,
}

struct Cache {
    tx: Sender<String>,
    rx: Receiver<(String, Option<image::RgbaImage>)>,
    textures: HashMap<String, TextureEntry>,
    pending: HashSet<String>,
    failed: HashSet<String>,
    tick: u64,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let (url_tx, url_rx) = channel::<String>();
        let (img_tx, img_rx) = channel::<(String, Option<image::RgbaImage>)>();
        std::thread::Builder::new()
            .name("nexus-avatars".into())
            .spawn(move || worker(url_rx, img_tx))
            .ok();
        Mutex::new(Cache {
            tx: url_tx,
            rx: img_rx,
            textures: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            tick: 0,
        })
    })
}

fn cache_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("nexus-avatars");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn disk_path(url: &str) -> std::path::PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in url.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    cache_dir().join(format!("{hash:016x}.img"))
}

fn prune_disk_cache() {
    let dir = cache_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(std::path::PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                total_bytes = total_bytes.saturating_add(len);
                files.push((path, len, mtime));
            }
        }
    }
    if files.len() <= MAX_DISK_FILES && total_bytes <= MAX_DISK_BYTES {
        return;
    }
    files.sort_by_key(|(_, _, mtime)| *mtime);
    let mut count = files.len();
    for (path, len, _) in files {
        if count <= MAX_DISK_FILES && total_bytes <= MAX_DISK_BYTES {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            count = count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(len);
        }
    }
}

fn worker(rx: Receiver<String>, tx: Sender<(String, Option<image::RgbaImage>)>) {
    prune_disk_cache();

    let client = match reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) nexus/0.1")
        .timeout(std::time::Duration::from_secs(12))
        .build()
    {
        Ok(client) => client,
        Err(_) => return,
    };

    while let Ok(url) = rx.recv() {
        if !nexus_core::rest::is_allowed_cdn_url(&url) {
            if tx.send((url, None)).is_err() {
                break;
            }
            continue;
        }
        let path = disk_path(&url);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) if bytes.len() <= MAX_IMAGE_BYTES => Some(bytes),
            Ok(_) => {
                let _ = std::fs::remove_file(&path);
                None
            }
            Err(_) => match client.get(&url).send().and_then(|r| r.error_for_status()) {
                Ok(response) => {
                    let too_big = response
                        .content_length()
                        .map(|n| n > MAX_IMAGE_BYTES as u64)
                        .unwrap_or(false);
                    if too_big {
                        None
                    } else {
                        let mut buf = Vec::new();
                        match response
                            .take((MAX_IMAGE_BYTES + 1) as u64)
                            .read_to_end(&mut buf)
                        {
                            Ok(_) if buf.len() <= MAX_IMAGE_BYTES => {
                                let _ = std::fs::write(&path, &buf);
                                Some(buf)
                            }
                            _ => None,
                        }
                    }
                }
                Err(_) => None,
            },
        };
        let decoded = bytes.and_then(|bytes| match image::load_from_memory(&bytes) {
            Ok(img) => {
                let img = if img.width() > MAX_DIMENSION || img.height() > MAX_DIMENSION {
                    img.thumbnail(MAX_DIMENSION, MAX_DIMENSION)
                } else {
                    img
                };
                Some(img.to_rgba8())
            }
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                None
            }
        });
        if tx.send((url, decoded)).is_err() {
            break;
        }
    }
}

/// Texture and natural pixel dimensions for `url`, requesting download on first use.
pub fn texture_with_size(ctx: &Context, url: &str) -> Option<(TextureHandle, egui::Vec2)> {
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());

    // Move finished downloads into textures.
    let ready: Vec<(String, Option<image::RgbaImage>)> = cache.rx.try_iter().collect();
    for (url, image) in ready {
        cache.pending.remove(&url);
        match image {
            Some(image) => {
                let w = image.width() as f32;
                let h = image.height() as f32;
                let size = [image.width() as usize, image.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                let handle =
                    ctx.load_texture(format!("avatar:{url}"), color, TextureOptions::LINEAR);
                cache.tick = cache.tick.wrapping_add(1);
                let tick = cache.tick;
                if cache.textures.len() >= MAX_TEXTURES {
                    if let Some(oldest_key) = cache
                        .textures
                        .iter()
                        .min_by_key(|(_, v)| v.last_used)
                        .map(|(k, _)| k.clone())
                    {
                        cache.textures.remove(&oldest_key);
                    }
                }
                cache.textures.insert(
                    url,
                    TextureEntry {
                        handle,
                        size: egui::vec2(w, h),
                        last_used: tick,
                    },
                );
            }
            None => {
                cache.failed.insert(url);
            }
        }
    }

    cache.tick = cache.tick.wrapping_add(1);
    let tick = cache.tick;
    if let Some(entry) = cache.textures.get_mut(url) {
        entry.last_used = tick;
        return Some((entry.handle.clone(), entry.size));
    }
    if !cache.pending.contains(url) && !cache.failed.contains(url) {
        cache.pending.insert(url.to_string());
        let _ = cache.tx.send(url.to_string());
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
    }
    None
}

/// Texture for `url`, requesting the download on first use.
pub fn texture(ctx: &Context, url: &str) -> Option<TextureHandle> {
    texture_with_size(ctx, url).map(|(handle, _)| handle)
}

/// Clear both in-memory GPU textures and the disk cache directory.
pub fn clear_cache() {
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.textures.clear();
    c.failed.clear();
    drop(c);

    if let Ok(entries) = std::fs::read_dir(cache_dir()) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// True once the cache has given up on a url (404, offline).
pub fn is_failed(url: &str) -> bool {
    cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .failed
        .contains(url)
}
