//! What a plan can't hold: the cooked bitmaps. In the webview these live in `scene/cache.ts`
//! (bitmaps, raster rects, write order), `scene/sources.ts` (which sources are missing) and
//! `scene/backgroundSource.ts` (the decoded background image); here they are one value the
//! caller fills and the renderer reads.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Level, RenderError};

/// Straight-alpha RGBA8, as a cook produces it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Bitmap, RenderError> {
        let want = width as usize * height as usize * 4;
        if width == 0 || height == 0 || rgba.len() != want {
            return Err(RenderError::Bitmap(format!(
                "{width} x {height} needs {want} bytes, got {}",
                rgba.len()
            )));
        }
        Ok(Bitmap {
            width,
            height,
            rgba,
        })
    }
}

/// Where a bitmap sits in its layer's own space, in document pixels (`RasterRect`,
/// `src/scene/rasterRect.ts`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A bitmap and what was known when it was written.
pub(crate) struct Entry {
    pub bitmap: Bitmap,
    /// The raster rect it was cooked over; `None` = the node's logical frame.
    pub rect: Option<Rect>,
    /// Out of date with respect to the node's params (`dirty[level]` in the scene).
    pub stale: bool,
    /// Identifies this write. Higher is newer (`cache.getSeq`), and a changed one tells the
    /// renderer to upload again.
    pub generation: u64,
}

/// A node's pick: which level won, and its entry.
pub(crate) struct Picked<'a> {
    pub level: Level,
    pub entry: &'a Entry,
}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
pub struct Layers {
    pub(crate) nodes: HashMap<String, HashMap<Level, Entry>>,
    pub(crate) missing: std::collections::HashSet<String>,
    pub(crate) background: Option<(Bitmap, u64)>,
}

impl Layers {
    pub fn new() -> Layers {
        Layers::default()
    }

    /// Stores `bitmap` as node `id`'s cook at `level`, replacing what was there. It is fresh
    /// (not stale) and the newest write. The GPU copy is replaced on the next composite.
    pub fn put(&mut self, id: &str, level: Level, bitmap: Bitmap, rect: Option<Rect>) {
        self.nodes.entry(id.to_string()).or_default().insert(
            level,
            Entry {
                bitmap,
                rect,
                stale: false,
                generation: next_generation(),
            },
        );
    }

    pub fn remove(&mut self, id: &str, level: Level) {
        if let Some(levels) = self.nodes.get_mut(id) {
            levels.remove(&level);
            if levels.is_empty() {
                self.nodes.remove(id);
            }
        }
    }

    /// Marks the cook at `level` out of date (or fresh again). Baked is never stale
    /// (`staleLookupFor`): it is only written by a lock.
    pub fn set_stale(&mut self, id: &str, level: Level, stale: bool) {
        if level == Level::Baked {
            return;
        }
        if let Some(e) = self.nodes.get_mut(id).and_then(|l| l.get_mut(&level)) {
            e.stale = stale;
        }
    }

    /// A pixel node whose source file couldn't be decoded draws the striped placeholder
    /// (`sources.isSourceMissing`).
    pub fn set_source_missing(&mut self, id: &str, missing: bool) {
        if missing {
            self.missing.insert(id.to_string());
        } else {
            self.missing.remove(id);
        }
    }

    /// The decoded image of an image background, at its own size (`backgroundSource`). Until
    /// it is set the background draws nothing, never stale content.
    pub fn set_background(&mut self, image: Option<Bitmap>) {
        self.background = image.map(|b| (b, next_generation()));
    }

    /// Whether a decoded background image is held.
    pub fn has_background(&self) -> bool {
        self.background.is_some()
    }

    /// The bitmap held for `id` at exactly `level`, and the rect it was cooked over: what a
    /// caller that wants the pixels themselves (the app's on-demand bitmap, story 6) reads, as
    /// the compositor reads them, with no fallback to another level.
    pub fn bitmap(&self, id: &str, level: Level) -> Option<(&Bitmap, Option<Rect>)> {
        self.nodes
            .get(id)
            .and_then(|l| l.get(&level))
            .map(|e| (&e.bitmap, e.rect))
    }

    pub fn has(&self, id: &str, level: Level) -> bool {
        self.nodes.get(id).is_some_and(|l| l.contains_key(&level))
    }

    pub fn is_source_missing(&self, id: &str) -> bool {
        self.missing.contains(id)
    }

    /// Whether the cook at `level` is marked out of date (`set_stale`). `false` for a level that
    /// isn't held.
    pub fn is_stale(&self, id: &str, level: Level) -> bool {
        self.nodes
            .get(id)
            .and_then(|l| l.get(&level))
            .is_some_and(|e| e.stale)
    }

    /// The nodes that hold at least one level, in no order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.nodes.keys().map(String::as_str)
    }

    /// The levels node `id` holds, best first.
    pub fn levels(&self, id: &str) -> Vec<Level> {
        let held = self.nodes.get(id);
        Level::BEST_FIRST
            .into_iter()
            .filter(|l| held.is_some_and(|h| h.contains_key(l)))
            .collect()
    }

    /// The level a composite at [`Renderer::composite_at`](crate::Renderer::composite_at) draws
    /// node `id` from: the best fresh one it holds (BAKED, else WORKING, else DRAFT), else the
    /// newest if all are stale. `None` when it holds nothing.
    pub fn best_level(&self, id: &str) -> Option<Level> {
        self.pick_best(id, Level::Baked).map(|p| p.level)
    }

    /// The nodes marked as having a missing source, in no order.
    pub fn missing_sources(&self) -> impl Iterator<Item = &str> {
        self.missing.iter().map(String::as_str)
    }

    /// `pickBestAvailable`: the requested level, else the next lower, down to draft, else
    /// nothing (the node draws nothing rather than blocking).
    ///
    /// Freshness beats resolution. Walk best to worst from `level` and take the first non-stale
    /// hit; when every candidate is stale (mid-scrub, the draft re-dirtied a tick after it
    /// cooked) take the most recently written one, since the highest resolution there is the
    /// pre-drag picture and would flicker the canvas back to it.
    pub(crate) fn pick_best(&self, id: &str, level: Level) -> Option<Picked<'_>> {
        let levels = self.nodes.get(id)?;
        let mut newest: Option<Picked<'_>> = None;
        for candidate in Level::BEST_FIRST.into_iter().skip(level.rank()) {
            let Some(entry) = levels.get(&candidate) else {
                continue;
            };
            if !entry.stale {
                return Some(Picked {
                    level: candidate,
                    entry,
                });
            }
            if newest
                .as_ref()
                .is_none_or(|n| entry.generation > n.entry.generation)
            {
                newest = Some(Picked {
                    level: candidate,
                    entry,
                });
            }
        }
        newest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmp(w: u32, h: u32) -> Bitmap {
        Bitmap::new(w, h, vec![0; (w * h * 4) as usize]).unwrap()
    }

    fn level_of(l: &Layers, id: &str, at: Level) -> Option<Level> {
        l.pick_best(id, at).map(|p| p.level)
    }

    #[test]
    fn a_held_bitmap_is_read_at_exactly_its_level_with_its_rect() {
        let mut l = Layers::new();
        let rect = Rect {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        l.put("a", Level::Working, bmp(2, 2), Some(rect));
        let (b, r) = l.bitmap("a", Level::Working).unwrap();
        assert_eq!((b.width, b.height, r), (2, 2, Some(rect)));
        // no cascade: a level that isn't held is not another level's bytes
        assert!(l.bitmap("a", Level::Draft).is_none());
        assert!(l.bitmap("nothing", Level::Working).is_none());
    }

    #[test]
    fn a_bitmap_must_match_its_size() {
        assert!(Bitmap::new(2, 2, vec![0; 15]).is_err());
        assert!(Bitmap::new(0, 2, vec![]).is_err());
        assert!(Bitmap::new(2, 2, vec![0; 16]).is_ok());
    }

    #[test]
    fn the_cascade_walks_down_from_the_requested_level_only() {
        let mut l = Layers::new();
        l.put("a", Level::Baked, bmp(2, 2), None);
        l.put("a", Level::Draft, bmp(1, 1), None);
        // working requested: no working, so draft; baked is never reached from below
        assert_eq!(level_of(&l, "a", Level::Working), Some(Level::Draft));
        assert_eq!(level_of(&l, "a", Level::Baked), Some(Level::Baked));
        assert_eq!(level_of(&l, "a", Level::Draft), Some(Level::Draft));
        assert_eq!(level_of(&l, "nothing", Level::Working), None);
        l.remove("a", Level::Draft);
        assert_eq!(level_of(&l, "a", Level::Working), None);
    }

    #[test]
    fn a_fresh_working_beats_a_newer_draft() {
        let mut l = Layers::new();
        l.put("a", Level::Working, bmp(2, 2), None);
        l.put("a", Level::Draft, bmp(1, 1), None);
        assert_eq!(level_of(&l, "a", Level::Working), Some(Level::Working));
    }

    #[test]
    fn a_stale_level_gives_way_to_a_fresh_lower_one() {
        let mut l = Layers::new();
        l.put("a", Level::Working, bmp(2, 2), None);
        l.put("a", Level::Draft, bmp(1, 1), None);
        l.set_stale("a", Level::Working, true);
        assert_eq!(level_of(&l, "a", Level::Working), Some(Level::Draft));
    }

    #[test]
    fn when_everything_is_stale_the_newest_write_wins() {
        let mut l = Layers::new();
        l.put("a", Level::Working, bmp(2, 2), None);
        l.put("a", Level::Draft, bmp(1, 1), None);
        l.set_stale("a", Level::Working, true);
        l.set_stale("a", Level::Draft, true);
        assert_eq!(level_of(&l, "a", Level::Working), Some(Level::Draft));
        // a newer working cook that is stale again outranks the older draft
        l.put("a", Level::Working, bmp(2, 2), None);
        l.set_stale("a", Level::Working, true);
        assert_eq!(level_of(&l, "a", Level::Working), Some(Level::Working));
    }

    #[test]
    fn baked_is_never_stale() {
        let mut l = Layers::new();
        l.put("a", Level::Baked, bmp(2, 2), None);
        l.put("a", Level::Working, bmp(1, 1), None);
        l.set_stale("a", Level::Baked, true);
        l.set_stale("a", Level::Working, true);
        assert_eq!(level_of(&l, "a", Level::Baked), Some(Level::Baked));
    }
}
