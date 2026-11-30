//! 画面で編集する設定。値だけを書き換えて保存し、設定ファイルのコメントや並び順は残す。
//! 実行に使うときは `to_config` で `Config` に変換する(検証はそちらに任せる)。

use std::path::Path;

use anyhow::Result;
use toml_edit::{Array, DocumentMut, Item, Value};

use crate::config::Config;

/// コメント付きの初期値。設定ファイルが無いときはこれを書き出す
pub const TEMPLATE: &str = include_str!("../config.example.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseOnFinish {
    OnSuccess,
    Always,
    Never,
}

impl CloseOnFinish {
    pub const ALL: [Self; 3] = [Self::OnSuccess, Self::Always, Self::Never];

    fn key(self) -> &'static str {
        match self {
            Self::OnSuccess => "on_success",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OnSuccess => "成功したときだけ閉じる",
            Self::Always => "いつも閉じる",
            Self::Never => "閉じない",
        }
    }

    /// 終了コードを見て、画面を閉じるかどうか
    pub fn should_close(self, exit_code: i32) -> bool {
        match self {
            Self::OnSuccess => exit_code == 0,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub sources: Vec<String>,
    pub destination: String,
    /// None なら分割しない
    pub max_part_size_mb: Option<u64>,
    pub compression_level: i32,
    pub exclude_patterns: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub verify_after_copy: bool,
    pub delete_local_archive_after_copy: bool,
    pub skip_unreadable_files: bool,
    pub check_for_updates: bool,
    /// 空なら既定値
    pub work_path: String,
    /// 空なら既定値
    pub log_path: String,
    pub close_on_finish: CloseOnFinish,
    /// 保存するときにコメントを残すため、読み込んだ文書を持っておく
    doc: DocumentMut,
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
    }

    /// 書いていない項目は既定値にする(手で書いた短い設定ファイルも読めるように)
    pub fn parse(text: &str) -> Result<Self, String> {
        let doc: DocumentMut = text
            .parse()
            .map_err(|e| format!("設定ファイルの書式が正しくありません: {e}"))?;
        let get = |table: &str, key: &str| doc.get(table).and_then(|t| t.get(key));
        let wrong = |table: &str, key: &str, kind: &str| {
            format!("[{table}] の {key} は {kind}で指定してください")
        };
        let string = |table: &str, key: &str| match get(table, key) {
            None => Ok(String::new()),
            Some(v) => v
                .as_str()
                .map(str::to_owned)
                .ok_or(wrong(table, key, "文字列")),
        };
        let strings = |table: &str, key: &str| match get(table, key) {
            None => Ok(Vec::new()),
            Some(v) => v
                .as_array()
                .and_then(|a| {
                    a.iter()
                        .map(|v| v.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                })
                .ok_or(wrong(table, key, "文字列のリスト")),
        };
        let boolean = |table: &str, key: &str, default: bool| match get(table, key) {
            None => Ok(default),
            Some(v) => v
                .as_bool()
                .ok_or(wrong(table, key, "true・false のどちらか")),
        };
        let integer = |table: &str, key: &str| match get(table, key) {
            None => Ok(None),
            Some(v) => v.as_integer().map(Some).ok_or(wrong(table, key, "数値")),
        };
        let close = match get("gui", "close_on_finish") {
            None => CloseOnFinish::OnSuccess,
            Some(v) => {
                let text = v.as_str().unwrap_or_default();
                CloseOnFinish::ALL
                    .into_iter()
                    .find(|c| c.key() == text)
                    .ok_or(format!(
                        "[gui] の close_on_finish の値が正しくありません: {v}"
                    ))?
            }
        };
        let max_part =
            match integer("archive", "max_part_size_mb")? {
                Some(n) => Some(u64::try_from(n).map_err(|_| {
                    "[archive] の max_part_size_mb は 1 以上にしてください".to_owned()
                })?),
                None => None,
            };
        let level = integer("archive", "compression_level")?.unwrap_or(6);
        Ok(Self {
            sources: strings("source", "paths")?,
            destination: string("destination", "path")?,
            max_part_size_mb: max_part,
            compression_level: i32::try_from(level)
                .map_err(|_| "[archive] の compression_level が大きすぎます".to_owned())?,
            exclude_patterns: strings("exclude", "patterns")?,
            exclude_paths: strings("exclude", "paths")?,
            verify_after_copy: boolean("behavior", "verify_after_copy", true)?,
            delete_local_archive_after_copy: boolean(
                "behavior",
                "delete_local_archive_after_copy",
                true,
            )?,
            skip_unreadable_files: boolean("behavior", "skip_unreadable_files", false)?,
            check_for_updates: boolean("behavior", "check_for_updates", true)?,
            work_path: string("work", "path")?,
            log_path: string("log", "path")?,
            close_on_finish: close,
            doc,
        })
    }

    pub fn template() -> Self {
        Self::parse(TEMPLATE).expect("埋め込みの設定テンプレートが読めない")
    }

    /// 今の値を書いた設定ファイルの中身
    pub fn to_toml(&self) -> String {
        let mut doc = self.doc.clone();
        let text = |s: &str| (!s.is_empty()).then(|| Value::from(s));
        set(&mut doc, "source", "paths", Some(list(&self.sources)));
        set(
            &mut doc,
            "destination",
            "path",
            Some(Value::from(self.destination.as_str())),
        );
        set(
            &mut doc,
            "archive",
            "max_part_size_mb",
            self.max_part_size_mb.map(|n| Value::from(n as i64)),
        );
        set(
            &mut doc,
            "archive",
            "compression_level",
            Some(Value::from(i64::from(self.compression_level))),
        );
        set(
            &mut doc,
            "exclude",
            "patterns",
            Some(list(&self.exclude_patterns)),
        );
        set(
            &mut doc,
            "exclude",
            "paths",
            Some(list(&self.exclude_paths)),
        );
        set(
            &mut doc,
            "behavior",
            "verify_after_copy",
            Some(Value::from(self.verify_after_copy)),
        );
        set(
            &mut doc,
            "behavior",
            "delete_local_archive_after_copy",
            Some(Value::from(self.delete_local_archive_after_copy)),
        );
        set(
            &mut doc,
            "behavior",
            "skip_unreadable_files",
            Some(Value::from(self.skip_unreadable_files)),
        );
        set(
            &mut doc,
            "behavior",
            "check_for_updates",
            Some(Value::from(self.check_for_updates)),
        );
        set(&mut doc, "work", "path", text(&self.work_path));
        set(&mut doc, "log", "path", text(&self.log_path));
        set(
            &mut doc,
            "gui",
            "close_on_finish",
            Some(Value::from(self.close_on_finish.key())),
        );
        doc.to_string()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.to_toml())
    }

    /// 実行に使う形にする。相対パスは `base_dir`(設定ファイルのフォルダ)基準
    pub fn to_config(&self, base_dir: &Path) -> Result<Config> {
        Config::parse(&self.to_toml(), base_dir)
    }
}

/// 1行に1つずつ並べたリスト(空なら [])
fn list(items: &[String]) -> Value {
    let mut array: Array = items
        .iter()
        .map(|s| Value::from(s.as_str()).decorated("\n  ", ""))
        .collect();
    if !items.is_empty() {
        array.set_trailing("\n");
        array.set_trailing_comma(true);
    }
    Value::Array(array)
}

/// 値が変わったときだけ書き換える(引用符の種類など、書いたままの形を残すため)。None なら消す
fn set(doc: &mut DocumentMut, table: &str, key: &str, new: Option<Value>) {
    let old = doc
        .get(table)
        .and_then(|t| t.get(key))
        .and_then(Item::as_value);
    match (old, new) {
        (Some(old), Some(new)) if same(old, &new) => {}
        (None, None) => {}
        (_, Some(new)) => doc[table][key] = Item::Value(new),
        (Some(_), None) => {
            if let Some(t) = doc.get_mut(table).and_then(Item::as_table_like_mut) {
                t.remove(key);
            }
        }
    }
}

fn same(old: &Value, new: &Value) -> bool {
    match (old, new) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same(a, b))
        }
        _ => {
            old.type_name() == new.type_name()
                && old.as_str() == new.as_str()
                && old.as_integer() == new.as_integer()
                && old.as_bool() == new.as_bool()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn テンプレートは既定値で読める() {
        let s = Settings::template();
        assert!(s.sources.is_empty());
        assert_eq!(s.max_part_size_mb, None);
        assert_eq!(s.compression_level, 6);
        assert!(s.verify_after_copy && s.delete_local_archive_after_copy && s.check_for_updates);
        assert!(!s.skip_unreadable_files);
        assert_eq!(s.close_on_finish, CloseOnFinish::OnSuccess);
        // 値を変えなければ、そのまま書き戻す
        assert_eq!(s.to_toml(), TEMPLATE);
    }

    #[test]
    fn 値だけを書き換え_コメントと書いたままの形は残す() {
        let mut s = Settings::parse(
            "# 先頭のコメント\n[source]\npaths = ['C:\\data']\n\n[destination]\n# 保存先\npath = 'D:\\backups'\n",
        )
        .unwrap();
        s.sources.push("C:/dev".into());
        s.max_part_size_mb = Some(500);
        s.work_path = "work".into();
        let text = s.to_toml();
        assert!(text.contains("# 先頭のコメント"), "{text}");
        assert!(text.contains("# 保存先\npath = 'D:\\backups'"), "{text}");
        let again = Settings::parse(&text).unwrap();
        assert_eq!(
            again.sources,
            vec!["C:\\data".to_owned(), "C:/dev".to_owned()]
        );
        assert_eq!(again.max_part_size_mb, Some(500));
        assert_eq!(again.work_path, "work");

        // 空にした項目は消す
        let mut s = again;
        s.max_part_size_mb = None;
        s.work_path.clear();
        let text = s.to_toml();
        assert!(!text.contains("max_part_size_mb"), "{text}");
        assert!(!text.contains("[work]\npath"), "{text}");
    }

    #[test]
    fn 書いていない項目は既定値_型が違えば理由を返す() {
        let s = Settings::parse("[source]\npaths = []\n").unwrap();
        assert!(s.check_for_updates);
        assert_eq!(s.destination, "");
        assert_eq!(
            Settings::parse("[behavior]\nverify_after_copy = 1\n").unwrap_err(),
            "[behavior] の verify_after_copy は true・false のどちらかで指定してください"
        );
        assert!(Settings::parse("[gui]\nclose_on_finish = \"x\"\n")
            .unwrap_err()
            .contains("close_on_finish"));
        assert!(Settings::parse("壊れた = ")
            .unwrap_err()
            .starts_with("設定ファイルの書式が正しくありません"));
    }

    #[test]
    fn 実行用の設定に変換する() {
        let mut s = Settings::template();
        assert!(
            s.to_config(Path::new("C:/app")).is_err(),
            "バックアップ元が無い"
        );
        s.sources = vec!["data".into()];
        s.destination = "D:/b".into();
        let config = s.to_config(Path::new("C:/app")).unwrap();
        assert_eq!(config.source.paths, vec![Path::new("C:/app").join("data")]);
    }
}
