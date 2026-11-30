//! auto_backup の本体。実行ファイルはこれを使う

pub mod app;
pub mod archive;
pub mod config;
pub mod manifest;
pub mod paths;
pub mod progress;
pub mod settings;
pub mod update;
#[cfg(windows)]
pub mod vss;
