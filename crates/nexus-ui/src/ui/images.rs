//! Avatar and server-icon cache.
//!
//! Discord serves avatars from its CDN. They are downloaded on a worker thread,
//! decoded with `image`, kept in a disk cache under `%TEMP%` and uploaded as
//! egui textures during the next frame, so the UI thread never blocks.

use eframe::egui::{self, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

struct Cache {
    tx: Sender<String>,
    rx: Receiver<(String, Option<image::RgbaImage>)>,
    textures: HashMap<String, TextureHandle>,
    pending: HashSet<String>,
    failed: HashSet<String>,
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
        })
    })
}

fn disk_path(url: &str) -> std::path::PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in url.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let dir = std::env::temp_dir().join("nexus-avatars");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{hash:016x}.img"))
}

fn worker(rx: Receiver<String>, tx: Sender<(String, Option<image::RgbaImage>)>) {
    let client = match reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) nexus/0.1")
        .timeout(std::time::Duration::from_secs(12))
        .build()
    {
        Ok(client) => client,
        Err(_) => return,
    };

    while let Ok(url) = rx.recv() {
        let path = disk_path(&url);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(_) => match client.get(&url).send().and_then(|r| r.error_for_status()) {
                Ok(response) => match response.bytes() {
                    Ok(bytes) => {
                        let _ = std::fs::write(&path, &bytes);
                        Some(bytes.to_vec())
                    }
                    Err(_) => None,
                },
                Err(_) => None,
            },
        };
        let decoded = bytes.and_then(|bytes| {
            image::load_from_memory(&bytes)
                .ok()
                .map(|img| img.to_rgba8())
        });
        if tx.send((url, decoded)).is_err() {
            break;
        }
    }
}

/// Texture for `url`, requesting the download on first use.
pub fn texture(ctx: &Context, url: &str) -> Option<TextureHandle> {
    let mut cache = cache().lock().ok()?;

    // Move finished downloads into textures.
    let ready: Vec<(String, Option<image::RgbaImage>)> = cache.rx.try_iter().collect();
    for (url, image) in ready {
        cache.pending.remove(&url);
        match image {
            Some(image) => {
                let size = [image.width() as usize, image.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                let handle = ctx.load_texture(
                    format!("avatar:{url}"),
                    color,
                    TextureOptions::LINEAR,
                );
                cache.textures.insert(url.clone(), handle);
            }
            None => {
                cache.failed.insert(url.clone());
            }
        }
    }

    if let Some(handle) = cache.textures.get(url) {
        return Some(handle.clone());
    }
    if !cache.pending.contains(url) && !cache.failed.contains(url) {
        cache.pending.insert(url.to_string());
        let _ = cache.tx.send(url.to_string());
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
    }
    None
}

/// True once the cache has given up on a url (404, offline).
pub fn is_failed(url: &str) -> bool {
    cache()
        .lock()
        .map(|c| c.failed.contains(url))
        .unwrap_or(false)
}
