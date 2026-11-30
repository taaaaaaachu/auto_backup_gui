use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use eframe::egui::{self, Color32, RichText};

use crate::anim::{self, Phase, Step, StepState, ACCENT, DANGER, SUCCESS, WARNING};
use crate::config;
use crate::progress::{format_size, Event, Level, Output};
use crate::settings::{CloseOnFinish, Settings, TEMPLATE};
use crate::{app, update};

pub const WINDOW_TITLE: &str = "auto_backup_gui";
const CLOSE_DELAY: Duration = Duration::from_secs(3);
/// 入力が止まってから、その場チェックを始めるまでの時間
const CHECK_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Backup,
    Restore,
}

pub struct App {
    config_path: PathBuf,
    /// 相対パスの基準(設定ファイルのフォルダ)
    base_dir: PathBuf,
    settings: Settings,
    /// 保存や読み込みの結果など、画面の下に出す一言
    status: String,
    autorun: bool,
    /// 処理の終了コード。--autorun のとき main がこの値で終了する
    exit_code: Arc<AtomicI32>,
    tab: Tab,
    restore_input: String,
    restore_output: String,
    run: Option<Run>,
    check: LiveCheck,
    update: UpdateCheck,
}

/// 進捗画面の状態
struct Run {
    restore: bool,
    rx: Option<Receiver<Msg>>,
    logs: Vec<(Level, String)>,
    /// (何番目か, 全部で何件か, パス)
    source: Option<(usize, usize, PathBuf)>,
    current: Option<Step>,
    done: u64,
    /// None のときは件数を数えている(バイト数が分からない)
    total: Option<u64>,
    started: Instant,
    step_started: Instant,
    /// 段階ごとにかかった時間(バックアップ元が複数あれば足し合わせる)
    step_times: Vec<(Step, Duration)>,
    /// (終了コード, 終わった時刻)
    result: Option<(i32, Instant)>,
    close_on_finish: CloseOnFinish,
    /// 処理中に閉じようとした
    close_blocked: bool,
    /// 結果を出したら開けるように(保存先・復元先)
    target: Option<PathBuf>,
    log_file: Option<PathBuf>,
}

enum Msg {
    Event(Event),
    Done(i32),
}

/// 入力中の設定でフォルダの有無と設定の誤りを確かめる。ネットワークのフォルダは遅いことがあるので別スレッドで行う
#[derive(Default)]
struct LiveCheck {
    edited: Option<(String, Instant)>,
    running: Option<(String, Receiver<Check>)>,
    result: Option<(String, Check)>,
}

#[derive(Clone)]
struct Check {
    /// バックアップ元ごとに、フォルダがあるか
    sources: Vec<bool>,
    destination_exists: bool,
    /// 実行できない設定の理由
    error: Option<String>,
}

/// 更新の確認・更新の結果(新しいバージョン、なければ None)
type UpdateResult = Result<Option<String>, String>;

/// 更新の確認と、更新そのもの。どちらも別スレッドで行う
#[derive(Default)]
struct UpdateCheck {
    running: Option<(bool, Receiver<UpdateResult>)>,
    /// 新しいバージョンが出ていればそのバージョン
    available: Option<String>,
    message: String,
}

impl App {
    pub fn new(config_path: PathBuf, autorun: bool, exit_code: Arc<AtomicI32>) -> Self {
        let base_dir = config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let loaded = config_path.exists().then(|| Settings::load(&config_path));
        let missing = loaded.is_none();
        let mut app = Self {
            config_path,
            base_dir,
            settings: Settings::template(),
            status: String::new(),
            autorun,
            exit_code,
            tab: Tab::Backup,
            restore_input: String::new(),
            restore_output: String::new(),
            run: None,
            check: LiveCheck::default(),
            update: UpdateCheck::default(),
        };
        match loaded {
            Some(Ok(settings)) => app.settings = settings,
            Some(Err(e)) => app.status = format!("設定ファイルを読み込めませんでした。初期値を表示しています(保存すると上書きします)。\n{e}"),
            None => app.status = "設定ファイルがありません。保存すると作成します。".into(),
        }
        if autorun {
            app.start_autorun(missing);
        }
        app
    }

    fn start_autorun(&mut self, missing: bool) {
        // 設定が使えないときは何もせずに失敗として終わる(画面は残して理由を見せる)
        if missing {
            let message = match std::fs::write(&self.config_path, TEMPLATE) {
                Ok(()) => format!("設定ファイルを作成しました。内容を確認してから、もう一度実行してください。\n{}", self.config_path.display()),
                Err(e) => format!("設定ファイルを作成できませんでした: {e}"),
            };
            self.run = Some(Run::failed(message));
        } else if !self.status.is_empty() {
            self.run = Some(Run::failed(self.status.clone()));
        } else {
            self.start_backup(None);
        }
    }

    fn start_backup(&mut self, ctx: Option<egui::Context>) {
        let config = match self.settings.to_config(&self.base_dir) {
            Ok(config) => config,
            Err(e) => {
                let message = format!("設定に問題があるため実行できません: {e:#}");
                if self.autorun {
                    self.run = Some(Run::failed(message));
                } else {
                    self.status = message;
                }
                return;
            }
        };
        let target = config.destination.path.clone();
        let log_path = config.log_path();
        self.spawn(false, target, log_path, ctx, move |out| {
            app::backup(&config, out)
        });
    }

    fn start_restore(&mut self, ctx: Option<egui::Context>) {
        if self.restore_input.trim().is_empty() || self.restore_output.trim().is_empty() {
            self.status = "復元するバックアップと復元先を選んでください".into();
            return;
        }
        let input = config::resolve(&self.base_dir, Path::new(self.restore_input.trim()));
        let output = config::resolve(&self.base_dir, Path::new(self.restore_output.trim()));
        // 作業フォルダとログは、バックアップの設定に問題があっても使えるように個別に決める
        let path_of = |s: &str| (!s.is_empty()).then(|| PathBuf::from(s));
        let work_dir =
            config::work_dir(&self.base_dir, path_of(&self.settings.work_path).as_deref());
        let log_path =
            config::log_path(&self.base_dir, path_of(&self.settings.log_path).as_deref());
        let target = output.clone();
        self.spawn(true, target, log_path, ctx, move |out| {
            app::restore(&work_dir, &input, &output, out).map(|()| 0)
        });
    }

    /// 別スレッドで処理を始め、進捗画面に切り替える。job は飛ばしたファイルの数を返す
    fn spawn(
        &mut self,
        restore: bool,
        target: PathBuf,
        log_path: PathBuf,
        ctx: Option<egui::Context>,
        job: impl FnOnce(&mut Output) -> anyhow::Result<usize> + Send + 'static,
    ) {
        let (tx, rx) = channel();
        let mut run = Run::new(restore, self.settings.close_on_finish);
        run.rx = Some(rx);
        run.target = Some(target);
        run.log_file = Some(log_path.clone());
        self.run = Some(run);
        std::thread::spawn(move || {
            let (events, repaint) = (tx.clone(), ctx.clone());
            let mut out = Output::new(move |event| {
                let _ = events.send(Msg::Event(event));
                if let Some(ctx) = &repaint {
                    ctx.request_repaint();
                }
            });
            let code = match out.open_log(&log_path).and_then(|()| job(&mut out)) {
                Ok(0) => 0,
                Ok(_) => 1,
                Err(e) => {
                    out.error(&format!("{e:#}"));
                    -1
                }
            };
            let _ = tx.send(Msg::Done(code));
            if let Some(ctx) = &ctx {
                ctx.request_repaint();
            }
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        if let Some(run) = &mut self.run {
            run.receive(&self.exit_code);
            // 途中で閉じると作業ファイルや VSS のスナップショットが残るので、終わるまで閉じさせない
            if run.result.is_none() && ui.ctx().input(|i| i.viewport().close_requested()) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                run.close_blocked = true;
            }
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.run.is_some() {
                self.progress_ui(ui);
            } else {
                self.settings_ui(ui);
            }
        });
    }

    // ---- 設定画面 ----

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        self.update.poll();
        ui.horizontal(|ui| {
            for (tab, label) in [(Tab::Backup, "バックアップ"), (Tab::Restore, "復元")] {
                ui.selectable_value(&mut self.tab, tab, RichText::new(label).size(20.0).strong());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.update_ui(ui)
            });
        });
        ui.add_space(6.0);

        // ボタンの行は下に固定し、残りを設定にあてる
        let check = self.check.poll(&self.settings, &self.base_dir, ui.ctx());
        egui::Panel::bottom("actions").show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match self.tab {
                        Tab::Backup => {
                            if ui.add(primary("▶ バックアップ")).clicked() && self.save() {
                                self.start_backup(Some(ui.ctx().clone()));
                            }
                            if ui
                                .add(egui::Button::new("保存").min_size(egui::vec2(72.0, 30.0)))
                                .clicked()
                            {
                                self.save();
                            }
                        }
                        Tab::Restore => {
                            if ui.add(primary("▶ 復元")).clicked() {
                                self.start_restore(Some(ui.ctx().clone()));
                            }
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&self.status).weak()).wrap());
                    });
                });
            });
            ui.add_space(4.0);
        });

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| match self.tab {
                Tab::Backup => self.backup_settings_ui(ui, check.as_ref()),
                Tab::Restore => self.restore_ui(ui),
            });
    }

    fn update_ui(&mut self, ui: &mut egui::Ui) {
        let busy = self.update.running.is_some();
        if let Some(version) = self.update.available.clone() {
            if ui
                .add_enabled(!busy, egui::Button::new(format!("{version} に更新する")))
                .clicked()
            {
                self.update.start(true);
            }
        } else if ui
            .add_enabled(!busy, egui::Button::new("更新を確認"))
            .clicked()
        {
            self.update.start(false);
        }
        if busy {
            ui.spinner();
        }
        ui.label(RichText::new(&self.update.message).weak());
        ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).weak());
    }

    fn backup_settings_ui(&mut self, ui: &mut egui::Ui, check: Option<&Check>) {
        let base_dir = self.base_dir.clone();
        let s = &mut self.settings;
        if let Some(Check {
            error: Some(error), ..
        }) = check
        {
            frame(ui).fill(DANGER.gamma_multiply(0.12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!("✖ このままでは実行できません: {error}")).color(DANGER),
                );
            });
            ui.add_space(8.0);
        }

        card(ui, "バックアップ元", |ui| {
            let mut remove = None;
            for (i, path) in s.sources.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    path_input(ui, path, &base_dir, 40.0);
                    if ui.button("✖").on_hover_text("リストから外す").clicked() {
                        remove = Some(i);
                    }
                });
                match check.map(|c| c.sources.get(i).copied().unwrap_or(false)) {
                    Some(true) => {}
                    Some(false) => note(ui, DANGER, "✖ フォルダがありません"),
                    None => checking(ui),
                }
            }
            if let Some(i) = remove {
                s.sources.remove(i);
            }
            if ui.button("＋ フォルダを追加…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    s.sources.push(dir.to_string_lossy().into_owned());
                }
            }
        });

        card(ui, "保存先", |ui| {
            ui.horizontal(|ui| path_input(ui, &mut s.destination, &base_dir, 0.0));
            match check {
                Some(c) if c.destination_exists => note(ui, SUCCESS, "✔ あります"),
                Some(_) => note(
                    ui,
                    ui.visuals().weak_text_color(),
                    "ℹ まだありません(実行するときに作ります)",
                ),
                None => checking(ui),
            }
            hint(ui, "相対パスは設定ファイルのフォルダが基準です");
        });

        card(ui, "圧縮・分割", |ui| {
            ui.horizontal(|ui| {
                let mut split = s.max_part_size_mb.is_some();
                if ui.checkbox(&mut split, "分割する").changed() {
                    s.max_part_size_mb = split.then_some(500);
                }
                if let Some(mb) = &mut s.max_part_size_mb {
                    ui.label("1つあたり最大");
                    ui.add(egui::DragValue::new(mb).range(1..=u64::MAX).suffix(" MB"));
                }
            });
            hint(
                ui,
                "FAT32 のドライブなど、ファイルサイズに上限がある保存先で使います",
            );
            ui.horizontal(|ui| {
                ui.label("圧縮レベル");
                ui.add(egui::Slider::new(&mut s.compression_level, 1..=22));
            });
            hint(ui, "大きいほど小さくなりますが、時間がかかります(既定は 6)");
        });

        card(ui, "除外", |ui| {
            ui.label("パターン(どのバックアップ元にも効く)");
            let mut remove = None;
            for (i, pattern) in s.exclude_patterns.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(pattern)
                            .desired_width(ui.available_width() - 40.0),
                    );
                    if ui.button("✖").on_hover_text("リストから外す").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.exclude_patterns.remove(i);
            }
            if ui.button("＋ パターンを追加").clicked() {
                s.exclude_patterns.push(String::new());
            }
            hint(
                ui,
                "バックアップ元からの相対パスで書きます。例: node_modules/**  .git/**  *.tmp",
            );
            ui.add_space(6.0);
            ui.label("特定のフォルダ・ファイル(中身ごと)");
            let mut remove = None;
            for (i, path) in s.exclude_paths.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    path_input(ui, path, &base_dir, 40.0);
                    if ui.button("✖").on_hover_text("リストから外す").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.exclude_paths.remove(i);
            }
            if ui.button("＋ フォルダを追加…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    s.exclude_paths.push(dir.to_string_lossy().into_owned());
                }
            }
            hint(ui, "バックアップ元のどれかの中にあるものを指定します");
        });

        card(ui, "動作", |ui| {
            ui.checkbox(
                &mut s.verify_after_copy,
                "コピーしたファイルを、サイズとチェックサムで確かめる",
            );
            ui.checkbox(
                &mut s.delete_local_archive_after_copy,
                "コピーに成功したら、作業フォルダの圧縮ファイルを消す",
            );
            ui.checkbox(
                &mut s.skip_unreadable_files,
                "読めないファイルがあっても飛ばして続ける",
            );
            ui.checkbox(
                &mut s.check_for_updates,
                "バックアップのたびに新しいバージョンを確かめ、ログに書く",
            );
            if is_elevated() {
                note(
                    ui,
                    SUCCESS,
                    "✔ 管理者として実行しています(使用中のファイルも読めます)",
                );
            } else {
                note(
                    ui,
                    WARNING,
                    "⚠ 管理者として実行していないため、他のアプリが開いているファイルは読めません",
                );
            }
        });

        card(ui, "作業フォルダ・ログ・自動実行", |ui| {
            field(ui, "作業フォルダ", |ui| {
                path_input(ui, &mut s.work_path, &base_dir, 0.0)
            });
            hint(
                ui,
                "空なら OS の一時フォルダを使います。圧縮したファイルを置けるだけの空きが必要です",
            );
            ui.add_space(6.0);
            field(ui, "ログファイル", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut s.log_path)
                        .hint_text(config::DEFAULT_LOG_FILE)
                        .desired_width(ui.available_width() - 150.0),
                );
                if ui.button("参照…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name(config::DEFAULT_LOG_FILE)
                        .add_filter("ログ", &["log", "txt"])
                        .save_file()
                    {
                        s.log_path = path.to_string_lossy().into_owned();
                    }
                }
                if ui.button("開く").clicked() {
                    let path = (!s.log_path.is_empty()).then(|| PathBuf::from(&s.log_path));
                    open_in_explorer(&config::log_path(&base_dir, path.as_deref()));
                }
            });
            hint(ui, "空なら設定ファイルと同じフォルダの auto_backup_gui.log");
            ui.add_space(6.0);
            field(ui, "--autorun の終了後", |ui| {
                egui::ComboBox::from_id_salt("close_on_finish")
                    .selected_text(s.close_on_finish.label())
                    .show_ui(ui, |ui| {
                        for c in CloseOnFinish::ALL {
                            ui.selectable_value(&mut s.close_on_finish, c, c.label());
                        }
                    });
            });
        });
    }

    fn restore_ui(&mut self, ui: &mut egui::Ui) {
        let base_dir = self.base_dir.clone();
        card(ui, "復元するバックアップ", |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.restore_input)
                        .desired_width(ui.available_width() - 70.0),
                );
                if ui.button("参照…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("バックアップ", &["toml", "zst"])
                        .add_filter("すべてのファイル", &["*"])
                        .pick_file()
                    {
                        self.restore_input = path.to_string_lossy().into_owned();
                    }
                }
            });
            hint(ui, "マニフェスト(.manifest.toml)・分割ファイルのどれか(.part001 など)・分割していない .tar.zst のどれでも選べます");
        });
        card(ui, "復元先", |ui| {
            ui.horizontal(|ui| path_input(ui, &mut self.restore_output, &base_dir, 0.0));
            hint(ui, "空のフォルダを指定してください。同じ名前のファイルが1つでもあれば、何も展開せずに中止します");
        });
    }

    fn save(&mut self) -> bool {
        match self.settings.save(&self.config_path) {
            Ok(()) => {
                self.status = format!("保存しました: {}", self.config_path.display());
                true
            }
            Err(e) => {
                self.status = format!("保存できませんでした: {e}");
                false
            }
        }
    }

    // ---- 進捗画面 ----

    fn progress_ui(&mut self, ui: &mut egui::Ui) {
        let Some(run) = &self.run else { return };
        let time = ui.input(|i| i.time) as f32;
        let mut back_to_settings = false;

        let (title, subtitle) = match run.result {
            None => (
                run.current
                    .map_or("準備中…".to_owned(), |s| format!("{}中…", s.label())),
                format!("経過 {}", format_duration(run.started.elapsed())),
            ),
            Some((code, finished)) => {
                let text = match (code, run.restore) {
                    (0, false) => "バックアップしました",
                    (0, true) => "復元しました",
                    (1, _) => "バックアップしました。読めないファイルを飛ばしました",
                    _ => "中止しました",
                };
                (
                    format!("{text}(終了コード {code})"),
                    format!("合計 {}", format_duration(finished - run.started)),
                )
            }
        };
        ui.horizontal(|ui| {
            let heading = RichText::new(title).size(22.0).strong();
            ui.label(match run.result {
                Some((code, _)) => heading.color(anim::result_color(code)),
                None => heading,
            });
            ui.label(RichText::new(subtitle).weak());
        });
        if let Some((index, count, path)) = &run.source {
            ui.label(
                RichText::new(format!("{} / {count} 件目: {}", index + 1, path.display())).weak(),
            );
        }
        ui.add_space(6.0);

        frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let phase = match (run.result, run.current) {
                (Some((code, finished)), _) => Phase::Finished {
                    code,
                    since: finished.elapsed().as_secs_f32(),
                },
                (None, Some(step)) => Phase::Running {
                    step,
                    step_since: run.step_started.elapsed().as_secs_f32(),
                },
                (None, None) => Phase::Preparing,
            };
            anim::draw_scene(ui, &phase, run.restore, time, 150.0);
            ui.add_space(4.0);
            anim::draw_stepper(ui, &run.step_views(), time);
            let target = run.overall_fraction();
            let shown = ui
                .ctx()
                .animate_value_with_time(egui::Id::new("overall"), target, 0.35);
            let text = match (run.result, run.current) {
                (None, Some(step)) => format!("{} {}", step.label(), run.amount_text()),
                _ => format!("{:.0}%", shown * 100.0),
            };
            ui.add(
                egui::ProgressBar::new(shown)
                    .text(RichText::new(text).color(Color32::WHITE))
                    .fill(run.current.map_or(ACCENT, Step::color))
                    .corner_radius(6.0),
            );
        });

        let animating = match run.result {
            None => true,
            Some((_, finished)) => finished.elapsed().as_secs_f32() < anim::RESULT_ANIMATION_SECS,
        };
        if animating {
            ui.ctx().request_repaint();
        }
        if run.close_blocked && run.result.is_none() {
            ui.label(
                RichText::new(
                    "処理が終わるまで閉じられません(途中で止めると作業ファイルが残るため)",
                )
                .color(WARNING),
            );
        }

        if let Some((code, finished)) = run.result {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (step, elapsed) in &run.step_times {
                    chip(
                        ui,
                        &format!("{} {}", step.label(), format_duration(*elapsed)),
                        step.color(),
                    );
                }
            });

            if self.autorun && run.close_on_finish.should_close(code) {
                let left = CLOSE_DELAY.saturating_sub(finished.elapsed());
                ui.label(
                    RichText::new(format!("{}秒後に閉じます", left.as_secs_f32().ceil())).weak(),
                );
                if left.is_zero() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                }
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(target) = &run.target {
                    if ui
                        .button(if run.restore {
                            "復元先を開く"
                        } else {
                            "保存先を開く"
                        })
                        .clicked()
                    {
                        open_in_explorer(target);
                    }
                }
                if let Some(log) = &run.log_file {
                    if ui.button("ログを開く").clicked() {
                        open_in_explorer(log);
                    }
                }
                if self.autorun {
                    if ui.button("閉じる").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                } else if ui.button("設定に戻る").clicked() {
                    back_to_settings = true;
                }
            });
        }

        ui.add_space(6.0);
        egui::CollapsingHeader::new("ログ")
            .default_open(true)
            .show(ui, |ui| {
                frame(ui).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("logs")
                        .auto_shrink(false)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for (level, line) in &run.logs {
                                let text = RichText::new(line).monospace().size(12.0);
                                ui.label(match level {
                                    Level::Info => text.weak(),
                                    Level::Warn => text.color(WARNING),
                                    Level::Error => text.color(DANGER),
                                });
                            }
                        });
                });
            });

        if back_to_settings {
            self.run = None;
        }
    }
}

impl Run {
    fn new(restore: bool, close_on_finish: CloseOnFinish) -> Self {
        let now = Instant::now();
        Self {
            restore,
            rx: None,
            logs: Vec::new(),
            source: None,
            current: None,
            done: 0,
            total: None,
            started: now,
            step_started: now,
            step_times: Vec::new(),
            result: None,
            close_on_finish,
            close_blocked: false,
            target: None,
            log_file: None,
        }
    }

    /// 処理を始める前に失敗したとき(設定ファイルが無い・読めない・設定に問題がある)
    fn failed(message: String) -> Self {
        // 理由を読めるように画面は残す
        let mut run = Self::new(false, CloseOnFinish::Never);
        run.logs = message
            .lines()
            .map(|l| (Level::Error, l.to_owned()))
            .collect();
        run.result = Some((-1, run.started));
        run
    }

    fn receive(&mut self, exit_code: &AtomicI32) {
        let Some(rx) = &self.rx else { return };
        let messages: Vec<Msg> = rx.try_iter().collect();
        for msg in messages {
            match msg {
                Msg::Event(Event::Log(level, message)) => {
                    let line = format!("{} {message}", Local::now().format("%H:%M:%S"));
                    self.logs.push((level, line));
                }
                Msg::Event(Event::Source { index, count, path }) => {
                    self.source = Some((index, count, path))
                }
                Msg::Event(Event::Start { label, total }) => {
                    // 分割の前に圧縮ファイル全体のチェックサムを取るので、圧縮の直後のチェックサムは分割に含める
                    let step = match Step::from_progress_label(&label) {
                        Some(Step::Verify) if self.current == Some(Step::Archive) => {
                            Some(Step::Split)
                        }
                        step => step,
                    };
                    if let Some(step) = step {
                        if self.current != Some(step) {
                            self.end_step();
                            self.current = Some(step);
                        }
                    }
                    (self.done, self.total) = (0, total);
                }
                Msg::Event(Event::Progress(done)) => self.done = done,
                Msg::Event(Event::Finish) => {}
                Msg::Done(code) => {
                    self.end_step();
                    exit_code.store(code, Ordering::SeqCst);
                    self.result = Some((code, Instant::now()));
                }
            }
        }
    }

    /// 今の段階にかかった時間を足し込み、次の段階の時刻を始める
    fn end_step(&mut self) {
        let now = Instant::now();
        if let Some(step) = self.current {
            let elapsed = now - self.step_started;
            match self.step_times.iter_mut().find(|(s, _)| *s == step) {
                Some((_, total)) => *total += elapsed,
                None => self.step_times.push((step, elapsed)),
            }
        }
        self.step_started = now;
    }

    fn steps(&self) -> &'static [Step] {
        if self.restore {
            &Step::RESTORE
        } else {
            &Step::BACKUP
        }
    }

    /// 今の段階の進み具合(0〜1)。件数しか分からないときは 0
    fn fraction(&self) -> f32 {
        match self.total {
            Some(total) if total > 0 => (self.done as f32 / total as f32).min(1.0),
            _ => 0.0,
        }
    }

    fn amount_text(&self) -> String {
        match self.total {
            Some(total) => format!("{} / {}", format_size(self.done), format_size(total)),
            None if self.done > 0 => format!("{} 件", self.done),
            None => String::new(),
        }
    }

    fn step_views(&self) -> Vec<(Step, StepState, String)> {
        let current = self
            .current
            .and_then(|c| self.steps().iter().position(|&s| s == c));
        self.steps()
            .iter()
            .enumerate()
            .map(|(i, &step)| {
                let time = || {
                    self.step_times
                        .iter()
                        .find(|(s, _)| *s == step)
                        .map(|(_, d)| format_duration(*d))
                        .unwrap_or_default()
                };
                let reached = current.is_some_and(|c| i < c);
                let here = current == Some(i);
                match self.result {
                    Some((code, _)) if code >= 0 => (step, StepState::Done, time()),
                    Some(_) if here => (step, StepState::Failed, String::new()),
                    None if here => (
                        step,
                        StepState::Active {
                            fraction: self.fraction(),
                        },
                        self.amount_text(),
                    ),
                    _ if reached => (step, StepState::Done, time()),
                    _ => (step, StepState::Waiting, String::new()),
                }
            })
            .collect()
    }

    /// 全体の進み具合。バックアップ元ごとに、準備を除いた段階を同じ重さで数える
    fn overall_fraction(&self) -> f32 {
        if matches!(self.result, Some((code, _)) if code >= 0) {
            return 1.0;
        }
        let per_run: Vec<Step> = self
            .steps()
            .iter()
            .copied()
            .filter(|&s| s != Step::Snapshot)
            .collect();
        let within = match self
            .current
            .and_then(|c| per_run.iter().position(|&s| s == c))
        {
            Some(pos) => (pos as f32 + self.fraction()) / per_run.len() as f32,
            None => 0.0,
        };
        let (index, count) = self
            .source
            .as_ref()
            .map_or((0, 1), |(i, n, _)| (*i, (*n).max(1)));
        ((index as f32 + within) / count as f32).min(1.0)
    }
}

impl LiveCheck {
    /// 入力が止まってしばらくしたら確かめる。今の入力に対する結果があればそれを返す
    fn poll(&mut self, settings: &Settings, base_dir: &Path, ctx: &egui::Context) -> Option<Check> {
        let key = settings.to_toml();
        if let Some((running_key, rx)) = &self.running {
            if let Ok(check) = rx.try_recv() {
                self.result = Some((running_key.clone(), check));
                self.running = None;
            }
        }
        let have_result = self.result.as_ref().is_some_and(|(k, _)| *k == key);
        let is_running = self.running.as_ref().is_some_and(|(k, _)| *k == key);
        if !have_result && !is_running {
            match &self.edited {
                Some((k, at)) if *k == key && at.elapsed() >= CHECK_DELAY => {
                    let (tx, rx) = channel();
                    let (settings, base_dir, ctx) =
                        (settings.clone(), base_dir.to_owned(), ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(check(&settings, &base_dir));
                        ctx.request_repaint();
                    });
                    self.running = Some((key.clone(), rx));
                }
                Some((k, _)) if *k == key => {}
                _ => self.edited = Some((key.clone(), Instant::now())),
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.result
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, c)| c.clone())
    }
}

fn check(settings: &Settings, base_dir: &Path) -> Check {
    let dir = |s: &str| !s.trim().is_empty() && config::resolve(base_dir, Path::new(s)).is_dir();
    Check {
        sources: settings.sources.iter().map(|s| dir(s)).collect(),
        destination_exists: dir(&settings.destination),
        error: settings.to_config(base_dir).err().map(|e| format!("{e:#}")),
    }
}

impl UpdateCheck {
    /// install が false なら新しいバージョンがあるか確かめるだけ、true なら更新する
    fn start(&mut self, install: bool) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = if install {
                update::run()
            } else {
                update::newer_version()
            };
            let _ = tx.send(result.map_err(|e| format!("{e:#}")));
        });
        self.running = Some((install, rx));
        self.message = if install {
            "更新しています…"
        } else {
            "確かめています…"
        }
        .into();
    }

    fn poll(&mut self) {
        let Some((install, rx)) = &self.running else {
            return;
        };
        let Ok(result) = rx.try_recv() else { return };
        self.message = match (install, result) {
            (false, Ok(Some(version))) => {
                self.available = Some(version.clone());
                format!("バージョン {version} が出ています")
            }
            (true, Ok(Some(version))) => {
                self.available = None;
                format!("{version} に更新しました。起動し直すと新しいバージョンになります")
            }
            (_, Ok(None)) => "最新です".into(),
            (_, Err(e)) => format!("できませんでした: {e}"),
        };
        self.running = None;
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(windows)]
fn is_elevated() -> bool {
    crate::vss::is_elevated()
}

#[cfg(not(windows))]
fn is_elevated() -> bool {
    false
}

/// 1秒未満はミリ秒、それ以上は「mm分ss秒」(1時間以上なら時間も)
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    if secs == 0 {
        return format!("{}ms", d.as_millis());
    }
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h:02}時間{m:02}分{s:02}秒")
    } else {
        format!("{m:02}分{s:02}秒")
    }
}

// ---- 部品 ----

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .min_size(egui::vec2(110.0, 30.0))
}

fn frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(10.0)
        .inner_margin(12.0)
}

fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(15.0).strong());
        ui.add_space(6.0);
        add(ui);
    });
    ui.add_space(8.0);
}

fn field(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 20.0], egui::Label::new(label));
        add(ui);
    });
}

/// フォルダのパスの入力欄と、[参照…](ダイアログで選ぶ)・[開く](エクスプローラーで開く)。reserve は右に残す幅
fn path_input(ui: &mut egui::Ui, value: &mut String, base_dir: &Path, reserve: f32) {
    ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width() - 150.0 - reserve));
    if ui.button("参照…").clicked() {
        let current = config::resolve(base_dir, Path::new(value.as_str()));
        let mut dialog = rfd::FileDialog::new();
        if current.is_dir() {
            dialog = dialog.set_directory(&current);
        }
        if let Some(dir) = dialog.pick_folder() {
            *value = dir.to_string_lossy().into_owned();
        }
    }
    if ui.button("開く").clicked() {
        open_in_explorer(&config::resolve(base_dir, Path::new(value.as_str())));
    }
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).weak()).wrap());
}

fn note(ui: &mut egui::Ui, color: Color32, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
}

fn checking(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new("確認中…").weak());
    });
}

fn chip(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.15))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).strong());
        });
}

/// エクスプローラーで開く(ファイルなら既定のアプリで開く)
fn open_in_explorer(path: &Path) {
    if path.exists() {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
}

const JAPANESE_FONT_CANDIDATES: &[&str] = &[
    "C:\\Windows\\Fonts\\meiryo.ttc",
    "C:\\Windows\\Fonts\\YuGothM.ttc",
    "C:\\Windows\\Fonts\\msgothic.ttc",
];

/// 日本語フォントと、余白・角丸を少し大きめにした見た目
pub fn setup_style(ctx: &egui::Context) {
    for path in JAPANESE_FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "japanese".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("japanese".to_owned());
            }
            ctx.set_fonts(fonts);
            break;
        }
    }
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.interact_size.y = 26.0;
        for w in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
        ] {
            w.corner_radius = 6.0.into();
        }
        style.visuals.selection.bg_fill = ACCENT;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;

    fn harness(app: App) -> Harness<'static, App> {
        Harness::builder()
            .with_size(egui::vec2(760.0, 900.0))
            .build_ui_state(|ui, app: &mut App| app.show(ui), app)
    }

    /// 条件を満たすまで(処理のスレッドを待ちながら)画面を進める。アニメーション中は再描画が止まらないので run は使えない
    fn step_until(h: &mut Harness<'_, App>, done: impl Fn(&App) -> bool) {
        for _ in 0..1000 {
            h.step();
            if done(h.state()) {
                h.run_steps(3);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("待っても条件を満たさない");
    }

    fn finished(app: &App) -> bool {
        app.run.as_ref().is_some_and(|r| r.result.is_some())
    }

    /// data フォルダに2つのファイルを置き、それをバックアップする設定のアプリ
    fn app_with_data(dir: &Path) -> App {
        std::fs::create_dir_all(dir.join("data").join("sub")).unwrap();
        std::fs::write(dir.join("data").join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("data").join("sub").join("b.txt"), "b").unwrap();
        let mut app = App::new(dir.join("config.toml"), false, Arc::new(AtomicI32::new(-1)));
        app.settings.sources = vec!["data".into()];
        app.settings.destination = "dest".into();
        app.settings.work_path = "work".into();
        app.settings.check_for_updates = false;
        app
    }

    fn manifest_in(dir: &Path) -> PathBuf {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().ends_with(".manifest.toml"))
            .unwrap()
    }

    #[test]
    fn バックアップすると保存してから処理し_結果を出す() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_with_data(dir.path());
        assert_eq!(
            app.status,
            "設定ファイルがありません。保存すると作成します。"
        );
        let mut h = harness(app);
        h.run_steps(3);

        h.get_by_label("▶ バックアップ").click();
        step_until(&mut h, finished);

        h.get_by_label_contains("バックアップしました(終了コード 0)");
        h.get_by_label_contains("圧縮 ");
        h.get_by_label("保存先を開く");
        h.get_by_label("ログを開く");
        assert_eq!(
            Settings::load(&dir.path().join("config.toml"))
                .unwrap()
                .sources,
            vec!["data".to_owned()]
        );
        assert!(
            std::fs::read_to_string(dir.path().join("auto_backup_gui.log"))
                .unwrap()
                .contains("backup finished")
        );
        manifest_in(&dir.path().join("dest"));
        assert_eq!(h.state().exit_code.load(Ordering::SeqCst), 0);

        h.get_by_label("設定に戻る").click();
        h.run_steps(3);
        h.get_by_label("保存");
    }

    #[test]
    fn 復元タブでバックアップを戻す() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_data(dir.path());
        let config = app.settings.to_config(dir.path()).unwrap();
        app::backup(&config, &mut Output::new(|_| {})).unwrap();
        app.restore_input = manifest_in(&dir.path().join("dest"))
            .to_string_lossy()
            .into_owned();
        app.restore_output = "restored".into();
        let mut h = harness(app);
        h.run_steps(3);

        h.get_by_label("復元").click();
        h.run_steps(3);
        h.get_by_label("▶ 復元").click();
        step_until(&mut h, finished);

        h.get_by_label_contains("復元しました(終了コード 0)");
        h.get_by_label("復元先を開く");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("restored").join("sub").join("b.txt")).unwrap(),
            "b"
        );
    }

    #[test]
    fn 読めないファイルを飛ばすと終了コード1() {
        // 管理者ならスナップショットから読めてしまうので確かめられない
        if is_elevated() {
            return;
        }
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_data(dir.path());
        app.settings.skip_unreadable_files = true;
        // 共有を許さずに開いておき、読めなくする
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.path().join("data").join("a.txt"))
            .unwrap();
        let mut h = harness(app);
        h.run_steps(3);

        h.get_by_label("▶ バックアップ").click();
        step_until(&mut h, finished);

        h.get_by_label_contains("読めないファイルを飛ばしました(終了コード 1)");
        assert_eq!(
            h.state()
                .run
                .as_ref()
                .unwrap()
                .step_times
                .iter()
                .map(|(s, _)| *s)
                .collect::<Vec<_>>(),
            Step::BACKUP
        );
        h.get_by_label_contains("skipped unreadable file");
        assert_eq!(h.state().exit_code.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn その場チェックで無いフォルダと設定の誤りを出す() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(
            dir.path().join("config.toml"),
            false,
            Arc::new(AtomicI32::new(-1)),
        );
        app.settings.sources = vec!["無いフォルダ".into()];
        app.settings.destination = "dest".into();
        app.settings.exclude_paths = vec!["C:/elsewhere".into()];
        let mut h = harness(app);

        step_until(&mut h, |app| app.check.result.is_some());

        h.get_by_label("✖ フォルダがありません");
        h.get_by_label("ℹ まだありません(実行するときに作ります)");
        h.get_by_label_contains("exclude.paths is not inside any source.paths");
    }

    #[test]
    fn autorunで設定ファイルが無ければ作って中止する() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut h = harness(App::new(path.clone(), true, Arc::new(AtomicI32::new(-1))));
        h.run_steps(3);

        h.get_by_label_contains("中止しました(終了コード -1)");
        h.get_by_label_contains("設定ファイルを作成しました");
        h.get_by_label("閉じる");
        assert_eq!(std::fs::read_to_string(path).unwrap(), TEMPLATE);
    }

    #[test]
    fn autorunで設定が壊れているか足りなければ理由を出して中止する() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "壊れた = ").unwrap();
        let mut h = harness(App::new(path.clone(), true, Arc::new(AtomicI32::new(-1))));
        h.run_steps(3);
        h.get_by_label_contains("中止しました(終了コード -1)");
        h.get_by_label_contains("設定ファイルを読み込めませんでした");

        std::fs::write(&path, TEMPLATE).unwrap();
        let mut h = harness(App::new(path, true, Arc::new(AtomicI32::new(-1))));
        h.run_steps(3);
        h.get_by_label_contains("設定に問題があるため実行できません");
    }

    #[test]
    fn 段階の表示と全体の進み具合() {
        let mut run = Run::new(false, CloseOnFinish::Never);
        let (tx, rx) = channel();
        run.rx = Some(rx);
        let send = |e| tx.send(Msg::Event(e)).unwrap();
        send(Event::Source {
            index: 1,
            count: 2,
            path: PathBuf::from("C:/b"),
        });
        send(Event::Start {
            label: "copy bytes".into(),
            total: Some(100),
        });
        send(Event::Progress(50));
        run.receive(&AtomicI32::new(-1));

        let states: Vec<_> = run.step_views().into_iter().map(|(_, s, _)| s).collect();
        assert_eq!(
            states,
            vec![
                StepState::Done,
                StepState::Done,
                StepState::Done,
                StepState::Active { fraction: 0.5 },
                StepState::Waiting
            ]
        );
        // 2件目の、4段階のうち 2.5 段階まで
        assert!((run.overall_fraction() - (1.0 + 2.5 / 4.0) / 2.0).abs() < 1e-5);
        assert_eq!(run.amount_text(), "50 B / 100 B");

        tx.send(Msg::Done(-1)).unwrap();
        run.receive(&AtomicI32::new(-1));
        assert_eq!(run.step_views()[3].1, StepState::Failed);
        assert!(run.step_times.iter().any(|(s, _)| *s == Step::Copy));
    }

    #[test]
    fn 時間の表示() {
        assert_eq!(format_duration(Duration::from_millis(250)), "250ms");
        assert_eq!(format_duration(Duration::from_secs(75)), "01分15秒");
        assert_eq!(format_duration(Duration::from_secs(3725)), "01時間02分05秒");
    }
}
