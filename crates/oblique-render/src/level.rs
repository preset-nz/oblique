/// A resolution level (`Resolution` in `src/scene/types.ts`): how much of the document's size a
/// cooked layer, and the composite buffer, carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    /// 1/8: the scrub preview.
    Draft,
    /// 1/2: the preview. What `bench` and the app composite at today.
    Working,
    /// Full size: export, the CLI, locked layers.
    Baked,
}

impl Level {
    /// Best to worst, the order `pickBestAvailable` walks.
    pub const BEST_FIRST: [Level; 3] = [Level::Baked, Level::Working, Level::Draft];

    /// `resolutionFactorFor`: baked 1, working 1/2, draft 1/8.
    pub fn factor(self) -> f64 {
        match self {
            Level::Baked => 1.0,
            Level::Working => 0.5,
            Level::Draft => 0.125,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Baked => "baked",
            Level::Working => "working",
            Level::Draft => "draft",
        }
    }

    pub fn parse(name: &str) -> Option<Level> {
        Level::BEST_FIRST.into_iter().find(|l| l.name() == name)
    }

    /// Position in [`Level::BEST_FIRST`].
    pub(crate) fn rank(self) -> usize {
        match self {
            Level::Baked => 0,
            Level::Working => 1,
            Level::Draft => 2,
        }
    }
}

/// `computeBufferSize` (`src/canvas/paintScene.ts`): the document scaled by the level's factor,
/// rounded, at least 1 px a side. JS `Math.round` rounds halves up; sizes here are positive.
pub fn buffer_size(document: [f64; 2], level: Level) -> (u32, u32) {
    let f = level.factor();
    let side = |v: f64| (v * f + 0.5).floor().max(1.0) as u32;
    (side(document[0]), side(document[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_sizes_round_like_the_webview_and_never_vanish() {
        assert_eq!(buffer_size([1280.0, 960.0], Level::Working), (640, 480));
        assert_eq!(buffer_size([1280.0, 960.0], Level::Draft), (160, 120));
        assert_eq!(buffer_size([1280.0, 960.0], Level::Baked), (1280, 960));
        // 0.5 rounds up, as Math.round does
        assert_eq!(buffer_size([5.0, 7.0], Level::Working), (3, 4));
        assert_eq!(buffer_size([1.0, 1.0], Level::Draft), (1, 1));
    }

    #[test]
    fn levels_parse_and_rank_best_first() {
        assert_eq!(Level::parse("working"), Some(Level::Working));
        assert_eq!(Level::parse("nope"), None);
        let ranks: Vec<_> = Level::BEST_FIRST.iter().map(|l| l.rank()).collect();
        assert_eq!(ranks, [0, 1, 2]);
    }
}
