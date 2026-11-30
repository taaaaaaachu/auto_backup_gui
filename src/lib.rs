//! auto_backup_gui の本体。実行ファイルはこれを使う

pub mod anim;
pub mod app;
pub mod archive;
pub mod config;
pub mod gui;
pub mod icon;
pub mod manifest;
pub mod paths;
pub mod progress;
pub mod settings;
pub mod update;
#[cfg(windows)]
pub mod vss;
