#![forbid(unsafe_code)]
//! Application runtime assembly, headless controller, and `eframe`/`wgpu` desktop shell for GlossGraph.

pub mod app;
pub mod app_config;
pub mod controller;

pub use app::{GlossDesktopApp, MINDMAP_TEX_VRAM_BUDGET_BYTES};
pub use app_config::{
    app_config_path, default_app_config_dir, default_app_config_dir_with_env, load_app_config,
    save_app_config, vault_data_dir, AppConfig,
};
pub use controller::{AppController, AppError, PendingRegionTexture, PendingTextureUpdate};
