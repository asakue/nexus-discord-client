//! Nexus core: Discord REST, gateway, voice signalling and the data model.

pub mod auth;
pub mod browser_login;
pub mod error;
pub mod gateway;
pub mod ids;
pub mod models;
pub mod rest;
pub mod voice;

pub use error::{Error, Result};
pub use ids::Id;
pub use models::*;
pub use rest::Rest;

/// The token scheme decided by [`Rest::new`].
pub use rest::AuthScheme;
