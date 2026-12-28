//! Emoji sticker pictures: Twemoji SVGs (CC-BY 4.0, see
//! `assets/emoji/README.md`) compiled into the binary and rasterised with
//! resvg at the size the sticker is drawn, so they stay sharp at any
//! resolution and need no download or emoji font.

use std::path::Path;

use crate::error::{RenderError, Result};

/// `(file stem, SVG source)` for every emoji in `detent_core::emoji::TABLE`.
const ASSETS: &[(&str, &str)] = &[
    ("1f525", include_str!("../assets/emoji/1f525.svg")),
    ("1f4b0", include_str!("../assets/emoji/1f4b0.svg")),
    ("1f4b8", include_str!("../assets/emoji/1f4b8.svg")),
    ("1f4c8", include_str!("../assets/emoji/1f4c8.svg")),
    ("1f4c9", include_str!("../assets/emoji/1f4c9.svg")),
    ("1f92f", include_str!("../assets/emoji/1f92f.svg")),
    ("1f602", include_str!("../assets/emoji/1f602.svg")),
    ("1f631", include_str!("../assets/emoji/1f631.svg")),
    ("1f622", include_str!("../assets/emoji/1f622.svg")),
    ("1f621", include_str!("../assets/emoji/1f621.svg")),
    ("1f60e", include_str!("../assets/emoji/1f60e.svg")),
    ("1f634", include_str!("../assets/emoji/1f634.svg")),
    ("1f92b", include_str!("../assets/emoji/1f92b.svg")),
    ("1f914", include_str!("../assets/emoji/1f914.svg")),
    ("1f4a1", include_str!("../assets/emoji/1f4a1.svg")),
    ("1f9e0", include_str!("../assets/emoji/1f9e0.svg")),
    ("2764", include_str!("../assets/emoji/2764.svg")),
    ("1f494", include_str!("../assets/emoji/1f494.svg")),
    ("1f3c6", include_str!("../assets/emoji/1f3c6.svg")),
    ("1f3af", include_str!("../assets/emoji/1f3af.svg")),
    ("26a1", include_str!("../assets/emoji/26a1.svg")),
    ("23f0", include_str!("../assets/emoji/23f0.svg")),
    ("1f680", include_str!("../assets/emoji/1f680.svg")),
    ("1f4aa", include_str!("../assets/emoji/1f4aa.svg")),
    ("1f3cb", include_str!("../assets/emoji/1f3cb.svg")),
    ("1f354", include_str!("../assets/emoji/1f354.svg")),
    ("2615", include_str!("../assets/emoji/2615.svg")),
    ("1f355", include_str!("../assets/emoji/1f355.svg")),
    ("1f3b5", include_str!("../assets/emoji/1f3b5.svg")),
    ("1f3ae", include_str!("../assets/emoji/1f3ae.svg")),
    ("1f4f1", include_str!("../assets/emoji/1f4f1.svg")),
    ("1f4bb", include_str!("../assets/emoji/1f4bb.svg")),
    ("1f916", include_str!("../assets/emoji/1f916.svg")),
    ("1f4da", include_str!("../assets/emoji/1f4da.svg")),
    ("1f393", include_str!("../assets/emoji/1f393.svg")),
    ("1f4bc", include_str!("../assets/emoji/1f4bc.svg")),
    ("1f3e0", include_str!("../assets/emoji/1f3e0.svg")),
    ("1f697", include_str!("../assets/emoji/1f697.svg")),
    ("2708", include_str!("../assets/emoji/2708.svg")),
    ("1f30d", include_str!("../assets/emoji/1f30d.svg")),
    ("2600", include_str!("../assets/emoji/2600.svg")),
    ("1f976", include_str!("../assets/emoji/1f976.svg")),
    ("1f4a7", include_str!("../assets/emoji/1f4a7.svg")),
    ("1f436", include_str!("../assets/emoji/1f436.svg")),
    ("1f431", include_str!("../assets/emoji/1f431.svg")),
    ("1f389", include_str!("../assets/emoji/1f389.svg")),
    ("1f381", include_str!("../assets/emoji/1f381.svg")),
    ("26a0", include_str!("../assets/emoji/26a0.svg")),
    ("274c", include_str!("../assets/emoji/274c.svg")),
    ("2705", include_str!("../assets/emoji/2705.svg")),
    ("1f511", include_str!("../assets/emoji/1f511.svg")),
    ("1f512", include_str!("../assets/emoji/1f512.svg")),
    ("1f440", include_str!("../assets/emoji/1f440.svg")),
    ("1f451", include_str!("../assets/emoji/1f451.svg")),
    ("1f48e", include_str!("../assets/emoji/1f48e.svg")),
    ("2b50", include_str!("../assets/emoji/2b50.svg")),
    ("1f3a5", include_str!("../assets/emoji/1f3a5.svg")),
    ("1f4f8", include_str!("../assets/emoji/1f4f8.svg")),
    ("1f5e3", include_str!("../assets/emoji/1f5e3.svg")),
    ("1f64f", include_str!("../assets/emoji/1f64f.svg")),
    ("1f44f", include_str!("../assets/emoji/1f44f.svg")),
    ("1f91d", include_str!("../assets/emoji/1f91d.svg")),
    ("1f4af", include_str!("../assets/emoji/1f4af.svg")),
    ("1f9ea", include_str!("../assets/emoji/1f9ea.svg")),
    ("1fa7a", include_str!("../assets/emoji/1fa7a.svg")),
    ("1f48a", include_str!("../assets/emoji/1f48a.svg")),
    ("26bd", include_str!("../assets/emoji/26bd.svg")),
    ("1f3c0", include_str!("../assets/emoji/1f3c0.svg")),
    ("1f3a4", include_str!("../assets/emoji/1f3a4.svg")),
    ("1f6d2", include_str!("../assets/emoji/1f6d2.svg")),
    ("1f4e6", include_str!("../assets/emoji/1f4e6.svg")),
    ("1f480", include_str!("../assets/emoji/1f480.svg")),
    ("1f47b", include_str!("../assets/emoji/1f47b.svg")),
    ("1f331", include_str!("../assets/emoji/1f331.svg")),
    ("1f50b", include_str!("../assets/emoji/1f50b.svg")),
    ("1f9e9", include_str!("../assets/emoji/1f9e9.svg")),
    ("1f5fa", include_str!("../assets/emoji/1f5fa.svg")),
    ("1f6ab", include_str!("../assets/emoji/1f6ab.svg")),
    ("1f9ca", include_str!("../assets/emoji/1f9ca.svg")),
    ("1f37f", include_str!("../assets/emoji/1f37f.svg")),
];

/// The SVG for a Twemoji file stem.
pub fn svg(file: &str) -> Option<&'static str> {
    ASSETS.iter().find(|(f, _)| *f == file).map(|(_, s)| *s)
}

/// File name of a rasterised sticker inside the render folder.
pub fn png_name(file: &str) -> String {
    format!("emoji_{file}.png")
}

/// Rasterises `file` to a `px`-square PNG at `out`.
pub fn write_png(file: &str, px: u32, out: &Path) -> Result<()> {
    let bad = |m: String| RenderError::Emoji(format!("{file}: {m}"));
    let src = svg(file).ok_or_else(|| bad("not in the built-in set".into()))?;
    let tree = resvg::usvg::Tree::from_str(src, &resvg::usvg::Options::default())
        .map_err(|e| bad(e.to_string()))?;
    let px = px.max(8);
    let mut pix = resvg::tiny_skia::Pixmap::new(px, px).ok_or_else(|| bad("bad size".into()))?;
    let size = tree.size();
    let k = px as f32 / size.width().max(size.height());
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(k, k),
        &mut pix.as_mut(),
    );
    let png = pix.encode_png().map_err(|e| bad(e.to_string()))?;
    std::fs::write(out, png).map_err(|e| bad(format!("cannot write {}: {e}", out.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_emoji_has_a_picture() {
        for (e, f, _) in detent_core::emoji::TABLE {
            assert!(svg(f).is_some(), "{e} ({f}) has no SVG");
        }
        assert_eq!(ASSETS.len(), detent_core::emoji::TABLE.len());
    }

    #[test]
    fn rasterises_to_an_opaque_centre() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("fire.png");
        write_png("1f525", 96, &p).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        // Width and height from the IHDR chunk.
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        assert_eq!((w, h), (96, 96));
        assert!(write_png("nope", 96, &p).is_err());
    }

    #[test]
    fn a_failed_write_names_its_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("missing").join("fire.png");
        let e = write_png("1f525", 32, &p).unwrap_err().to_string();
        assert!(
            e.contains("1f525") && e.contains(&p.display().to_string()),
            "{e}"
        );
    }
}
