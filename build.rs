// exe にアイコンを埋め込む。アイコンは src/icon.rs のコードで描いて .ico にする
use std::path::PathBuf;

include!("src/icon.rs");

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.ico");
    std::fs::write(&ico, ico_bytes(&[16, 24, 32, 48, 64, 256])).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap());
    res.compile().unwrap();
}

/// 32bit の BMP を並べた .ico を作る
fn ico_bytes(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| bmp_entry(s)).collect();
    let mut out = Vec::new();
    out.extend(0u16.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // 種類:アイコン
    out.extend((sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&s, image) in sizes.iter().zip(&images) {
        let side = if s >= 256 { 0 } else { s as u8 }; // 256 は 0 と書く決まり
        out.extend([side, side, 0, 0]);
        out.extend(1u16.to_le_bytes()); // プレーン数
        out.extend(32u16.to_le_bytes()); // 1画素のビット数
        out.extend((image.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in images {
        out.extend(image);
    }
    out
}

fn bmp_entry(size: u32) -> Vec<u8> {
    let rgba = icon_rgba(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut out = Vec::new();
    // BITMAPINFOHEADER。高さは色と透過マスクの2枚分
    out.extend(40u32.to_le_bytes());
    out.extend((size as i32).to_le_bytes());
    out.extend((size as i32 * 2).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend((size * size * 4 + mask_row * size).to_le_bytes());
    out.extend([0u8; 16]);
    // 画素は下の行から、BGRA の順
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend([rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    // 透過は画素のアルファで決まるので、マスクはすべて 0
    out.extend(vec![0u8; (mask_row * size) as usize]);
    out
}
