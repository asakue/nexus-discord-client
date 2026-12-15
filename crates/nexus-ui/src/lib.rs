//! Nexus UI: theme engine, chat rendering and the eframe application.

pub mod app;
pub mod bridge;
pub mod chat;
pub mod panels;
pub mod prefs;
pub mod theme;
pub mod ui;
pub mod widgets;

pub use app::NexusApp;
pub use bridge::{UiCommand, UiEvent};
pub use prefs::Prefs;
pub use theme::{Theme, ThemeManager};
