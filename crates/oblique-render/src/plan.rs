//! The plan: what `compositeScene` reads from the scene, read from the object model's tree.
//! Cooked bitmaps are not here; they come in with [`crate::Layers`].

use std::path::Path;
use std::sync::Arc;

use rhizome_core::{IdSource, Node, Tree, Value};
use rhizome_pom::{Document, FileStore};
use serde_json::Value as Json;

use oblique_model::{Catalogue, Oblique};

use crate::RenderError;

/// The seven blends of `src/compositor/blend.ts`: the W3C compositing formulas Canvas uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}

impl Blend {
    pub fn parse(name: &str) -> Option<Blend> {
        Some(match name {
            "normal" => Blend::Normal,
            "multiply" => Blend::Multiply,
            "screen" => Blend::Screen,
            "overlay" => Blend::Overlay,
            "darken" => Blend::Darken,
            "lighten" => Blend::Lighten,
            "difference" => Blend::Difference,
            _ => return None,
        })
    }

    /// The number the shader switches on.
    pub(crate) fn shader_id(self) -> u32 {
        match self {
            Blend::Normal => 0,
            Blend::Multiply => 1,
            Blend::Screen => 2,
            Blend::Overlay => 3,
            Blend::Darken => 4,
            Blend::Lighten => 5,
            Blend::Difference => 6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Image,
    Mask,
    Transform,
    Data,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Pixel,
    Vector,
    Text,
}

/// `Transform2D`: `(x, y)` moves the node's frame, which scales and turns about its own centre.
/// The object model's type, which the raster crate reads too (one type, not two).
pub use oblique_model::Transform2D as Transform;

#[derive(Clone, Debug, PartialEq)]
pub struct PlanNode {
    /// The Oblique layer id (the tree node's name): what [`crate::Layers`] is keyed by.
    pub id: String,
    pub kind: NodeKind,
    pub visible: bool,
    pub output: Output,
    /// A locked node asks for its baked cook whatever the composite's level.
    pub locked: bool,
    pub blend: Blend,
    pub opacity: f64,
    /// `None` = no transform stored (the identity).
    pub transform: Option<Transform>,
    /// A pixel layer's picture size, the frame it is drawn in. Vector and text layers use the page.
    pub source_size: Option<[f64; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    /// A CSS colour string, `#rgb`, `#rrggbb` or `#rrggbbaa`.
    Colour(String),
    /// Native size, top left. The decoded picture comes in with [`crate::Layers::set_background`].
    Image {
        source_path: String,
        source_size: [f64; 2],
    },
}

/// A run of nodes closed by a mask node (`splitIntoSpans`): the mask is the span's last element
/// and clips what is before it. The trailing span, above every mask, has none. Indexes are into
/// [`Plan::nodes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub content: Vec<usize>,
    pub mask: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub document_size: [f64; 2],
    pub background: Option<Background>,
    /// Bottom-up: index 0 is the bottom of the stack (the layer panel lists top first).
    pub nodes: Vec<PlanNode>,
}

impl Plan {
    /// `splitIntoSpans` over every node, hidden and uncooked ones included: a hidden mask still
    /// closes its span (that span then draws unclipped) and an uncooked one closes its span
    /// (which then draws nothing). Nodes are skipped inside a span, never before the split.
    pub fn spans(&self) -> Vec<Span> {
        let mut spans = Vec::new();
        let mut current = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            if node.output == Output::Mask {
                spans.push(Span {
                    content: std::mem::take(&mut current),
                    mask: Some(i),
                });
            } else {
                current.push(i);
            }
        }
        if !current.is_empty() {
            spans.push(Span {
                content: current,
                mask: None,
            });
        }
        spans
    }

    /// A node's frame size: a pixel layer's own `sourceSize`, else the page (`destSizeFor`).
    /// `f` is frame pixels per document pixel: a level's factor, or any frame's size over the page's.
    pub(crate) fn dest_size_at(&self, node: &PlanNode, f: f64) -> [f64; 2] {
        let [w, h] = match (node.kind, node.source_size) {
            (NodeKind::Pixel, Some(s)) => s,
            _ => self.document_size,
        };
        [w * f, h * f]
    }

    /// The node's logical frame at the origin, in document pixels (`logicalFrameFor`).
    pub(crate) fn logical_frame(&self, node: &PlanNode) -> [f64; 2] {
        match (node.kind, node.source_size) {
            (NodeKind::Pixel, Some(s)) => s,
            _ => self.document_size,
        }
    }
}

fn plan_err(m: impl Into<String>) -> RenderError {
    RenderError::Plan(m.into())
}

fn float(n: &Node<'_>, key: &str) -> Option<f64> {
    match n.value(key)? {
        Value::Float(f) => Some(f),
        Value::Int(i) => Some(i as f64),
        _ => None,
    }
}

fn vec2(n: &Node<'_>, key: &str) -> Option<[f64; 2]> {
    match n.value(key)? {
        Value::Vec2(v) => Some(v),
        _ => None,
    }
}

fn choice(n: &Node<'_>, key: &str) -> Option<String> {
    match n.value(key)? {
        Value::Choice(s) | Value::Text(s) => Some(s),
        _ => None,
    }
}

fn boolean(n: &Node<'_>, key: &str) -> Option<bool> {
    match n.value(key)? {
        Value::Bool(b) => Some(b),
        _ => None,
    }
}

fn background_of(doc: &Node<'_>) -> Option<Background> {
    let Some(Value::Shaped(Json::Object(b))) = doc.value("background") else {
        return None;
    };
    match b.get("type")?.as_str()? {
        "color" => Some(Background::Colour(b.get("color")?.as_str()?.to_string())),
        "image" => {
            let size = b.get("sourceSize")?.as_array()?;
            Some(Background::Image {
                source_path: b.get("sourcePath")?.as_str()?.to_string(),
                source_size: [size.first()?.as_f64()?, size.get(1)?.as_f64()?],
            })
        }
        _ => None,
    }
}

fn node_of(n: &Node<'_>) -> Result<PlanNode, RenderError> {
    let id = n.name().to_string();
    let kind = match n.type_name() {
        "pixel" => NodeKind::Pixel,
        "vector" => NodeKind::Vector,
        "text" => NodeKind::Text,
        other => return Err(plan_err(format!("layer {id} is a {other}"))),
    };
    let output = match choice(n, "output").as_deref() {
        Some("mask") => Output::Mask,
        Some("transform") => Output::Transform,
        Some("data") => Output::Data,
        _ => Output::Image,
    };
    let blend_name = choice(n, "blendMode").unwrap_or_default();
    let blend = Blend::parse(&blend_name)
        .ok_or_else(|| plan_err(format!("layer {id} has the blend mode {blend_name:?}")))?;
    let transform = Transform::from_node(n);
    Ok(PlanNode {
        id,
        kind,
        visible: boolean(n, "visible").unwrap_or(true),
        output,
        locked: choice(n, "state").as_deref() == Some("locked"),
        blend,
        opacity: float(n, "opacity").unwrap_or(1.0),
        transform,
        source_size: (kind == NodeKind::Pixel)
            .then(|| vec2(n, "sourceSize"))
            .flatten(),
    })
}

/// The plan of an open document's tree: the page, its background and the layer stack.
pub fn plan_from(tree: &Tree) -> Result<Plan, RenderError> {
    let doc = tree
        .at("/document/document")
        .ok_or_else(|| plan_err("no /document/document node"))?;
    let document_size = vec2(&doc, "documentSize").ok_or_else(|| plan_err("no documentSize"))?;
    let layers = tree
        .at("/layers")
        .ok_or_else(|| plan_err("no /layers node"))?;
    // the stack lists the top first; the plan is bottom-up
    let mut nodes = layers
        .order("stack")
        .iter()
        .map(node_of)
        .collect::<Result<Vec<_>, _>>()?;
    nodes.reverse();
    Ok(Plan {
        document_size,
        background: background_of(&doc),
        nodes,
    })
}

/// [`plan_from`] a `.oblique` file, read only. The plan holds nothing a modifier describes, so
/// the op catalogue is empty and a project's modifiers load as unknown nodes the plan never reads.
pub fn plan_from_file(path: impl AsRef<Path>) -> Result<Plan, RenderError> {
    let (doc, _report) = Document::<Oblique>::open_in(
        Arc::new(Catalogue(vec![])),
        FileStore,
        path.as_ref(),
        IdSource::sequential(),
    )
    .map_err(|e| plan_err(e.to_string()))?;
    plan_from(doc.tree())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Level;

    fn node(id: &str, output: Output) -> PlanNode {
        PlanNode {
            id: id.into(),
            kind: NodeKind::Pixel,
            visible: true,
            output,
            locked: false,
            blend: Blend::Normal,
            opacity: 1.0,
            transform: None,
            source_size: Some([10.0, 10.0]),
        }
    }

    fn plan(nodes: Vec<PlanNode>) -> Plan {
        Plan {
            document_size: [10.0, 10.0],
            background: None,
            nodes,
        }
    }

    #[test]
    fn a_span_closes_at_each_mask_and_the_mask_is_its_last() {
        let p = plan(vec![
            node("a", Output::Image),
            node("b", Output::Image),
            node("m1", Output::Mask),
            node("c", Output::Image),
            node("m2", Output::Mask),
            node("d", Output::Image),
        ]);
        assert_eq!(
            p.spans(),
            vec![
                Span {
                    content: vec![0, 1],
                    mask: Some(2)
                },
                Span {
                    content: vec![3],
                    mask: Some(4)
                },
                Span {
                    content: vec![5],
                    mask: None
                },
            ]
        );
    }

    #[test]
    fn hidden_nodes_still_shape_the_spans() {
        // a hidden mask closes its span (it then draws unclipped); it doesn't merge into the next
        let mut hidden = node("m", Output::Mask);
        hidden.visible = false;
        let p = plan(vec![
            node("a", Output::Image),
            hidden,
            node("b", Output::Image),
        ]);
        let spans = p.spans();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].mask, Some(1));
        assert_eq!(spans[1].mask, None);
    }

    #[test]
    fn a_mask_at_the_bottom_has_an_empty_span_and_an_empty_stack_has_none() {
        let p = plan(vec![node("m", Output::Mask), node("a", Output::Image)]);
        assert_eq!(p.spans()[0].content, Vec::<usize>::new());
        assert_eq!(p.spans()[0].mask, Some(0));
        assert!(plan(vec![]).spans().is_empty());
    }

    #[test]
    fn a_frame_is_the_pictures_own_size_for_pixels_and_the_page_otherwise() {
        let mut p = plan(vec![]);
        p.document_size = [100.0, 80.0];
        let mut n = node("a", Output::Image);
        n.source_size = Some([40.0, 20.0]);
        assert_eq!(p.dest_size_at(&n, Level::Working.factor()), [20.0, 10.0]);
        assert_eq!(p.logical_frame(&n), [40.0, 20.0]);
        n.kind = NodeKind::Text;
        assert_eq!(p.dest_size_at(&n, Level::Draft.factor()), [12.5, 10.0]);
    }

    #[test]
    fn blends_parse_by_their_scene_names() {
        for name in [
            "normal",
            "multiply",
            "screen",
            "overlay",
            "darken",
            "lighten",
            "difference",
        ] {
            assert!(Blend::parse(name).is_some(), "{name}");
        }
        assert_eq!(Blend::parse("hard-light"), None);
    }

    /// The panel's `spanRoles` (`src/panels/stack/spanRoles.ts`) is held equal to this on the
    /// render-parity document: its test reads the same golden file and must give the same roles.
    #[test]
    fn the_spans_of_the_parity_document_give_the_layer_lists_roles() {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docs");
        let plan = plan_from_file(docs.join("render-parity.oblique")).expect("the parity document");
        let mut roles = vec!["none"; plan.nodes.len()];
        for span in plan.spans() {
            if let Some(mask) = span.mask {
                roles[mask] = "head";
            }
            for i in span.content {
                roles[i] = if span.mask.is_some() {
                    "member"
                } else {
                    "none"
                };
            }
        }
        // the panel lists the top first
        roles.reverse();
        let golden: Vec<String> = serde_json::from_str(
            &std::fs::read_to_string(docs.join("render-parity.span-roles.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(roles, golden);
    }
}
