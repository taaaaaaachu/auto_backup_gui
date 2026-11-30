use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Config {
    pub source: SourceConfig,
    pub destination: DestinationConfig,
    #[serde(default)]
    pub archive: ArchiveConfig,
    #[serde(default)]
    pub exclude: ExcludeConfig,
    #[serde(default)]
    pub behavior: BehaviorConfig,
    #[serde(default)]
    pub work: WorkConfig,
    #[serde(default)]
    pub log: LogConfig,
}

#[derive(Debug, Deserialize)]
pub struct SourceConfig {
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Deserialize)]
pub struct DestinationConfig {
    pub path: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct ArchiveConfig {
    /// 省略時は分割しない。
    pub max_part_size_mb: Option<u64>,
    #[serde(default = "default_compression_level")]
    pub compression_level: i32,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            max_part_size_mb: None,
            compression_level: default_compression_level(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ExcludeConfig {
    #[serde(default)]
    pub patterns: Vec<String>,
    /// 中身ごと除外するフォルダ・ファイル。
    #[serde(default)]
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Deserialize)]
pub struct BehaviorConfig {
    #[serde(default = "default_true")]
    pub verify_after_copy: bool,
    #[serde(default = "default_true")]
    pub delete_local_archive_after_copy: bool,
    #[serde(default)]
    pub skip_unreadable_files: bool,
    #[serde(default = "default_true")]
    pub check_for_updates: bool,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            verify_after_copy: true,
            delete_local_archive_after_copy: true,
            skip_unreadable_files: false,
            check_for_updates: true,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct WorkConfig {
    pub path: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LogConfig {
    pub path: Option<PathBuf>,
}

/// ログの既定のファイル名(設定ファイルと同じフォルダに置く)。
pub const DEFAULT_LOG_FILE: &str = "auto_backup_gui.log";

/// 相対パスを `base_dir`(設定ファイルのフォルダ)基準にする。
pub fn resolve(base_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

/// 作業フォルダ。省略時は OS の一時フォルダ配下。
pub fn work_dir(base_dir: &Path, path: Option<&Path>) -> PathBuf {
    path.map_or_else(
        || std::env::temp_dir().join("auto_backup_gui"),
        |p| resolve(base_dir, p),
    )
}

/// ログファイル。省略時は設定ファイルと同じフォルダの auto_backup_gui.log。
pub fn log_path(base_dir: &Path, path: Option<&Path>) -> PathBuf {
    resolve(base_dir, path.unwrap_or(Path::new(DEFAULT_LOG_FILE)))
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let base_dir = path.parent().unwrap_or(Path::new(""));
        Self::parse(&text, base_dir)
            .with_context(|| format!("failed to load config {}", path.display()))
    }

    /// 読んで、相対パスを `base_dir` 基準にしてから確かめる。
    pub fn parse(text: &str, base_dir: &Path) -> Result<Self> {
        let mut config: Self = toml::from_str(text)?;
        anyhow::ensure!(
            !config.destination.path.as_os_str().is_empty(),
            "destination.path must not be empty"
        );
        for path in config
            .source
            .paths
            .iter_mut()
            .chain(config.exclude.paths.iter_mut())
            .chain([&mut config.destination.path])
        {
            *path = resolve(base_dir, path);
        }
        config.work.path = Some(work_dir(base_dir, config.work.path.as_deref()));
        config.log.path = Some(log_path(base_dir, config.log.path.as_deref()));
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            !self.source.paths.is_empty(),
            "source.paths must not be empty"
        );
        anyhow::ensure!(
            self.archive.max_part_size_mb != Some(0),
            "archive.max_part_size_mb must be greater than 0"
        );
        for path in &self.exclude.paths {
            anyhow::ensure!(
                self.source
                    .paths
                    .iter()
                    .any(|source| crate::paths::relative_to(source, path).is_some()),
                "exclude.paths is not inside any source.paths: {}",
                path.display()
            );
        }
        Ok(())
    }

    /// 分割サイズ。`max_part_size_mb` 省略時は上限なし(分割しない)。
    pub fn max_part_size_bytes(&self) -> u64 {
        self.archive
            .max_part_size_mb
            .map_or(u64::MAX, |mb| mb.saturating_mul(1024 * 1024))
    }

    pub fn work_dir(&self) -> PathBuf {
        self.work.path.clone().expect("resolved in parse")
    }

    pub fn log_path(&self) -> PathBuf {
        self.log.path.clone().expect("resolved in parse")
    }
}

fn default_true() -> bool {
    true
}

fn default_compression_level() -> i32 {
    6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config> {
        Config::parse(text, Path::new("C:/app"))
    }

    const MINIMAL: &str = r#"
[source]
paths = ["C:/data"]

[destination]
path = "D:/backups"
"#;

    #[test]
    fn archive_section_can_be_omitted() {
        let config = parse(MINIMAL).expect("minimal config should parse");
        assert_eq!(config.archive.compression_level, 6);
        assert!(config.behavior.check_for_updates);
        // 省略時は分割しない
        assert_eq!(config.max_part_size_bytes(), u64::MAX);
    }

    #[test]
    fn omitted_work_and_log_use_defaults() {
        let config = parse(MINIMAL).expect("parse");
        assert_eq!(
            config.work_dir(),
            std::env::temp_dir().join("auto_backup_gui")
        );
        assert_eq!(
            config.log_path(),
            Path::new("C:/app").join("auto_backup_gui.log")
        );
    }

    #[test]
    fn relative_paths_are_based_on_the_config_folder() {
        let config = parse(
            r#"
[source]
paths = ["data"]
[destination]
path = "../backups"
[exclude]
paths = ["data/cache"]
[work]
path = "work"
[log]
path = "logs/a.log"
"#,
        )
        .expect("parse");
        let base = Path::new("C:/app");
        assert_eq!(config.source.paths, vec![base.join("data")]);
        assert_eq!(config.destination.path, base.join("../backups"));
        assert_eq!(config.exclude.paths, vec![base.join("data/cache")]);
        assert_eq!(config.work_dir(), base.join("work"));
        assert_eq!(config.log_path(), base.join("logs/a.log"));
    }

    #[test]
    fn max_part_size_is_converted_to_bytes() {
        let config = parse(&format!(
            "{MINIMAL}
[archive]
max_part_size_mb = 500
"
        ))
        .expect("config should parse");
        assert_eq!(config.max_part_size_bytes(), 500 * 1024 * 1024);
    }

    #[test]
    fn zero_max_part_size_is_rejected() {
        assert!(parse(&format!(
            "{MINIMAL}
[archive]
max_part_size_mb = 0
"
        ))
        .is_err());
    }

    #[test]
    fn update_check_can_be_disabled() {
        let config = parse(&format!(
            "{MINIMAL}
[behavior]
check_for_updates = false
"
        ))
        .expect("config should parse");
        assert!(!config.behavior.check_for_updates);
    }

    #[test]
    fn exclude_paths_must_be_inside_a_source() {
        let with = |path: &str| {
            parse(&format!(
                "{MINIMAL}
[exclude]
paths = ['{path}']
"
            ))
        };
        assert!(with("c:/DATA/target").is_ok());
        assert!(with(r"C:\data\target").is_ok());
        assert!(with("C:/other/target").is_err());
        assert!(with("C:/data").is_err());
        assert!(with("target").is_err());
    }
}
