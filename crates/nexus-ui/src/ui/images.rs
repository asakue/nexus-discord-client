//! Bounded avatar, server-icon, and attachment image cache.
//!
//! Discord serves images from its CDN. They are downloaded on a bounded worker
//! pool, decoded with `image`, kept in an LRU-bounded disk cache under `%TEMP%`,
//! and uploaded as bounded egui textures with immediate UI repaint wakeup.

use eframe::egui::{self, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_DIMENSION: u32 = 1024;
const MAX_TEXTURES: usize = 256;
const MAX_DISK_FILES: usize = 400;
const MAX_DISK_BYTES: u64 = 100 * 1024 * 1024;
const WORKER_COUNT: usize = 4;
const PRUNE_INTERVAL_WRITES: u64 = 32;
const PRUNE_MIN_SECS: u64 = 30;

static REPAINT_CTX: OnceLock<Context> = OnceLock::new();
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
static WRITE_SEQ: AtomicU64 = AtomicU64::new(0);
static PRUNING: AtomicBool = AtomicBool::new(false);
static LAST_PRUNE: Mutex<Option<Instant>> = Mutex::new(None);

struct TextureEntry {
    handle: TextureHandle,
    size: egui::Vec2,
    last_used: u64,
}

type DownloadJob = (String, u64);
type DecodedResult = (String, u64, Option<image::RgbaImage>);

struct Cache {
    tx: Sender<DownloadJob>,
    rx: Receiver<DecodedResult>,
    textures: HashMap<String, TextureEntry>,
    pending: HashSet<String>,
    failed: HashSet<String>,
    tick: u64,
    generation: u64,
    gen_atomic: Arc<AtomicU64>,
}

impl Cache {
    fn new(
        tx: Sender<DownloadJob>,
        rx: Receiver<DecodedResult>,
        gen_atomic: Arc<AtomicU64>,
    ) -> Self {
        Self {
            tx,
            rx,
            textures: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            tick: 0,
            generation: gen_atomic.load(Ordering::Acquire),
            gen_atomic,
        }
    }

    fn drain_ready(&mut self, ctx: &Context) {
        while let Ok((url, req_gen, image)) = self.rx.try_recv() {
            if req_gen != self.generation {
                continue;
            }
            self.pending.remove(&url);
            match image {
                Some(image) => {
                    let w = image.width() as f32;
                    let h = image.height() as f32;
                    let size = [image.width() as usize, image.height() as usize];
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                    let handle =
                        ctx.load_texture(format!("avatar:{url}"), color, TextureOptions::LINEAR);
                    self.tick = self.tick.wrapping_add(1);
                    let tick = self.tick;
                    if self.textures.len() >= MAX_TEXTURES {
                        if let Some(oldest_key) = self
                            .textures
                            .iter()
                            .min_by_key(|(_, v)| v.last_used)
                            .map(|(k, _)| k.clone())
                        {
                            self.textures.remove(&oldest_key);
                        }
                    }
                    self.textures.insert(
                        url,
                        TextureEntry {
                            handle,
                            size: egui::vec2(w, h),
                            last_used: tick,
                        },
                    );
                }
                None => {
                    self.failed.insert(url);
                }
            }
        }
    }

    fn get_or_enqueue(&mut self, ctx: &Context, url: &str) -> Option<(TextureHandle, egui::Vec2)> {
        self.drain_ready(ctx);

        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some(entry) = self.textures.get_mut(url) {
            entry.last_used = tick;
            return Some((entry.handle.clone(), entry.size));
        }
        if !self.pending.contains(url) && !self.failed.contains(url) {
            self.pending.insert(url.to_string());
            let _ = self.tx.send((url.to_string(), self.generation));
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }
        None
    }

    fn clear_in_memory(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.gen_atomic.store(self.generation, Ordering::Release);
        self.textures.clear();
        self.failed.clear();
        self.pending.clear();
        self.generation
    }
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let (url_tx, url_rx) = channel::<DownloadJob>();
        let (img_tx, img_rx) = channel::<DecodedResult>();
        let gen_atomic = Arc::new(AtomicU64::new(0));
        let shared_rx = Arc::new(Mutex::new(url_rx));

        let client = reqwest::blocking::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) nexus/0.1")
            .timeout(std::time::Duration::from_secs(12))
            .build()
            .ok();

        if let Some(client) = client {
            prune_disk_cache();
            for idx in 0..WORKER_COUNT {
                let rx = Arc::clone(&shared_rx);
                let tx = img_tx.clone();
                let client = client.clone();
                let gen = Arc::clone(&gen_atomic);
                std::thread::Builder::new()
                    .name(format!("nexus-avatars-{idx}"))
                    .spawn(move || worker(rx, tx, client, gen))
                    .ok();
            }
        }

        Mutex::new(Cache::new(url_tx, img_rx, gen_atomic))
    })
}

fn cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("nexus-avatars");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn disk_path(url: &str) -> PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in url.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    cache_dir().join(format!("{hash:016x}.img"))
}

fn write_atomic_in(
    dir: &Path,
    path: &Path,
    bytes: &[u8],
    generation: Option<(&AtomicU64, u64)>,
) -> std::io::Result<()> {
    if let Some((gen_atomic, req_gen)) = generation {
        if gen_atomic.load(Ordering::Acquire) != req_gen {
            return Ok(());
        }
    }
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".tmp-{}-{seq}.img.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp_path, bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Some((gen_atomic, req_gen)) = generation {
        if gen_atomic.load(Ordering::Acquire) != req_gen {
            let _ = std::fs::remove_file(&tmp_path);
            return Ok(());
        }
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

fn prune_disk_cache() {
    prune_disk_cache_in(&cache_dir());
}

fn prune_disk_cache_in(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("img") {
            continue;
        }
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

fn maybe_prune_disk_cache() {
    let n = WRITE_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    if !n.is_multiple_of(PRUNE_INTERVAL_WRITES) {
        return;
    }
    {
        let last = LAST_PRUNE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = *last {
            if at.elapsed().as_secs() < PRUNE_MIN_SECS {
                return;
            }
        }
    }
    if PRUNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    prune_disk_cache();
    *LAST_PRUNE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    PRUNING.store(false, Ordering::Release);
}

fn worker(
    rx: Arc<Mutex<Receiver<DownloadJob>>>,
    tx: Sender<DecodedResult>,
    client: reqwest::blocking::Client,
    gen_atomic: Arc<AtomicU64>,
) {
    loop {
        let job = {
            let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
            guard.recv()
        };
        let Ok((url, req_gen)) = job else {
            break;
        };

        if gen_atomic.load(Ordering::Acquire) != req_gen {
            continue;
        }

        if !nexus_core::rest::is_allowed_cdn_url(&url) {
            if tx.send((url, req_gen, None)).is_err() {
                break;
            }
            if let Some(ctx) = REPAINT_CTX.get() {
                ctx.request_repaint();
            }
            continue;
        }

        let path = disk_path(&url);
        let dir = cache_dir();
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
                                if gen_atomic.load(Ordering::Acquire) != req_gen {
                                    continue;
                                }
                                if write_atomic_in(
                                    &dir,
                                    &path,
                                    &buf,
                                    Some((gen_atomic.as_ref(), req_gen)),
                                )
                                .is_ok()
                                {
                                    maybe_prune_disk_cache();
                                }
                                Some(buf)
                            }
                            _ => None,
                        }
                    }
                }
                Err(_) => None,
            },
        };

        if gen_atomic.load(Ordering::Acquire) != req_gen {
            continue;
        }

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

        if gen_atomic.load(Ordering::Acquire) != req_gen {
            continue;
        }

        if tx.send((url, req_gen, decoded)).is_err() {
            break;
        }
        if let Some(ctx) = REPAINT_CTX.get() {
            ctx.request_repaint();
        }
    }
}

/// Texture and natural pixel dimensions for `url`, requesting download on first use.
pub fn texture_with_size(ctx: &Context, url: &str) -> Option<(TextureHandle, egui::Vec2)> {
    let _ = REPAINT_CTX.set(ctx.clone());
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.get_or_enqueue(ctx, url)
}

/// Texture for `url`, requesting the download on first use.
pub fn texture(ctx: &Context, url: &str) -> Option<TextureHandle> {
    texture_with_size(ctx, url).map(|(handle, _)| handle)
}

/// Clear both in-memory GPU textures and the disk cache directory.
pub fn clear_cache() {
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.clear_in_memory();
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

/// Number of decoded textures currently resident in memory.
pub fn cached_count() -> usize {
    cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .textures
        .len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexus-images-test-{name}-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_fast_path_returns_texture_without_enqueuing() {
        let ctx = Context::default();
        let (url_tx, url_rx) = channel::<DownloadJob>();
        let (_img_tx, img_rx) = channel::<DecodedResult>();
        let gen_atomic = Arc::new(AtomicU64::new(0));
        let mut c = Cache::new(url_tx, img_rx, gen_atomic);

        let url = "https://cdn.discordapp.com/avatars/1/abc.png";
        let handle = ctx.load_texture(
            "test-avatar",
            egui::ColorImage::from_rgba_unmultiplied([2, 2], &[255; 16]),
            TextureOptions::LINEAR,
        );
        c.textures.insert(
            url.to_string(),
            TextureEntry {
                handle,
                size: egui::vec2(2.0, 2.0),
                last_used: 0,
            },
        );

        let got = c.get_or_enqueue(&ctx, url);
        assert!(got.is_some());
        assert_eq!(got.unwrap().1, egui::vec2(2.0, 2.0));
        assert!(
            url_rx.try_recv().is_err(),
            "fast path must not enqueue download"
        );
        let t1 = c.textures[url].last_used;
        assert!(t1 >= 1, "fast path must update LRU tick");
        assert!(c.get_or_enqueue(&ctx, url).is_some());
        assert!(
            c.textures[url].last_used > t1,
            "second fast path hit must advance LRU tick"
        );
    }

    #[test]
    fn atomic_img_write_replaces_existing_without_leaving_tmp() {
        let dir = test_dir("atomic");
        let path = dir.join("deadbeef.img");
        let gen_atomic = AtomicU64::new(5);

        write_atomic_in(&dir, &path, b"first-payload", Some((&gen_atomic, 5))).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first-payload");

        write_atomic_in(&dir, &path, b"second-payload", Some((&gen_atomic, 5))).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second-payload");

        // No .tmp files left behind.
        let leftover_tmp = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("tmp"));
        assert!(!leftover_tmp, "no leftover .tmp files expected");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_cache_generation_invalidates_inflight_results_and_disk_writes() {
        let ctx = Context::default();
        let (url_tx, url_rx) = channel::<DownloadJob>();
        let (img_tx, img_rx) = channel::<DecodedResult>();
        let gen_atomic = Arc::new(AtomicU64::new(0));
        let mut c = Cache::new(url_tx, img_rx, Arc::clone(&gen_atomic));

        let url = "https://cdn.discordapp.com/avatars/2/xyz.png";
        assert!(c.get_or_enqueue(&ctx, url).is_none());
        let (enqueued_url, req_gen) = url_rx.try_recv().expect("job enqueued");
        assert_eq!(enqueued_url, url);
        assert_eq!(req_gen, 0);

        // User clears cache while download from gen 0 is in flight.
        let new_gen = c.clear_in_memory();
        assert_eq!(new_gen, 1);
        assert_eq!(gen_atomic.load(Ordering::Acquire), 1);

        // Stale gen 0 disk write must be skipped.
        let dir = test_dir("gen-skip");
        let stale_path = dir.join("stale.img");
        write_atomic_in(
            &dir,
            &stale_path,
            b"stale",
            Some((gen_atomic.as_ref(), req_gen)),
        )
        .unwrap();
        assert!(!stale_path.exists(), "stale generation must not write .img");

        // Stale gen 0 decoded image arriving on rx must be discarded.
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        img_tx.send((url.to_string(), req_gen, Some(img))).unwrap();
        // Also verify failed stale response is discarded.
        img_tx
            .send((
                "https://cdn.discordapp.com/avatars/3/fail.png".to_string(),
                req_gen,
                None,
            ))
            .unwrap();

        assert!(c.get_or_enqueue(&ctx, url).is_none());
        assert!(
            !c.textures.contains_key(url),
            "stale texture must not be inserted"
        );
        assert!(!c
            .failed
            .contains("https://cdn.discordapp.com/avatars/3/fail.png"));

        // Re-requesting enqueued with the new generation (1).
        let (_, new_req_gen) = url_rx.try_recv().expect("re-enqueued at new generation");
        assert_eq!(new_req_gen, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
