#![forbid(unsafe_code)]
//! Application runtime assembly, headless controller, and `eframe`/`wgpu` desktop shell for GlossGraph.

pub mod app;
pub mod controller;

pub use app::GlossDesktopApp;
pub use controller::{AppController, AppError, PendingRegionTexture, PendingTextureUpdate};
