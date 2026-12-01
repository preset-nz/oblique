//! `pathCommandsFor` (`src/scene/vectorRasterize.ts`) and the `tiny-skia` path it builds.

use crate::{Anchor, Point, VectorPath};

/// One segment of a flattened path, in the order `Path2D` calls happen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCommand {
    MoveTo(Point),
    LineTo(Point),
    BezierCurveTo { c1: Point, c2: Point, to: Point },
    ClosePath,
}

/// A corner anchor (no `handleOut`, and no next `handleIn`) draws a straight segment; otherwise a
/// cubic whose missing control point is the anchor itself.
fn segment_command(from: &Anchor, to: &Anchor) -> PathCommand {
    if from.handle_out.is_none() && to.handle_in.is_none() {
        return PathCommand::LineTo(to.point);
    }
    PathCommand::BezierCurveTo {
        c1: from.handle_out.unwrap_or(from.point),
        c2: to.handle_in.unwrap_or(to.point),
        to: to.point,
    }
}

fn commands_for_one(path: &VectorPath, out: &mut Vec<PathCommand>) {
    let anchors = &path.anchors;
    let Some(first) = anchors.first() else {
        return;
    };
    out.push(PathCommand::MoveTo(first.point));
    for pair in anchors.windows(2) {
        out.push(segment_command(&pair[0], &pair[1]));
    }
    if path.closed && anchors.len() > 1 {
        out.push(segment_command(&anchors[anchors.len() - 1], first));
    }
    if path.closed {
        out.push(PathCommand::ClosePath);
    }
}

/// All paths to one ordered command list (`moveTo` starts each contour).
pub fn path_commands_for(paths: &[VectorPath]) -> Vec<PathCommand> {
    let mut out = vec![];
    for p in paths {
        commands_for_one(p, &mut out);
    }
    out
}

/// The commands as a `tiny-skia` path, or `None` when there is nothing to draw (no commands, or
/// a path with no extent), which fills as nothing.
pub(crate) fn build_path(commands: &[PathCommand]) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    let xy = |p: &Point| (p.x as f32, p.y as f32);
    for c in commands {
        match c {
            PathCommand::MoveTo(p) => {
                let (x, y) = xy(p);
                pb.move_to(x, y);
            }
            PathCommand::LineTo(p) => {
                let (x, y) = xy(p);
                pb.line_to(x, y);
            }
            PathCommand::BezierCurveTo { c1, c2, to } => {
                let ((x1, y1), (x2, y2), (x, y)) = (xy(c1), xy(c2), xy(to));
                pb.cubic_to(x1, y1, x2, y2, x, y);
            }
            PathCommand::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use PathCommand::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn corner(x: f64, y: f64) -> Anchor {
        Anchor {
            point: pt(x, y),
            handle_in: None,
            handle_out: None,
        }
    }

    // The cases of `pathCommandsFor` in src/scene/vectorRasterize.test.ts.

    #[test]
    fn a_triangle_of_corner_anchors_is_move_line_line_line_close() {
        let paths = [VectorPath {
            closed: true,
            anchors: vec![corner(0.0, 0.0), corner(10.0, 0.0), corner(5.0, 10.0)],
        }];
        assert_eq!(
            path_commands_for(&paths),
            vec![
                MoveTo(pt(0.0, 0.0)),
                LineTo(pt(10.0, 0.0)),
                LineTo(pt(5.0, 10.0)),
                LineTo(pt(0.0, 0.0)),
                ClosePath
            ]
        );
    }

    #[test]
    fn a_handle_draws_a_cubic_using_the_anchor_as_the_missing_control_point() {
        let paths = [VectorPath {
            closed: false,
            anchors: vec![
                Anchor {
                    handle_out: Some(pt(2.0, 2.0)),
                    ..corner(0.0, 0.0)
                },
                Anchor {
                    handle_in: Some(pt(8.0, 2.0)),
                    ..corner(10.0, 0.0)
                },
            ],
        }];
        assert_eq!(
            path_commands_for(&paths),
            vec![
                MoveTo(pt(0.0, 0.0)),
                BezierCurveTo {
                    c1: pt(2.0, 2.0),
                    c2: pt(8.0, 2.0),
                    to: pt(10.0, 0.0)
                }
            ]
        );
        // one handle only: the other control point is its own anchor
        let one_sided = [VectorPath {
            closed: false,
            anchors: vec![
                Anchor {
                    handle_out: Some(pt(2.0, 2.0)),
                    ..corner(0.0, 0.0)
                },
                corner(10.0, 0.0),
            ],
        }];
        assert_eq!(
            path_commands_for(&one_sided)[1],
            BezierCurveTo {
                c1: pt(2.0, 2.0),
                c2: pt(10.0, 0.0),
                to: pt(10.0, 0.0)
            }
        );
    }

    #[test]
    fn an_open_path_never_gets_a_closing_segment() {
        let paths = [VectorPath {
            closed: false,
            anchors: vec![corner(0.0, 0.0), corner(10.0, 0.0)],
        }];
        assert_eq!(
            path_commands_for(&paths),
            vec![MoveTo(pt(0.0, 0.0)), LineTo(pt(10.0, 0.0))]
        );
    }

    #[test]
    fn each_path_starts_its_own_move_to() {
        let paths = [
            VectorPath {
                closed: false,
                anchors: vec![corner(0.0, 0.0), corner(1.0, 1.0)],
            },
            VectorPath {
                closed: false,
                anchors: vec![corner(5.0, 5.0), corner(6.0, 6.0)],
            },
        ];
        let moves = path_commands_for(&paths)
            .iter()
            .filter(|c| matches!(c, MoveTo(_)))
            .count();
        assert_eq!(moves, 2);
    }

    #[test]
    fn an_empty_path_contributes_nothing_and_is_deterministic() {
        assert_eq!(
            path_commands_for(&[VectorPath {
                closed: true,
                anchors: vec![]
            }]),
            vec![]
        );
        let paths = [VectorPath {
            closed: true,
            anchors: vec![
                Anchor {
                    handle_out: Some(pt(2.0, 2.0)),
                    ..corner(0.0, 0.0)
                },
                Anchor {
                    handle_in: Some(pt(8.0, -2.0)),
                    ..corner(10.0, 0.0)
                },
                corner(5.0, 10.0),
            ],
        }];
        assert_eq!(path_commands_for(&paths), path_commands_for(&paths));
    }

    #[test]
    fn a_single_anchor_closed_gets_a_close_but_no_segment() {
        let paths = [VectorPath {
            closed: true,
            anchors: vec![corner(3.0, 3.0)],
        }];
        assert_eq!(
            path_commands_for(&paths),
            vec![MoveTo(pt(3.0, 3.0)), ClosePath]
        );
    }
}
