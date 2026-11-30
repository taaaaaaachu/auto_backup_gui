//! 進捗画面のアニメーション。すべて時刻から計算して描くので、状態は持たない

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2,
};

pub const ACCENT: Color32 = Color32::from_rgb(0x3b, 0x82, 0xf6);
pub const SUCCESS: Color32 = Color32::from_rgb(0x22, 0xa0, 0x5a);
pub const WARNING: Color32 = Color32::from_rgb(0xe6, 0x8a, 0x00);
pub const DANGER: Color32 = Color32::from_rgb(0xdc, 0x35, 0x45);
const SKY: Color32 = Color32::from_rgb(0x0e, 0xa5, 0xe9);
const ROSE: Color32 = Color32::from_rgb(0xf4, 0x3f, 0x5e);
const VIOLET: Color32 = Color32::from_rgb(0x8b, 0x5c, 0xf6);
const TEAL: Color32 = Color32::from_rgb(0x14, 0xb8, 0xa6);
const CONFETTI: [Color32; 5] = [ACCENT, SUCCESS, WARNING, ROSE, VIOLET];

/// 完了後のアニメーションが続く秒数(この間は再描画し続ける)
pub const RESULT_ANIMATION_SECS: f32 = 3.0;

/// 画面に出す段階。処理の側の進捗の名前(`ProgressReporter::start` の label)から決める
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Snapshot,
    Archive,
    Split,
    Copy,
    Verify,
    Check,
    Extract,
}

impl Step {
    pub const BACKUP: [Self; 5] = [
        Self::Snapshot,
        Self::Archive,
        Self::Split,
        Self::Copy,
        Self::Verify,
    ];
    pub const RESTORE: [Self; 2] = [Self::Check, Self::Extract];

    pub fn label(self) -> &'static str {
        match self {
            Self::Snapshot => "準備",
            Self::Archive => "圧縮",
            Self::Split => "分割",
            Self::Copy => "コピー",
            Self::Verify => "検証",
            Self::Check => "確認",
            Self::Extract => "展開",
        }
    }

    pub fn from_progress_label(label: &str) -> Option<Self> {
        Some(match label {
            "creating VSS snapshot" => Self::Snapshot,
            "scan entries" | "archive bytes" => Self::Archive,
            "split archive bytes" => Self::Split,
            "copy bytes" => Self::Copy,
            "checksum bytes" => Self::Verify,
            "combine bytes" | "check entries" => Self::Check,
            "restore bytes" => Self::Extract,
            _ => return None,
        })
    }

    pub fn color(self) -> Color32 {
        match self {
            Self::Snapshot => SKY,
            Self::Archive | Self::Extract => VIOLET,
            Self::Split => ROSE,
            Self::Copy => ACCENT,
            Self::Verify | Self::Check => TEAL,
        }
    }
}

/// 終了コードごとの色(0:成功、1:飛ばしたファイルあり、それ以外:中止)
pub fn result_color(code: i32) -> Color32 {
    match code {
        0 => SUCCESS,
        1 => WARNING,
        _ => DANGER,
    }
}

#[derive(Debug, PartialEq)]
pub enum Phase {
    Preparing,
    /// step_since はこの段階が始まってからの秒数
    Running {
        step: Step,
        step_since: f32,
    },
    /// since は終わってからの秒数
    Finished {
        code: i32,
        since: f32,
    },
}

/// 1回分の動きにかける秒数
const PERIOD: f32 = 1.6;

/// バックアップ元・zip の箱・保存先(復元では箱と復元先)で、今の段階に合わせた動きを描く
pub fn draw_scene(ui: &mut egui::Ui, phase: &Phase, restore: bool, time: f32, height: f32) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let fg = ui.visuals().text_color();

    let (step, step_since) = match phase {
        Phase::Finished { code, since } => {
            draw_result(&p, rect, *code, *since);
            return;
        }
        Phase::Preparing => (None, 0.0),
        Phase::Running { step, step_since } => (Some(*step), *step_since),
    };
    // 段階が変わったときに、その段階の小道具をふわっと出す
    let appear = ease_out_cubic((step_since / 0.4).min(1.0));
    let u = (time / PERIOD).fract();
    let bob = |offset: f32| vec2(0.0, (time * 2.2 + offset).sin() * 3.0);

    let y = rect.center().y + 10.0;
    let left = pos2(rect.left() + rect.width() * 0.17, y);
    let right = pos2(rect.right() - rect.width() * 0.17, y);
    let (archive_home, dst_label) = if restore {
        (pos2(rect.left() + rect.width() * 0.3, y), "復元先")
    } else {
        (pos2(rect.center().x, y), "保存先")
    };
    let archive = archive_home + bob(0.6);
    let label = |pos: Pos2, text: &str| {
        p.text(
            pos + vec2(0.0, 40.0),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(12.0),
            fg.gamma_multiply(0.7),
        );
    };
    let mut dst_bump = 0.0;
    let mut dst_lid = 0.0;

    // バックアップ元(バックアップのときだけ)
    if !restore {
        let active = matches!(step, None | Some(Step::Snapshot | Step::Archive));
        draw_folder(
            &p,
            left + bob(0.0),
            1.0,
            if active { ACCENT } else { muted(fg) },
            1.0,
            if step == Some(Step::Archive) {
                1.0
            } else {
                0.0
            },
        );
        label(left, "バックアップ元");
    }

    match step {
        // スナップショットを撮っている間は、バックアップ元から波紋が広がる
        None | Some(Step::Snapshot) => {
            let at = if restore { archive } else { left + bob(0.0) };
            for k in 0..2 {
                let t = (time * 0.7 + k as f32 * 0.5).fract();
                p.circle_stroke(
                    at,
                    26.0 + t * 46.0,
                    Stroke::new(2.0, SKY.gamma_multiply(1.0 - t)),
                );
            }
        }
        // 書類がバックアップ元から箱へ吸い込まれる
        Some(Step::Archive) => {
            let open = 0.75 + 0.25 * (time * 3.0).sin();
            draw_archive(&p, archive, 1.0, VIOLET, appear, open);
            let (from, to) = (left - vec2(0.0, 12.0), archive - vec2(0.0, 20.0));
            let ctrl = pos2((from.x + to.x) / 2.0, from.y - 70.0);
            for i in 0..5 {
                let t = (time * 0.6 + i as f32 / 5.0).fract();
                let pos = bezier(from, ctrl, to, ease_in_out(t));
                draw_document(
                    &p,
                    pos,
                    1.0 - 0.4 * t,
                    t * 2.0,
                    VIOLET.gamma_multiply(appear * (PI * t).sin()),
                );
            }
        }
        // 箱が小分けの箱に分かれる
        Some(Step::Split) => {
            let spread = ease_out_back(window_ramp(u, 0.0, 0.5)) * (1.0 - window_ramp(u, 0.8, 1.0));
            for i in [-1.0, 0.0, 1.0] {
                let pos = archive + vec2(i * 34.0 * spread, i.abs() * -8.0 * spread);
                draw_archive(&p, pos, 0.75 + 0.25 * (1.0 - spread), ROSE, appear, 0.0);
            }
        }
        // 箱が保存先へ弧を描いて飛ぶ
        Some(Step::Copy) => {
            let (from, to) = (archive - vec2(0.0, 22.0), right - vec2(0.0, 26.0));
            let ctrl = pos2((from.x + to.x) / 2.0, rect.top() - 6.0);
            draw_dashes(&p, from, ctrl, to, time, fg.gamma_multiply(0.25));
            draw_archive(&p, archive, 1.0, muted(fg), 1.0, 0.0);
            for i in 0..3 {
                let t = (u + i as f32 / 3.0).fract();
                let pos = bezier(from, ctrl, to, ease_in_out(t));
                draw_archive(&p, pos, 0.55, ACCENT, appear * (PI * t).sin(), 0.0);
                dst_bump = f32::max(dst_bump, window(t, 0.85, 1.0));
            }
            dst_lid = 1.0;
        }
        // 保存先の上を虫眼鏡がなぞる(フォルダより手前に出すため、フォルダを描いたあとに描く)
        Some(Step::Verify) => {}
        // 復元前に、箱の中身を虫眼鏡で確かめる
        Some(Step::Check) => {
            draw_archive(&p, archive, 1.0, TEAL, 1.0, 0.0);
            draw_magnifier(&p, archive, time, appear);
        }
        // zip の箱のファスナーが開き、書類が飛び出して復元先に入る
        Some(Step::Extract) => {
            let open = zipper_open(u);
            for k in 0..6 {
                let angle = k as f32 / 6.0 * TAU + time * 0.5;
                let size = ((time * 5.0 + k as f32 * 1.7).sin()).max(0.0) * 5.0 * appear;
                draw_sparkle(
                    &p,
                    archive + vec2(angle.cos() * 34.0, angle.sin() * 22.0),
                    size,
                    VIOLET,
                );
            }
            draw_archive(&p, archive, 1.0, VIOLET, appear, open);
            for i in 0..3 {
                let t = ((u - document_start(i)) / DOCUMENT_FLIGHT).clamp(0.0, 1.0);
                if t > 0.0 && t < 1.0 {
                    let side = i as f32 - 1.0;
                    let from = archive - vec2(0.0, 18.0);
                    let to = right + vec2(side * 12.0, -10.0);
                    let ctrl = pos2(
                        (from.x + to.x) / 2.0 + side * 18.0,
                        from.y - 60.0 - side * 10.0,
                    );
                    let pos = bezier(from, ctrl, to, ease_in_out(t));
                    draw_document(
                        &p,
                        pos,
                        0.9,
                        side * t * 2.0,
                        VIOLET.gamma_multiply(appear * (1.0 - window(t, 0.85, 1.0))),
                    );
                }
                dst_bump = f32::max(dst_bump, window(t, 0.9, 1.0));
            }
            dst_lid = 1.0;
        }
    }

    // 保存先(復元先)
    let dst_color = match step {
        Some(s @ (Step::Copy | Step::Verify | Step::Extract)) => s.color(),
        _ => muted(fg),
    };
    draw_folder(
        &p,
        right + bob(1.3),
        1.0 + 0.08 * dst_bump,
        dst_color,
        1.0,
        dst_lid,
    );
    label(right, dst_label);
    if step == Some(Step::Verify) {
        draw_magnifier(&p, right, time, appear);
    }
}

fn muted(fg: Color32) -> Color32 {
    // 半透明にすると重なりが透けるので、背景に馴染む不透明な灰色にする
    Color32::from_gray(((fg.r() as u16 + 160) / 2) as u8)
}

/// 流れる点線(2点を結ぶ弧)
fn draw_dashes(p: &Painter, from: Pos2, ctrl: Pos2, to: Pos2, time: f32, color: Color32) {
    let dashes = 28;
    for i in (0..dashes).step_by(2) {
        let t = (i as f32 + (time * 1.5).fract()) / dashes as f32;
        if t < 1.0 {
            let b = (t + 0.5 / dashes as f32).min(1.0);
            p.line_segment(
                [bezier(from, ctrl, to, t), bezier(from, ctrl, to, b)],
                Stroke::new(2.0, color),
            );
        }
    }
}

/// 結果のマーク(成功はチェック、飛ばしたファイルありは「!」、中止は×)を、ぽんと出して線を引くように描く
fn draw_result(p: &Painter, rect: Rect, code: i32, since: f32) {
    let color = result_color(code);
    // 中止のときは小さく揺らす
    let shake = if code < 0 {
        (since * 40.0).sin() * 6.0 * (1.0 - (since / 0.5).min(1.0))
    } else {
        0.0
    };
    let center = rect.center() + vec2(shake, 0.0);

    let halo = (since / 0.8).min(1.0);
    p.circle_stroke(
        center,
        34.0 + halo * 34.0,
        Stroke::new(3.0, color.gamma_multiply(1.0 - halo)),
    );
    let radius = 34.0 * ease_out_back((since / 0.45).min(1.0));
    p.circle_filled(center, radius, color);

    let progress = ease_out_cubic(((since - 0.2) / 0.5).clamp(0.0, 1.0));
    let stroke = Stroke::new(5.0, Color32::WHITE);
    let at = |x: f32, y: f32| center + vec2(x, y);
    match code {
        0 => {
            let points =
                partial_polyline(&[at(-14.0, 0.0), at(-4.0, 10.0), at(16.0, -12.0)], progress);
            p.add(Shape::line(points, stroke));
        }
        1 => {
            let points = partial_polyline(&[at(0.0, -16.0), at(0.0, 5.0)], progress);
            p.add(Shape::line(points, stroke));
            if progress >= 1.0 {
                p.circle_filled(at(0.0, 14.0), 3.0, Color32::WHITE);
            }
        }
        _ => {
            let first = partial_polyline(
                &[at(-12.0, -12.0), at(12.0, 12.0)],
                (progress * 2.0).min(1.0),
            );
            let second = partial_polyline(
                &[at(12.0, -12.0), at(-12.0, 12.0)],
                (progress * 2.0 - 1.0).max(0.0),
            );
            p.add(Shape::line(first, stroke));
            p.add(Shape::line(second, stroke));
        }
    }

    // 成功したら紙吹雪
    if code == 0 {
        for i in 0..48 {
            if let Some(offset) = confetti_offset(i, since) {
                let alpha = 1.0 - ((since - 1.6) / 0.8).clamp(0.0, 1.0);
                let angle = since * (4.0 + hash01(i + 300) * 6.0);
                let color = CONFETTI[i as usize % CONFETTI.len()].gamma_multiply(alpha);
                p.add(Shape::convex_polygon(
                    rotated_rect(center + offset, vec2(7.0, 3.5), angle),
                    color,
                    Stroke::NONE,
                ));
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum StepState {
    Waiting,
    Active { fraction: f32 },
    Done,
    Failed,
}

/// 段階を丸と線で並べる。今の段階は脈打ち、周りに進み具合の円弧を描く
pub fn draw_stepper(ui: &mut egui::Ui, steps: &[(Step, StepState, String)], time: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let fg = ui.visuals().text_color();
    let muted = fg.gamma_multiply(0.3);
    let n = steps.len() as f32;
    let center_of = |i: usize| {
        pos2(
            rect.left() + rect.width() * (i as f32 + 0.5) / n,
            rect.top() + 20.0,
        )
    };
    let r = 14.0;

    // 段階どうしを結ぶ線。終わった段階までは色を塗る
    for (i, (step, state, _)) in steps.iter().enumerate().take(steps.len().saturating_sub(1)) {
        let (a, b) = (
            center_of(i) + vec2(r + 6.0, 0.0),
            center_of(i + 1) - vec2(r + 6.0, 0.0),
        );
        p.line_segment([a, b], Stroke::new(3.0, muted));
        if *state == StepState::Done {
            p.line_segment([a, b], Stroke::new(3.0, step.color()));
        }
    }

    for (i, (step, state, caption)) in steps.iter().enumerate() {
        let c = center_of(i);
        let color = step.color();
        let stroke = Stroke::new(2.5, Color32::WHITE);
        match state {
            StepState::Waiting => {
                p.circle_stroke(c, r, Stroke::new(2.0, muted));
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    FontId::proportional(13.0),
                    muted,
                );
            }
            StepState::Active { fraction } => {
                let pulse = 0.5 + 0.5 * (time * 4.0).sin();
                p.circle_filled(
                    c,
                    r + 4.0 + pulse * 4.0,
                    color.gamma_multiply(0.18 * (1.0 - pulse) + 0.06),
                );
                p.circle_filled(c, r, ui.visuals().extreme_bg_color);
                p.circle_stroke(c, r, Stroke::new(2.0, color.gamma_multiply(0.35)));
                p.add(Shape::line(
                    arc(
                        c,
                        r,
                        -FRAC_PI_2,
                        -FRAC_PI_2 + TAU * fraction.clamp(0.0, 1.0),
                    ),
                    Stroke::new(3.0, color),
                ));
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    FontId::proportional(13.0),
                    color,
                );
            }
            StepState::Done => {
                p.circle_filled(c, r, color);
                p.add(Shape::line(
                    vec![
                        c + vec2(-6.0, 0.0),
                        c + vec2(-2.0, 4.5),
                        c + vec2(6.0, -5.0),
                    ],
                    stroke,
                ));
            }
            StepState::Failed => {
                p.circle_filled(c, r, DANGER);
                p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
                p.line_segment([c + vec2(5.0, -5.0), c + vec2(-5.0, 5.0)], stroke);
            }
        }
        p.text(
            c + vec2(0.0, r + 12.0),
            Align2::CENTER_CENTER,
            step.label(),
            FontId::proportional(13.0),
            fg,
        );
        p.text(
            c + vec2(0.0, r + 28.0),
            Align2::CENTER_CENTER,
            caption,
            FontId::proportional(11.0),
            fg.gamma_multiply(0.6),
        );
    }
}

/// フォルダ。背面とタブは同じ不透明の色でつなげて1つの形にし、前面のふたは少し明るくする。
/// alpha は最後にまとめて掛ける(部品ごとに半透明にすると重なりが透けて分かれて見えるため)
fn draw_folder(p: &Painter, center: Pos2, scale: f32, color: Color32, alpha: f32, lid_open: f32) {
    let (w, h) = (45.0 * scale, 30.0 * scale);
    let body = Rect::from_center_size(center, vec2(w, h));
    let back = color
        .lerp_to_gamma(Color32::BLACK, 0.18)
        .gamma_multiply(alpha);
    let front = color
        .lerp_to_gamma(Color32::WHITE, 0.12)
        .gamma_multiply(alpha);
    let r = (5.0 * scale) as u8;
    p.rect_filled(body, r, back);
    // タブは本体に食い込ませて、継ぎ目が出ないようにする
    let o = body.left_top();
    let tab = vec![
        o + vec2(0.0, -h * 0.2),
        o + vec2(w * 0.34, -h * 0.2),
        o + vec2(w * 0.46, h * 0.15),
        o + vec2(0.0, h * 0.15),
    ];
    p.add(Shape::convex_polygon(tab, back, Stroke::NONE));
    // ふた(開くと上辺が持ち上がって手前に傾く)
    let lift = lid_open * h * 0.4;
    let lid = vec![
        o + vec2(-lid_open * 4.0, h * 0.3 - lift),
        body.right_top() + vec2(lid_open * 4.0, h * 0.3 - lift * 0.5),
        body.right_bottom(),
        body.left_bottom(),
    ];
    p.add(Shape::convex_polygon(lid, front, Stroke::NONE));
}

/// zip の箱。真ん中にファスナーがあり、open で上から開く
fn draw_archive(p: &Painter, center: Pos2, scale: f32, color: Color32, alpha: f32, open: f32) {
    let s = scale;
    let rect = Rect::from_center_size(center, vec2(34.0, 38.0) * s);
    p.rect_filled(
        rect,
        (5.0 * s) as u8,
        color
            .lerp_to_gamma(Color32::BLACK, 0.1)
            .gamma_multiply(alpha),
    );
    // 開いた口(上ほど広い)
    if open > 0.0 {
        let gap = vec![
            rect.center_top() + vec2(-5.0 * open, 0.0) * s,
            rect.center_top() + vec2(5.0 * open, 0.0) * s,
            rect.center_top() + vec2(0.0, 26.0 * open) * s,
        ];
        p.add(Shape::convex_polygon(
            gap,
            Color32::from_gray(30).gamma_multiply(alpha),
            Stroke::NONE,
        ));
    }
    // ファスナーの歯
    let teeth = Stroke::new(1.5 * s, Color32::WHITE.gamma_multiply(0.8 * alpha));
    for k in 0..6 {
        let dy = 4.0 + k as f32 * 5.0;
        let spread = if dy < 26.0 * open {
            3.0 + 5.0 * open
        } else {
            0.0
        };
        let dir = if k % 2 == 0 { -1.0 } else { 1.0 };
        let y = rect.top() + dy * s;
        p.line_segment(
            [
                pos2(rect.center().x + dir * spread * s, y),
                pos2(rect.center().x + dir * (spread + 3.0) * s, y),
            ],
            teeth,
        );
    }
    // 引き手
    p.circle_filled(
        pos2(rect.center().x, rect.top() + (2.0 + 26.0 * open) * s),
        2.5 * s,
        Color32::WHITE.gamma_multiply(alpha),
    );
}

/// 虫眼鏡。target の周りを8の字になぞる
fn draw_magnifier(p: &Painter, target: Pos2, time: f32, alpha: f32) {
    let c = target + vec2((time * 1.6).sin() * 16.0, (time * 3.2).sin() * 6.0 - 4.0);
    let color = TEAL.gamma_multiply(alpha);
    p.circle_filled(c, 13.0, Color32::WHITE.gamma_multiply(0.35 * alpha));
    p.circle_stroke(c, 13.0, Stroke::new(3.5, color));
    p.line_segment(
        [c + vec2(9.5, 9.5), c + vec2(22.0, 22.0)],
        Stroke::new(5.0, color),
    );
}

fn draw_sparkle(p: &Painter, center: Pos2, size: f32, color: Color32) {
    if size <= 0.0 {
        return;
    }
    let stroke = Stroke::new(1.5, color);
    p.line_segment([center - vec2(size, 0.0), center + vec2(size, 0.0)], stroke);
    p.line_segment([center - vec2(0.0, size), center + vec2(0.0, size)], stroke);
}

fn draw_document(p: &Painter, center: Pos2, scale: f32, angle: f32, color: Color32) {
    let size = vec2(12.0, 15.0) * scale;
    p.add(Shape::convex_polygon(
        rotated_rect(center, size, angle),
        color,
        Stroke::NONE,
    ));
    // 文字の行
    let lines = Stroke::new(
        1.2 * scale,
        Color32::WHITE.gamma_multiply(color.a() as f32 / 255.0),
    );
    for k in 0..3 {
        let y = -3.5 + k as f32 * 3.5;
        let a = center + rotate(vec2(-3.5, y) * scale, angle);
        let b = center + rotate(vec2(3.5, y) * scale, angle);
        p.line_segment([a, b], lines);
    }
}

// ---- ここから下は描画に使う計算(テストする) ----

pub fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// 少し行き過ぎてから戻る(ぽんと出る動き)
pub fn ease_out_back(t: f32) -> f32 {
    let c = 1.70158;
    1.0 + (c + 1.0) * (t - 1.0).powi(3) + c * (t - 1.0).powi(2)
}

/// 展開の1回分(u は 0〜1)で、i 枚目の書類が箱から出始める時刻と、フォルダまで飛ぶのにかかる長さ
fn document_start(i: usize) -> f32 {
    0.2 + i as f32 * 0.1
}
const DOCUMENT_FLIGHT: f32 = 0.45;

/// 展開の1回分(u は 0〜1)での zip のファスナーの開き具合。
/// 開いてから書類が出始め、書類が出ている間は開いたまま、最後の書類が箱を出たら閉じる
fn zipper_open(u: f32) -> f32 {
    const OPENED: f32 = 0.15;
    const CLOSE_FROM: f32 = 0.55;
    const CLOSED: f32 = 0.7;
    if u < OPENED {
        ease_in_out(u / OPENED)
    } else if u < CLOSE_FROM {
        1.0
    } else if u < CLOSED {
        1.0 - ease_in_out((u - CLOSE_FROM) / (CLOSED - CLOSE_FROM))
    } else {
        0.0
    }
}

/// t が from から to へ進む間に 0→1→0 と山なりに変わる(ふたの開閉などに使う)。範囲の外は 0
fn window(t: f32, from: f32, to: f32) -> f32 {
    if t <= from || t >= to {
        0.0
    } else {
        (PI * (t - from) / (to - from)).sin()
    }
}

/// t が from から to へ進む間に 0→1 と変わる。前は 0、後は 1
fn window_ramp(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0.0, 1.0)
}

fn bezier(a: Pos2, ctrl: Pos2, b: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    pos2(
        u * u * a.x + 2.0 * u * t * ctrl.x + t * t * b.x,
        u * u * a.y + 2.0 * u * t * ctrl.y + t * t * b.y,
    )
}

/// 0 以上 1 未満の、i ごとに決まった値(乱数の代わり)
fn hash01(i: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// 紙吹雪の i 枚目の、中心からのずれ。上に打ち上がってから重力で落ちる。見えなくなったら None
fn confetti_offset(i: u32, since: f32) -> Option<Vec2> {
    if since > RESULT_ANIMATION_SECS {
        return None;
    }
    let angle = -FRAC_PI_2 + (hash01(i) - 0.5) * 2.4;
    let speed = 160.0 + hash01(i + 1000) * 200.0;
    let gravity = 420.0;
    Some(vec2(
        angle.cos() * speed * since,
        angle.sin() * speed * since + 0.5 * gravity * since * since,
    ))
}

/// 折れ線を先頭から progress(0〜1)の長さの分だけ返す
fn partial_polyline(points: &[Pos2], progress: f32) -> Vec<Pos2> {
    let total: f32 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut left = total * progress.clamp(0.0, 1.0);
    let mut out = vec![points[0]];
    for w in points.windows(2) {
        let len = w[0].distance(w[1]);
        if left >= len {
            out.push(w[1]);
            left -= len;
        } else {
            out.push(w[0] + (w[1] - w[0]) * (left / len));
            break;
        }
    }
    out
}

fn arc(center: Pos2, r: f32, from: f32, to: f32) -> Vec<Pos2> {
    let n = ((to - from).abs() / TAU * 48.0).ceil().max(1.0) as usize;
    (0..=n)
        .map(|k| {
            let a = from + (to - from) * k as f32 / n as f32;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect()
}

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}

fn rotated_rect(center: Pos2, size: Vec2, angle: f32) -> Vec<Pos2> {
    let h = size / 2.0;
    [
        vec2(-h.x, -h.y),
        vec2(h.x, -h.y),
        vec2(h.x, h.y),
        vec2(-h.x, h.y),
    ]
    .iter()
    .map(|&v| center + rotate(v, angle))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 進捗の名前から段階を決める() {
        assert_eq!(
            Step::from_progress_label("scan entries"),
            Some(Step::Archive)
        );
        assert_eq!(
            Step::from_progress_label("archive bytes"),
            Some(Step::Archive)
        );
        assert_eq!(
            Step::from_progress_label("checksum bytes"),
            Some(Step::Verify)
        );
        assert_eq!(
            Step::from_progress_label("restore bytes"),
            Some(Step::Extract)
        );
        assert_eq!(Step::from_progress_label("unknown"), None);
    }

    #[test]
    fn イージングは0から1へ() {
        for f in [ease_in_out, ease_out_cubic, ease_out_back] {
            assert!(f(0.0).abs() < 1e-5);
            assert!((f(1.0) - 1.0).abs() < 1e-5);
        }
        assert!(ease_out_back(0.7) > 1.0, "行き過ぎる");
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn 折れ線を途中まで() {
        let pts = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0)];
        assert_eq!(
            partial_polyline(&pts, 0.0),
            vec![pos2(0.0, 0.0), pos2(0.0, 0.0)]
        );
        assert_eq!(
            partial_polyline(&pts, 0.25),
            vec![pos2(0.0, 0.0), pos2(5.0, 0.0)]
        );
        assert_eq!(
            partial_polyline(&pts, 0.75),
            vec![pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 5.0)]
        );
        assert_eq!(partial_polyline(&pts, 1.0), pts.to_vec());
    }

    #[test]
    fn 乱数の代わりは決まった値で0以上1未満() {
        for i in 0..1000 {
            let v = hash01(i);
            assert!((0.0..1.0).contains(&v));
            assert_eq!(v, hash01(i));
        }
        assert_ne!(hash01(1), hash01(2));
    }

    #[test]
    fn 紙吹雪は打ち上がってから落ち_時間が過ぎたら消える() {
        let up = confetti_offset(0, 0.2).unwrap();
        assert!(up.y < 0.0, "最初は上へ");
        let later = confetti_offset(0, 2.5).unwrap();
        assert!(later.y > up.y, "あとで落ちる");
        assert!(confetti_offset(0, RESULT_ANIMATION_SECS + 0.1).is_none());
    }

    #[test]
    fn ファスナーは書類が出ている間は開いていて_出終わったら閉じる() {
        assert_eq!(zipper_open(0.0), 0.0);
        assert_eq!(zipper_open(document_start(0)), 1.0);
        assert_eq!(zipper_open(document_start(2) + DOCUMENT_FLIGHT * 0.3), 1.0);
        assert!(zipper_open(0.6) < 1.0 && zipper_open(0.6) > 0.0);
        assert_eq!(zipper_open(0.75), 0.0);
        assert!(document_start(2) + DOCUMENT_FLIGHT < 1.0);
    }

    #[test]
    fn 山なりの窓と傾き() {
        assert_eq!(window(0.1, 0.2, 0.6), 0.0);
        assert!((window(0.4, 0.2, 0.6) - 1.0).abs() < 1e-5);
        assert_eq!(window_ramp(0.1, 0.2, 0.6), 0.0);
        assert!((window_ramp(0.4, 0.2, 0.6) - 0.5).abs() < 1e-5);
        assert_eq!(window_ramp(0.9, 0.2, 0.6), 1.0);
    }

    #[test]
    fn ベジェ曲線と円弧の端() {
        let (a, c, b) = (pos2(0.0, 0.0), pos2(5.0, -10.0), pos2(10.0, 0.0));
        assert_eq!(bezier(a, c, b, 0.0), a);
        assert_eq!(bezier(a, c, b, 1.0), b);
        assert!(bezier(a, c, b, 0.5).y < 0.0);
        let pts = arc(pos2(0.0, 0.0), 10.0, 0.0, PI);
        assert!(pts[0].distance(pos2(10.0, 0.0)) < 1e-4);
        assert!(pts.last().unwrap().distance(pos2(-10.0, 0.0)) < 1e-4);
    }
}
