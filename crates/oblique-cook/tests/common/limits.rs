//! What a composite may differ by from today's export, held in one place: the cook's parity test
//! (Epic 29 story 5a) and the render command's (story 8) are held to the same numbers. Included by
//! both (`#[path]`), so nothing here may use `super`.
#![allow(dead_code)]

use oblique_model::Level;

/// What a layer or a composite may differ by from today's: the mean channel difference (out of
/// 255) and the share of pixels with a channel off by more than 16. Both on premultiplied channels:
/// the webview's canvas holds no colour where a pixel has no alpha (`getImageData` gives 0, 0, 0)
/// and the sidecar does (an inverted transparent pixel is white), which is not a difference anyone
/// can see.
#[derive(Clone, Copy)]
pub struct Limit {
    pub mean: f64,
    pub over16: f64,
}

pub const fn lim(mean: f64, over16: f64) -> Limit {
    Limit { mean, over16 }
}

/// The composite's limits: the layers' residue, then the render crate's own against today's
/// compositor (`oblique-render`'s parity test: by the byte on the window fixtures, mean 0.5 and 1%
/// on `render-parity`'s striped placeholder and rotated edges).
pub fn composite_limit(name: &str, level: Level) -> Limit {
    match (name, level) {
        ("image-parity", _) => lim(0.5, 0.008),
        ("raster-parity", Level::Baked) => lim(0.3, 0.005),
        ("render-parity", Level::Baked) => lim(0.3, 0.003),
        ("render-parity", _) => lim(0.8, 0.012),
        ("layers-left", Level::Working) => lim(0.1, 0.002),
        (_, Level::Baked) => lim(0.05, 0.0005),
        ("text-overflow", _) => lim(0.05, 0.0005),
        (_, _) => lim(0.5, 0.001),
    }
}
