//! The prefix cache: a port of `src/scene/prefixStore.ts` and the pure helpers of
//! `src/cook/prefixCache.ts` (design/prefix-caching.md).
//!
//! Dragging a slider on the top modifier of a long stack changes nothing below it, so what the
//! stack below made is kept and the cook starts from it. Per layer and level (DRAFT, WORKING
//! and BAKED, so the settle pass after an edit to the top modifier reruns only that modifier at
//! full size) there is one [`PrefixEntry`] and the last cooked step list, which only tells where
//! an edit is happening. At most [`PREFIX_NODE_CAP`] layers hold state, least recently used out
//! first: scrubbing is one layer at a time, and two cover flipping between a pair.
//!
//! Memory: a layer's entries are each a picture-sized RGBA8 at their level, so the BAKED one is
//! one extra full-size picture per capped layer (96 MB for a 24 MP layer; two layers at the
//! cap). The one-shot cooks (`Cooker::cook_scene`, `Cooker::cook_full`) keep no prefix at any
//! level (`Run::keep_prefix`), so Lock & Bake, rehydrating a locked layer and the headless render
//! hold nothing here.
//!
//! Nothing here decides validity. An entry is only reused when its source, size and steps match
//! the cook's key (`Cooker::cook_layer`); this module holds, bounds and clears.

use oblique_model::Level;

use crate::keys::{SourceKey, StepKey};

/// Global cap on layers holding prefix state.
pub const PREFIX_NODE_CAP: usize = 2;

/// The bytes a layer's source had after `steps` were applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefixEntry {
    pub source: SourceKey,
    /// The cook's target size: it also captures the level factor and the source or page size.
    pub size: (u32, u32),
    /// The steps (a generator, then enabled modifiers) the bytes have had applied.
    pub steps: Vec<StepKey>,
    /// RGBA8, `size.0 * size.1 * 4`. Owned by the cache: copy before handing on.
    pub bytes: Vec<u8>,
}

#[derive(Default)]
struct Slot {
    entries: [Option<PrefixEntry>; 3],
    /// The last successfully cooked full step list per level: no bytes, used only to infer the
    /// edit point.
    last: [Option<Vec<StepKey>>; 3],
}

/// Each level keeps a prefix of its own: they are different sizes, with different scaled params.
fn index(level: Level) -> Option<usize> {
    match level {
        Level::Draft => Some(0),
        Level::Working => Some(1),
        Level::Baked => Some(2),
    }
}

/// Layer to its state; the order is recency, first is the least recently used.
#[derive(Default)]
pub struct Prefix {
    slots: Vec<(String, Slot)>,
}

impl Prefix {
    /// Moves a slot to most-recent, making it first if there is none, and evicts the least
    /// recent beyond the cap.
    fn claim(&mut self, layer: &str) -> &mut Slot {
        let at = self.slots.iter().position(|(l, _)| l == layer);
        let slot = match at {
            Some(i) => self.slots.remove(i).1,
            None => Slot::default(),
        };
        self.slots.push((layer.to_string(), slot));
        while self.slots.len() > PREFIX_NODE_CAP {
            self.slots.remove(0);
        }
        &mut self.slots.last_mut().expect("just pushed").1
    }

    /// The stored entry for a layer and level, if any. A hit counts as use for recency; a layer
    /// with nothing held doesn't claim a slot.
    pub fn get(&mut self, layer: &str, level: Level) -> Option<&PrefixEntry> {
        let i = index(level)?;
        let at = self.slots.iter().position(|(l, _)| l == layer)?;
        let pair = self.slots.remove(at);
        self.slots.push(pair);
        self.slots.last()?.1.entries[i].as_ref()
    }

    /// Stores (replaces) the entry for a layer and level; the layer becomes most-recent.
    pub fn set(&mut self, layer: &str, level: Level, entry: PrefixEntry) {
        if let Some(i) = index(level) {
            self.claim(layer).entries[i] = Some(entry);
        }
    }

    /// The last cooked step list for a layer and level. Does not count as use.
    pub fn last_stack(&self, layer: &str, level: Level) -> Option<&[StepKey]> {
        let i = index(level)?;
        let (_, slot) = self.slots.iter().find(|(l, _)| l == layer)?;
        slot.last[i].as_deref()
    }

    pub fn set_last_stack(&mut self, layer: &str, level: Level, steps: Vec<StepKey>) {
        if let Some(i) = index(level) {
            self.claim(layer).last[i] = Some(steps);
        }
    }

    /// Drops everything held for a layer (it was deleted).
    pub fn clear_layer(&mut self, layer: &str) {
        self.slots.retain(|(l, _)| l != layer);
    }

    /// Drops everything (a document was opened or made).
    pub fn clear_all(&mut self) {
        self.slots.clear();
    }

    /// Layers currently holding state, least recent first.
    pub fn held(&self) -> Vec<&str> {
        self.slots.iter().map(|(l, _)| l.as_str()).collect()
    }
}

/// `a` is a prefix of (or equal to) `b`. The empty list is a prefix of everything.
pub fn is_prefix(a: &[StepKey], b: &[StepKey]) -> bool {
    a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// Index of the first element where `a` and `b` differ; when one is a prefix of the other, the
/// shorter length (the first index only one side has). Equal lists return that common length.
pub fn first_diff(a: &[StepKey], b: &[StepKey]) -> usize {
    a.iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.len().min(b.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> StepKey {
        StepKey(s.to_string())
    }

    fn ks(s: &[&str]) -> Vec<StepKey> {
        s.iter().map(|s| k(s)).collect()
    }

    fn entry(tag: &str) -> PrefixEntry {
        PrefixEntry {
            source: SourceKey::Vector { json: tag.into() },
            size: (1, 1),
            steps: vec![k(tag)],
            bytes: vec![0; 4],
        }
    }

    // ---- isPrefix, firstDiff and sameDescriptors

    #[test]
    fn is_prefix_accepts_equal_lists_proper_prefixes_and_the_empty_list() {
        assert!(is_prefix(&ks(&["a", "b"]), &ks(&["a", "b"])));
        assert!(is_prefix(&ks(&["a"]), &ks(&["a", "b"])));
        assert!(is_prefix(&[], &ks(&["a"])));
    }

    #[test]
    fn is_prefix_rejects_a_longer_list_a_divergent_element_and_a_reorder() {
        assert!(!is_prefix(&ks(&["a", "b", "c"]), &ks(&["a", "b"])));
        assert!(!is_prefix(&ks(&["a", "x"]), &ks(&["a", "b"])));
        assert!(!is_prefix(&ks(&["b", "a"]), &ks(&["a", "b"])));
    }

    #[test]
    fn first_diff_returns_the_first_differing_index() {
        assert_eq!(first_diff(&ks(&["a", "b", "c"]), &ks(&["a", "x", "c"])), 1);
        assert_eq!(first_diff(&ks(&["x"]), &ks(&["a"])), 0);
    }

    #[test]
    fn first_diff_is_the_shorter_length_when_one_is_a_prefix_and_the_length_when_equal() {
        assert_eq!(first_diff(&ks(&["a", "b"]), &ks(&["a", "b", "c"])), 2);
        assert_eq!(first_diff(&ks(&["a", "b", "c"]), &ks(&["a", "b"])), 2);
        assert_eq!(first_diff(&ks(&["a", "b"]), &ks(&["a", "b"])), 2);
        assert_eq!(first_diff(&[], &[]), 0);
    }

    // ---- prefixStore

    #[test]
    fn it_round_trips_an_entry_per_layer_and_level_independently() {
        let mut p = Prefix::default();
        p.set("a", Level::Draft, entry("draft"));
        p.set("a", Level::Working, entry("working"));
        assert_eq!(p.get("a", Level::Draft), Some(&entry("draft")));
        assert_eq!(p.get("a", Level::Working), Some(&entry("working")));
        assert_eq!(p.get("b", Level::Draft), None);
    }

    #[test]
    fn baked_keeps_an_entry_and_a_last_stack_apart_from_the_preview_levels() {
        let mut p = Prefix::default();
        p.set("a", Level::Draft, entry("draft"));
        p.set("a", Level::Baked, entry("baked"));
        p.set_last_stack("a", Level::Baked, ks(&["x"]));
        assert_eq!(p.get("a", Level::Baked), Some(&entry("baked")));
        assert_eq!(p.get("a", Level::Draft), Some(&entry("draft")));
        assert_eq!(p.get("a", Level::Working), None);
        assert_eq!(p.last_stack("a", Level::Baked), Some(&ks(&["x"])[..]));
        assert_eq!(p.last_stack("a", Level::Draft), None);
        // one layer, three levels: still one slot against the cap
        assert_eq!(p.held(), ["a"]);
    }

    #[test]
    fn it_keeps_the_last_stack_per_level_and_replaces_on_write() {
        let mut p = Prefix::default();
        p.set_last_stack("a", Level::Draft, ks(&["x"]));
        p.set_last_stack("a", Level::Working, ks(&["y"]));
        p.set_last_stack("a", Level::Draft, ks(&["z"]));
        assert_eq!(p.last_stack("a", Level::Draft), Some(&ks(&["z"])[..]));
        assert_eq!(p.last_stack("a", Level::Working), Some(&ks(&["y"])[..]));
    }

    #[test]
    fn it_caps_at_two_layers_and_a_third_evicts_the_least_recently_used() {
        assert_eq!(PREFIX_NODE_CAP, 2);
        let mut p = Prefix::default();
        p.set("a", Level::Draft, entry("a"));
        p.set("b", Level::Draft, entry("b"));
        p.set("c", Level::Draft, entry("c"));
        assert_eq!(p.held(), ["b", "c"]);
        assert_eq!(p.get("a", Level::Draft), None);
        assert_eq!(p.last_stack("a", Level::Draft), None);
    }

    #[test]
    fn a_read_hit_counts_as_use_so_reading_a_makes_b_the_victim() {
        let mut p = Prefix::default();
        p.set("a", Level::Draft, entry("a"));
        p.set("b", Level::Draft, entry("b"));
        assert!(p.get("a", Level::Draft).is_some()); // a is now most recent
        p.set("c", Level::Draft, entry("c"));
        assert!(p.get("b", Level::Draft).is_none());
        assert!(p.get("a", Level::Draft).is_some());
        assert!(p.get("c", Level::Draft).is_some());
    }

    #[test]
    fn reading_a_layer_with_no_state_does_not_claim_a_slot() {
        let mut p = Prefix::default();
        p.set("a", Level::Draft, entry("a"));
        p.set("b", Level::Draft, entry("b"));
        assert_eq!(p.get("ghost", Level::Draft), None);
        assert_eq!(p.held(), ["a", "b"]);
    }

    #[test]
    fn the_last_stack_does_not_count_as_use_when_read_but_does_when_written() {
        let mut p = Prefix::default();
        p.set_last_stack("a", Level::Draft, ks(&["a"]));
        p.set_last_stack("b", Level::Draft, ks(&["b"]));
        let _ = p.last_stack("a", Level::Draft);
        assert_eq!(p.held(), ["a", "b"]);
        p.set_last_stack("a", Level::Draft, ks(&["a2"]));
        assert_eq!(p.held(), ["b", "a"]);
    }

    #[test]
    fn clear_layer_drops_one_layer_and_clear_all_drops_everything() {
        let mut p = Prefix::default();
        p.set("a", Level::Draft, entry("a"));
        p.set_last_stack("b", Level::Draft, ks(&["b"]));
        p.clear_layer("a");
        assert_eq!(p.get("a", Level::Draft), None);
        assert_eq!(p.last_stack("b", Level::Draft), Some(&ks(&["b"])[..]));
        p.clear_all();
        assert_eq!(p.last_stack("b", Level::Draft), None);
        assert!(p.held().is_empty());
    }
}
