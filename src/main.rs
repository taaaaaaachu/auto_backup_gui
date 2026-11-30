#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use auto_backup_gui::{gui, icon};

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // --autorun:起動してすぐバックアップを始め、進捗だけを表示する(タスクスケジューラー用)
    let autorun = args.iter().any(|a| a == "--autorun");
    // --config <path>:既定(exe の隣の config.toml)以外の設定ファイルを使う
    let config_path = match args
        .iter()
        .position(|a| a == "--config")
        .and_then(|i| args.get(i + 1))
    {
        Some(path) => std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path)),
        None => {
            let exe = std::env::current_exe().expect("実行ファイルの場所が分からない");
            exe.parent()
                .expect("実行ファイルのフォルダが分からない")
                .join("config.toml")
        }
    };
    // 途中で終わったときは中止扱い
    let exit_code = Arc::new(AtomicI32::new(-1));

    let app = gui::App::new(config_path, autorun, exit_code.clone());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(gui::WINDOW_TITLE)
            .with_icon(egui::IconData {
                rgba: icon::icon_rgba(64),
                width: 64,
                height: 64,
            })
            .with_inner_size(if autorun {
                [760.0, 640.0]
            } else {
                [760.0, 760.0]
            })
            .with_min_inner_size([560.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        gui::WINDOW_TITLE,
        options,
        Box::new(|cc| {
            gui::setup_style(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )?;

    if autorun {
        std::process::exit(exit_code.load(Ordering::SeqCst));
    }
    Ok(())
}
