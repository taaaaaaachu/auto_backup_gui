use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::Local;

/// `advance` をこれより短い間隔では送らない(画面の更新には十分で、チャネルを溢れさせない)。
const ADVANCE_INTERVAL: Duration = Duration::from_millis(100);

pub trait ProgressReporter {
    /// `total` を指定した進捗はバイト数として、`None` の進捗は件数として表示する。
    fn start(&mut self, label: &str, total: Option<u64>);
    fn advance(&mut self, amount: u64);
    fn finish(&mut self);
}

pub struct NoProgress;

impl ProgressReporter for NoProgress {
    fn start(&mut self, _label: &str, _total: Option<u64>) {}
    fn advance(&mut self, _amount: u64) {}
    fn finish(&mut self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// 処理の側から画面へ送る出来事。
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Log(Level, String),
    /// `index` 番目(0 始まり)のバックアップ元を始めた
    Source {
        index: usize,
        count: usize,
        path: PathBuf,
    },
    Start {
        label: String,
        total: Option<u64>,
    },
    /// 今の進捗の累計
    Progress(u64),
    Finish,
}

/// ログファイルへの追記と、進捗・ログの出来事の送り出しをまとめたもの。
pub struct Output {
    send: Box<dyn FnMut(Event) + Send>,
    log: Option<std::fs::File>,
    current: u64,
    last_sent: Option<Instant>,
}

impl Output {
    pub fn new(send: impl FnMut(Event) + Send + 'static) -> Self {
        Self {
            send: Box::new(send),
            log: None,
            current: 0,
            last_sent: None,
        }
    }

    pub fn open_log(&mut self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("failed to open log {}", path.display()))?;
        self.log = Some(file);
        Ok(())
    }

    pub fn info(&mut self, message: &str) -> Result<()> {
        self.write(Level::Info, message)
    }

    pub fn warn(&mut self, message: &str) -> Result<()> {
        self.write(Level::Warn, message)
    }

    /// 処理が失敗したとき。ログファイルに書けなくても画面には出す。
    pub fn error(&mut self, message: &str) {
        let _ = self.write(Level::Error, message);
    }

    fn write(&mut self, level: Level, message: &str) -> Result<()> {
        (self.send)(Event::Log(level, message.to_string()));
        if let Some(file) = &mut self.log {
            let name = match level {
                Level::Info => "INFO",
                Level::Warn => "WARN",
                Level::Error => "ERROR",
            };
            writeln!(file, "[{}] {name} {message}", Local::now().to_rfc3339())?;
        }
        Ok(())
    }

    pub fn source(&mut self, index: usize, count: usize, path: &Path) {
        (self.send)(Event::Source {
            index,
            count,
            path: path.to_path_buf(),
        });
    }
}

impl ProgressReporter for Output {
    fn start(&mut self, label: &str, total: Option<u64>) {
        self.current = 0;
        self.last_sent = None;
        (self.send)(Event::Start {
            label: label.to_string(),
            total,
        });
    }

    fn advance(&mut self, amount: u64) {
        self.current = self.current.saturating_add(amount);
        if self
            .last_sent
            .is_some_and(|at| at.elapsed() < ADVANCE_INTERVAL)
        {
            return;
        }
        self.last_sent = Some(Instant::now());
        (self.send)(Event::Progress(self.current));
    }

    fn finish(&mut self) {
        (self.send)(Event::Progress(self.current));
        (self.send)(Event::Finish);
    }
}

/// バイト数を B / KB / MB / GB で表示する。
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.2} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn recording() -> (Output, Arc<Mutex<Vec<Event>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        (Output::new(move |e| sink.lock().unwrap().push(e)), events)
    }

    #[test]
    fn advance_is_throttled_but_finish_sends_the_total() {
        let (mut out, events) = recording();
        out.start("copy bytes", Some(30));
        out.advance(10);
        out.advance(10); // 間引かれる
        out.advance(10); // 間引かれる
        out.finish();
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                Event::Start {
                    label: "copy bytes".into(),
                    total: Some(30)
                },
                Event::Progress(10),
                Event::Progress(30),
                Event::Finish,
            ]
        );
    }

    #[test]
    fn start_resets_the_count() {
        let (mut out, events) = recording();
        out.start("a", Some(5));
        out.advance(5);
        out.start("b", Some(5));
        out.finish();
        assert_eq!(events.lock().unwrap()[3], Event::Progress(0));
    }

    #[test]
    fn log_goes_to_both_the_file_and_the_screen() {
        let dir = std::env::temp_dir().join(format!("auto_backup_out_{}", std::process::id()));
        let path = dir.join("sub").join("log.txt");
        let (mut out, events) = recording();
        out.open_log(&path).unwrap();
        out.info("hello").unwrap();
        out.error("boom");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("INFO hello"), "{text}");
        assert!(text.contains("ERROR boom"), "{text}");
        assert_eq!(
            events.lock().unwrap()[0],
            Event::Log(Level::Info, "hello".into())
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn format_size_switches_unit_by_magnitude() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(2048), "2 KB");
        assert_eq!(format_size(1536 * 1024), "1.5 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.00 GB");
    }
}
