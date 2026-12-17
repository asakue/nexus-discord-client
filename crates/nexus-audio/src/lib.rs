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
