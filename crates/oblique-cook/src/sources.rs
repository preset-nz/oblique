//! Decoded sources that last between cooks: a picture is decoded when a layer first asks for it,
//! its resized copies are kept, and a changed file is decoded again.
//!
//! A cook at DRAFT or WORKING needs the picture at a fraction of its size, so what is kept is the
//! copy at each size asked for (`resized`), always drawn from the full decode, never from another
//! copy: the bytes equal `oblique_image::resize` of the decode. The full-size picture (96 MB for
//! 24 MP) is kept only until a second size has been drawn from it, which is the DRAFT and then the
//! WORKING cook that follows an edit by 400 ms; then it goes. A BAKED cook (a lock, a rehydrate,
//! Create Depth Map) decodes it again: that is rare, and it must not keep 96 MB for it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use oblique_image::{decode, resize};
use oblique_model::Rgba8;

use crate::keys::SourceKey;
use crate::SourceFailure;

/// `pending://` path to the bytes of its file (a PNG). Create Depth Map in an Untitled document
/// keeps them in the webview until the first Save, and hands them over when it stores them.
pub type Pending = HashMap<String, Arc<Vec<u8>>>;

/// How many sizes are drawn from a full decode before it is let go.
const SIZES_BEFORE_DROP: usize = 2;

struct Slot {
    stamp: (u64, i128),
    full: Option<Arc<Rgba8>>,
    copies: HashMap<(u32, u32), Arc<Rgba8>>,
}

/// Decoded pictures by resolved path (or `pending://` name).
#[derive(Default)]
pub struct Sources {
    slots: HashMap<PathBuf, Slot>,
    decodes: usize,
    resizes: usize,
}

impl Sources {
    /// The picture at `w` x `h`: a kept copy, or drawn from the full decode (which is decoded
    /// first if it isn't held). A size equal to the picture's own is the decode itself.
    pub fn resized(
        &mut self,
        key: &SourceKey,
        pending: &Pending,
        w: u32,
        h: u32,
    ) -> Result<Arc<Rgba8>, SourceFailure> {
        let (path, stamp) = locate(key)?;
        self.fresh(&path, stamp);
        if let Some(copy) = self.slots.get(&path).and_then(|s| s.copies.get(&(w, h))) {
            return Ok(Arc::clone(copy));
        }
        let full = self.full_of(&path, stamp, key, pending)?;
        if (full.width, full.height) == (w.max(1), h.max(1)) {
            return Ok(full);
        }
        let copy = Arc::new(resize(&full, w, h));
        self.resizes += 1;
        let slot = self.slots.get_mut(&path).expect("full_of filled it");
        slot.copies.insert((w, h), Arc::clone(&copy));
        if slot.copies.len() >= SIZES_BEFORE_DROP {
            slot.full = None;
        }
        Ok(copy)
    }

    /// The picture at its own size: the held decode, or a new one (held only while previews are
    /// still to be drawn from it).
    pub fn full(
        &mut self,
        key: &SourceKey,
        pending: &Pending,
    ) -> Result<Arc<Rgba8>, SourceFailure> {
        let (path, stamp) = locate(key)?;
        self.fresh(&path, stamp);
        self.full_of(&path, stamp, key, pending)
    }

    /// Drops every picture no layer uses: called after each tick with the paths the scene's
    /// layers read.
    pub fn retain(&mut self, used: &HashSet<PathBuf>) {
        self.slots.retain(|path, _| used.contains(path));
    }

    /// Drops everything (a document was opened or made).
    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Drops the picture held under `path` (a `pending://` name whose bytes were replaced, say),
    /// so the next ask decodes again.
    pub fn forget(&mut self, path: &std::path::Path) {
        self.slots.remove(path);
    }

    /// How many pictures are held.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// How many files have been decoded since this was made: what the tests hold "decoded once"
    /// to.
    pub fn decodes(&self) -> usize {
        self.decodes
    }

    /// How many copies have been drawn at a smaller size.
    pub fn resizes(&self) -> usize {
        self.resizes
    }

    /// A slot whose stamp has moved is dropped: the file was overwritten, so it is decoded again.
    fn fresh(&mut self, path: &PathBuf, stamp: (u64, i128)) {
        if self.slots.get(path).is_some_and(|s| s.stamp != stamp) {
            self.slots.remove(path);
        }
    }

    /// The full decode: the held one, or a new one. A new one is held while the slot has fewer
    /// than [`SIZES_BEFORE_DROP`] copies, so the next preview size doesn't decode again.
    fn full_of(
        &mut self,
        path: &PathBuf,
        stamp: (u64, i128),
        key: &SourceKey,
        pending: &Pending,
    ) -> Result<Arc<Rgba8>, SourceFailure> {
        if let Some(full) = self.slots.get(path).and_then(|s| s.full.clone()) {
            return Ok(full);
        }
        let bytes = match key {
            SourceKey::Pending { path, .. } => pending
                .get(path)
                .map(|b| b.as_ref().clone())
                .ok_or(SourceFailure::NotFound)?,
            _ => std::fs::read(path).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    SourceFailure::NotFound
                } else {
                    SourceFailure::Unreadable(e.to_string())
                }
            })?,
        };
        let image = Arc::new(decode(&bytes).map_err(|e| SourceFailure::Decode(e.to_string()))?);
        self.decodes += 1;
        let slot = self.slots.entry(path.clone()).or_insert_with(|| Slot {
            stamp,
            full: None,
            copies: HashMap::new(),
        });
        if slot.copies.len() < SIZES_BEFORE_DROP {
            slot.full = Some(Arc::clone(&image));
        }
        Ok(image)
    }
}

/// The slot a key is held under, and its stamp. Only a picture or a `pending://` file is a
/// source a decode serves.
fn locate(key: &SourceKey) -> Result<(PathBuf, (u64, i128)), SourceFailure> {
    match key {
        SourceKey::Picture { path, stamp } => Ok((path.clone(), *stamp)),
        SourceKey::Pending { path, .. } => Ok((PathBuf::from(path), (0, 0))),
        other => Err(SourceFailure::Unreadable(format!(
            "{other:?} is not a picture"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufWriter;

    /// A folder of a test's own, gone when the test ends, also when it fails.
    struct Scratch(PathBuf);

    impl Scratch {
        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("oblique-sources-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn png_bytes(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let mut out = vec![];
        let mut enc = png::Encoder::new(BufWriter::new(&mut out), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let data: Vec<u8> = (0..w * h * 4)
            .map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed))
            .collect();
        enc.write_header().unwrap().write_image_data(&data).unwrap();
        out
    }

    fn picture(path: &std::path::Path) -> SourceKey {
        SourceKey::Picture {
            path: path.to_path_buf(),
            stamp: crate::keys::stamp_of(path),
        }
    }

    #[test]
    fn a_picture_is_decoded_once_for_every_size_it_is_asked_at() {
        let dir = scratch("once");
        let path = dir.join("a.png");
        std::fs::write(&path, png_bytes(64, 32, 1)).unwrap();
        let key = picture(&path);
        let none = Pending::new();
        let mut s = Sources::default();

        let draft = s.resized(&key, &none, 8, 4).unwrap();
        let working = s.resized(&key, &none, 32, 16).unwrap();
        assert_eq!((draft.width, draft.height), (8, 4));
        assert_eq!((working.width, working.height), (32, 16));
        assert_eq!(s.decodes(), 1);
        assert_eq!(s.resizes(), 2);

        // each size is drawn once: the second ask is the kept copy
        let again = s.resized(&key, &none, 8, 4).unwrap();
        assert!(Arc::ptr_eq(&draft, &again));
        assert_eq!((s.decodes(), s.resizes()), (1, 2));
        // and it is the picture oblique_image draws at that size
        let full = decode(&png_bytes(64, 32, 1)).unwrap();
        assert_eq!(draft.data, resize(&full, 8, 4).data);
        assert_eq!(working.data, resize(&full, 32, 16).data);
    }

    #[test]
    fn the_full_size_decode_is_dropped_once_both_preview_sizes_are_drawn() {
        let dir = scratch("drop");
        let path = dir.join("a.png");
        std::fs::write(&path, png_bytes(64, 32, 1)).unwrap();
        let key = picture(&path);
        let none = Pending::new();
        let mut s = Sources::default();
        s.resized(&key, &none, 8, 4).unwrap();
        assert!(
            s.slots[&path].full.is_some(),
            "one size so far: the second is due"
        );
        s.resized(&key, &none, 32, 16).unwrap();
        assert!(s.slots[&path].full.is_none());

        // a BAKED cook decodes it again, hands it on and doesn't keep it
        let baked = s.resized(&key, &none, 64, 32).unwrap();
        assert_eq!((baked.width, baked.height), (64, 32));
        assert_eq!(s.decodes(), 2);
        assert!(s.slots[&path].full.is_none());
        let full = s.full(&key, &none).unwrap();
        assert_eq!((full.width, full.height), (64, 32));
        assert_eq!(s.decodes(), 3);
    }

    #[test]
    fn a_changed_stamp_decodes_again_and_forgets_the_old_copies() {
        let dir = scratch("stamp");
        let path = dir.join("a.png");
        std::fs::write(&path, png_bytes(16, 16, 1)).unwrap();
        let none = Pending::new();
        let mut s = Sources::default();
        let before = s.resized(&picture(&path), &none, 4, 4).unwrap();

        // the file is overwritten in place with another picture
        std::fs::write(&path, png_bytes(24, 24, 9)).unwrap();
        let key = picture(&path);
        let after = s.resized(&key, &none, 4, 4).unwrap();
        assert_eq!(s.decodes(), 2);
        assert_ne!(before.data, after.data);
        // the same stamp again doesn't decode
        s.resized(&key, &none, 4, 4).unwrap();
        assert_eq!(s.decodes(), 2);
    }

    #[test]
    fn retain_drops_the_pictures_no_layer_uses() {
        let dir = scratch("retain");
        let none = Pending::new();
        let mut s = Sources::default();
        let paths: Vec<PathBuf> = ["a.png", "b.png"].iter().map(|n| dir.join(n)).collect();
        for p in &paths {
            std::fs::write(p, png_bytes(8, 8, 3)).unwrap();
            s.resized(&picture(p), &none, 2, 2).unwrap();
        }
        assert_eq!(s.len(), 2);
        s.retain(&HashSet::from([paths[0].clone()]));
        assert_eq!(s.len(), 1);
        s.resized(&picture(&paths[1]), &none, 2, 2).unwrap();
        assert_eq!(s.decodes(), 3, "b was let go, so it is decoded again");
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn a_pending_file_reads_from_its_bytes_and_is_not_found_until_they_arrive() {
        let key = SourceKey::Pending {
            path: "pending://depth/a.png".into(),
            version: 0,
        };
        let mut s = Sources::default();
        let mut pending = Pending::new();
        assert_eq!(
            s.resized(&key, &pending, 4, 4).unwrap_err(),
            SourceFailure::NotFound
        );
        pending.insert(
            "pending://depth/a.png".into(),
            Arc::new(png_bytes(16, 16, 2)),
        );
        let got = s.resized(&key, &pending, 4, 4).unwrap();
        assert_eq!((got.width, got.height), (4, 4));
        assert_eq!(s.decodes(), 1);
    }

    #[test]
    fn a_missing_a_cut_off_and_a_non_picture_source_each_fail_by_reason() {
        let dir = scratch("fail");
        let none = Pending::new();
        let mut s = Sources::default();
        assert_eq!(
            s.resized(&picture(&dir.join("gone.png")), &none, 4, 4)
                .unwrap_err(),
            SourceFailure::NotFound
        );
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a picture").unwrap();
        assert!(matches!(
            s.resized(&picture(&bad), &none, 4, 4).unwrap_err(),
            SourceFailure::Decode(_)
        ));
        assert!(matches!(
            s.resized(&SourceKey::Generator, &none, 4, 4).unwrap_err(),
            SourceFailure::Unreadable(_)
        ));
        assert!(s.is_empty(), "a failure keeps nothing");
    }
}
