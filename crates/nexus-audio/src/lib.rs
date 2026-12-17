//! Nexus audio: DSP chain, codecs, RTP transport and the capture/playback engine.

pub mod capture;
pub mod codec;
pub mod dsp;
pub mod engine;
pub mod jitter;
pub mod playback;
pub mod rtp;
pub mod transport;
pub mod worker;

pub use dsp::{DspConfig, FrameStats, VoiceProcessor};
pub use engine::{AudioEngine, EngineConfig, TickReport};
pub use jitter::{JitterBuffer, JitterStats};
pub use worker::{AudioHandle, AudioSnapshot};

#[cfg(target_os = "windows")]
mod wasapi_com {
    use cpal::traits::HostTrait;
    use std::ffi::c_void;
    use std::sync::{mpsc, OnceLock};

    const COINIT_MULTITHREADED: u32 = 0x0;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *const c_void, dw_co_init: u32) -> i32;
    }

    /// Initializes COM on the current dedicated audio worker thread using MTA.
    pub(crate) fn init_thread_mta() {
        // SAFETY: `CoInitializeEx(NULL, COINIT_MULTITHREADED)` is safe to invoke on
        // worker threads owned by `nexus-audio` before CPAL accesses WASAPI.
        let _ = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED) };
    }

    /// Ensures CPAL's process-global WASAPI device enumerator is initialized inside a
    /// permanent MTA thread rather than a transient STA thread that calls CoUninitialize.
    pub(crate) fn ensure_wasapi_mta() {
        static INIT: OnceLock<()> = OnceLock::new();
        INIT.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<()>(1);
            if std::thread::Builder::new()
                .name("nexus-com-mta".into())
                .spawn(move || {
                    init_thread_mta();
                    let _ = cpal::default_host().default_input_device();
                    let _ = tx.send(());
                    loop {
                        std::thread::park();
                    }
                })
                .is_ok()
            {
                let _ = rx.recv();
            }
        });
    }
}

#[cfg(not(target_os = "windows"))]
mod wasapi_com {
    pub(crate) fn init_thread_mta() {}
    pub(crate) fn ensure_wasapi_mta() {}
}

pub(crate) use wasapi_com::{ensure_wasapi_mta, init_thread_mta};

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("audio device error: {0}")]
    Device(String),

    #[error("codec error: {0}")]
    Codec(String),

    #[error("crypto error: {0}")]
    Crypto(String),

    #[error("transport error: {0}")]
    Transport(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, AudioError>;
