// アプリのアイコン。角丸の緑の四角に、ぐるりと回る矢印(定期的なバックアップ)を描く。
// 画像ファイルを持たずにコードで描き、ウィンドウのアイコンに使う。
// build.rs からも include! して exe のアイコン(.ico)を作るので、このファイルは他のモジュールに依存させない。

/// size×size の RGBA(1画素4バイト、上の行から)
pub fn icon_rgba(size: u32) -> Vec<u8> {
    const TOP: [f32; 3] = [34.0, 197.0, 94.0];
    const BOTTOM: [f32; 3] = [21.0, 128.0, 61.0];
    let strokes = icon_strokes();
    let s = size as f32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (u, v) = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
            let background = coverage(rounded_box_distance(u - 0.5, v - 0.5, 0.46, 0.2) * s);
            let mark = strokes
                .iter()
                .map(|&(a, b)| coverage((segment_distance(u, v, a, b) - 0.05) * s))
                .fold(0.0, f32::max);
            for c in 0..3 {
                let base = TOP[c] + (BOTTOM[c] - TOP[c]) * v;
                rgba.push((base + (255.0 - base) * mark).round() as u8);
            }
            rgba.push((background * 255.0).round() as u8);
        }
    }
    rgba
}

/// 線分の一覧(座標は 0〜1)。円弧は細かい線分でつなぎ、終わりに矢じりを付ける
fn icon_strokes() -> Vec<((f32, f32), (f32, f32))> {
    let (cx, cy, r) = (0.5, 0.5, 0.25);
    let at = |deg: f32| {
        let a = deg.to_radians();
        (cx + r * a.cos(), cy + r * a.sin())
    };
    // 右上(-60°)から時計回りに 300° ぶん
    let (from, to) = (-60.0_f32, 240.0_f32);
    let n = 24;
    let mut strokes: Vec<_> = (0..n)
        .map(|k| {
            let t = |k: usize| from + (to - from) * k as f32 / n as f32;
            (at(t(k)), at(t(k + 1)))
        })
        .collect();
    // 矢じり(終点で円の接線方向を向く)
    let tip = at(to);
    let tangent = (
        (to + 90.0).to_radians().cos(),
        (to + 90.0).to_radians().sin(),
    );
    let normal = (to.to_radians().cos(), to.to_radians().sin());
    for side in [-1.0, 1.0] {
        let back = (
            tip.0 - tangent.0 * 0.13 + normal.0 * side * 0.1,
            tip.1 - tangent.1 * 0.13 + normal.1 * side * 0.1,
        );
        strokes.push((tip, back));
    }
    strokes
}

/// 画素単位の距離から、その画素がどれだけ図形に覆われているか(0〜1。縁はなめらかにする)
fn coverage(distance_px: f32) -> f32 {
    (0.5 - distance_px).clamp(0.0, 1.0)
}

/// 中心からのずれ (px, py) と、角丸四角(半分の幅 half、角の半径 r)の縁との距離。内側は負
fn rounded_box_distance(px: f32, py: f32, half: f32, r: f32) -> f32 {
    let qx = px.abs() - half + r;
    let qy = py.abs() - half + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// 点 (px, py) と線分 a-b の距離
fn segment_distance(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - a.0 - t * dx).hypot(py - a.1 - t * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 四隅は透明で_円弧の上は白く_中心は緑() {
        let size = 64;
        let px = icon_rgba(size);
        assert_eq!(px.len(), (size * size * 4) as usize);
        let at = |x: u32, y: u32| &px[((y * size + x) * 4) as usize..][..4];
        assert_eq!(at(0, 0)[3], 0, "角は透明");
        assert_eq!(at(32, 48), [255, 255, 255, 255], "円弧の下端は白");
        let green = at(32, 32);
        assert!(
            green[1] > green[0] && green[1] > green[2] && green[3] == 255,
            "中心は緑"
        );
    }
}
