//! ビルドした exe を一時フォルダに置き、別のカレントディレクトリから --autorun で起動する。
//! 進捗画面が一瞬開いて、close_on_finish = "always" で自分から閉じることまで確かめる。

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const TEMPLATE: &str = include_str!("../config.example.toml");

/// root/app に exe を、config_dir に設定を置く。バックアップ元は root/data、保存先は root/dest
fn setup(root: &Path, config_dir: &Path) {
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_auto_backup_gui"),
        app.join("auto_backup_gui.exe"),
    )
    .unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data").join("a.txt"), "hello").unwrap();
    let data = root.join("data").to_string_lossy().into_owned();
    let dest = root.join("dest").to_string_lossy().into_owned();
    let config = TEMPLATE
        .replace(
            "paths = []\n\n[destination]",
            &format!("paths = ['{data}']\n\n[destination]"),
        )
        .replace("path = \"\"", &format!("path = '{dest}'"))
        .replace("# path = \"C:/tmp/auto_backup_gui\"", "path = 'work'")
        .replace("check_for_updates = true", "check_for_updates = false")
        .replace(
            r#"close_on_finish = "on_success""#,
            r#"close_on_finish = "always""#,
        );
    fs::create_dir_all(config_dir).unwrap();
    fs::write(config_dir.join("config.toml"), config).unwrap();
}

/// GitHub Actions の Windows ランナーには OpenGL 2.0 が無く、ウィンドウを開けないので CI では飛ばす
fn skip_on_ci() -> bool {
    std::env::var_os("CI").is_some()
}

fn run(root: &Path, args: &[&str]) -> i32 {
    let cwd = root.join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    let mut child = Command::new(root.join("app").join("auto_backup_gui.exe"))
        .arg("--autorun")
        .args(args)
        .current_dir(&cwd)
        .spawn()
        .unwrap();
    let start = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code().unwrap();
        }
        if start.elapsed() > Duration::from_secs(60) {
            child.kill().unwrap();
            panic!("auto_backup_gui が閉じない");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(
        fs::read_dir(&cwd).unwrap().count(),
        0,
        "カレントディレクトリに何か作った"
    );
    code
}

fn has_manifest(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".manifest.toml"))
    })
}

#[test]
fn 実行ファイルの隣の設定でバックアップし_ログを隣に書いて閉じる() {
    if skip_on_ci() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    setup(root.path(), &app);

    assert_eq!(run(root.path(), &[]), 0);

    assert!(has_manifest(&root.path().join("dest")));
    let log = fs::read_to_string(app.join("auto_backup_gui.log")).unwrap();
    assert!(log.contains("backup finished"), "{log}");
    // 作業フォルダは設定ファイルの隣に作り、終わったら片付ける
    assert!(!app.join("work").exists());
}

#[test]
fn configで別の設定ファイルを使う() {
    if skip_on_ci() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let other = root.path().join("other");
    setup(root.path(), &other);
    let config = other.join("config.toml").to_string_lossy().into_owned();

    assert_eq!(run(root.path(), &["--config", &config]), 0);

    assert!(has_manifest(&root.path().join("dest")));
    assert!(fs::read_to_string(other.join("auto_backup_gui.log"))
        .unwrap()
        .contains("backup finished"));
}

#[test]
fn バックアップ元が無ければ中止の終了コードで閉じる() {
    if skip_on_ci() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    setup(root.path(), &app);
    fs::remove_dir_all(root.path().join("data")).unwrap();

    assert_eq!(run(root.path(), &[]), -1);
    assert!(fs::read_to_string(app.join("auto_backup_gui.log"))
        .unwrap()
        .contains("source path is not a directory"));
}
