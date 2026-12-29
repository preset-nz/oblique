//! A document's tree read into what a cook needs: the layers bottom-up with their sources,
//! placements and modifiers, and each modifier's mask and driver bindings. The reference is
//! `src/rhizome/adapter.ts` (`layerNode`, `modifierFrom`, the mask-ref reading and `driverFrom`);
//! `oblique-render`'s `plan.rs` reads the same tree for the compositor, and can't be linked here.

use oblique_model::Transform2D;
use oblique_raster::{
    FillRule, PixelChannel, PixelMaskRef, Point, TextStroke, VectorMaskRef, VectorPath,
};
use oblique_text::{Align, FontRef};
use rhizome_core::{Node, NodeId, Tree, Value};
use serde_json::Value as Json;

use crate::CookError;

/// The three layer kinds the object model has.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A picture: the file it is read from, as stored (resolved against the project's folder),
    /// and its size in px; or a generator's page.
    Pixel {
        source: String,
        source_size: [f64; 2],
        /// A generator layer's source (Epic 30): an op that draws the page instead of a file.
        /// It is cooked before the layer's modifiers and is not one of them. `source` is empty.
        generator: Option<Generator>,
    },
    Vector {
        paths: Vec<VectorPath>,
        fill_rule: FillRule,
    },
    Text(Box<TextLayer>),
}

/// A generator layer's source: an op that draws the page, or a script that places points and
/// lines which Rust draws (sketchbook story 1).
#[derive(Clone, Debug, PartialEq)]
pub enum Generator {
    Op(Modifier),
    Script(ScriptSource),
}

/// A `script` node read: the file as stored, and the values the run depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptSource {
    /// The node's tree name.
    pub id: String,
    /// The `file` reference as stored: relative to the document, or absolute.
    pub file: String,
    /// The stored `params` list, as JSON.
    pub params: Json,
    // The four stored control values, `None` when unset. One is used only when the script
    // declares its control (the run says); unset, the declared default applies.
    pub seed: Option<i64>,
    pub units: Option<String>,
    /// RGBA 0 to 1: what a point or line with no colour is drawn in.
    pub colour: Option<[f64; 4]>,
    /// In the script's units.
    pub line_width: Option<f64>,
    /// What a point's `value` is read through: stops by position (0 to 1) with straight RGB.
    /// Never fewer than two: a missing or short stored palette reads as black to white.
    pub palette: Vec<(f64, [f64; 3])>,
    /// The layer's own sprites, in set order: a point's `sprite` 4 is the first
    /// (`oblique_model::BUILTIN_SPRITES` come before).
    pub sprites: Vec<SpriteSource>,
}

/// One entry of a script's sprite set: a pixel layer's cooked picture or an image file. `name` is
/// what the inspector shows, and what a missing file's warning says.
#[derive(Clone, Debug, PartialEq)]
pub enum SpriteSource {
    Layer { id: String, name: String },
    File { path: String, name: String },
}

impl SpriteSource {
    pub fn name(&self) -> &str {
        match self {
            SpriteSource::Layer { name, .. } | SpriteSource::File { name, .. } => name,
        }
    }
}

/// Black at 0 to white at 1: what a script has until the palette is edited.
pub const DEFAULT_PALETTE: [(f64, [f64; 3]); 2] = [(0.0, [0.0; 3]), (1.0, [1.0; 3])];

impl Generator {
    /// The op, when the source is one.
    pub fn op(&self) -> Option<&Modifier> {
        match self {
            Generator::Op(m) => Some(m),
            Generator::Script(_) => None,
        }
    }
}

/// What `specFor` (`src/scene/textGeometryCache.ts`) and the text rasteriser read of a text layer.
#[derive(Clone, Debug, PartialEq)]
pub struct TextLayer {
    pub content: String,
    /// The font the layer asks for; what it is shaped with is `oblique_text::effective_font`.
    pub font: FontRef,
    pub font_size: f64,
    pub tracking: f64,
    pub kerning: f64,
    pub line_height: f64,
    pub align: Align,
    pub fill: Option<String>,
    pub stroke: Option<TextStroke>,
    pub position: Point,
}

/// A modifier's `mask` slot, by what its source is.
#[derive(Clone, Debug, PartialEq)]
pub enum Mask {
    /// A pixel layer drives the mask (layer-as-driver.md).
    Pixel {
        layer: String,
        reference: PixelMaskRef,
    },
    /// A vector or text layer shapes the mask. Which of the two is the source layer's kind.
    Shape {
        layer: String,
        reference: VectorMaskRef,
    },
}

/// A modifier's `driver` slot (Epic 27): a pixel layer one of the op's values follows.
#[derive(Clone, Debug, PartialEq)]
pub struct Driver {
    pub layer: String,
    pub kind: String,
    pub reference: PixelMaskRef,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Modifier {
    pub id: String,
    /// The op's name: the node type less `op.`.
    pub op: String,
    pub enabled: bool,
    /// The params the modifier stores (not the schema's defaults), in key order.
    pub params: Vec<(String, Json)>,
    pub mask: Option<Mask>,
    pub driver: Option<Driver>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// The layer's tree name: what `Layers` is keyed by.
    pub id: String,
    pub node: NodeId,
    pub label: String,
    pub kind: Kind,
    pub visible: bool,
    pub locked: bool,
    /// `None`: no transform stored (the identity).
    pub transform: Option<Transform2D>,
    pub modifiers: Vec<Modifier>,
    /// The tree names of the pixel layers this layer's enabled modifiers read as a mask or a
    /// driver, in first-seen order: the layers a cook of this one needs cooked first. The one
    /// place a layer's inputs are listed, so the cook needs no tree to find them.
    pub reads: Vec<String>,
}

impl Layer {
    pub fn transform_or_identity(&self) -> Transform2D {
        self.transform.unwrap_or(IDENTITY)
    }

    /// The frame a mask or driver is read through: `sourceSize` for a pixel layer, the page
    /// otherwise.
    pub fn extent(&self, document_size: [f64; 2]) -> [f64; 2] {
        match &self.kind {
            Kind::Pixel { source_size, .. } => *source_size,
            _ => document_size,
        }
    }
}

pub const IDENTITY: Transform2D = Transform2D {
    x: 0.0,
    y: 0.0,
    scale_x: 1.0,
    scale_y: 1.0,
    rotation: 0.0,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    /// A CSS colour string.
    Colour(String),
    Image {
        source: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub document_size: [f64; 2],
    pub background: Option<Background>,
    /// Bottom-up, the plan's order (the stack lists the top first).
    pub layers: Vec<Layer>,
}

impl Scene {
    pub fn layer(&self, id: &str) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }
}

fn bad(what: impl Into<String>) -> CookError {
    CookError::Document(what.into())
}

fn float(n: &Node<'_>, key: &str) -> Option<f64> {
    match n.value(key)? {
        Value::Float(f) => Some(f),
        Value::Int(i) => Some(i as f64),
        _ => None,
    }
}

fn text(n: &Node<'_>, key: &str) -> Option<String> {
    match n.value(key)? {
        Value::Text(s) | Value::Choice(s) => Some(s),
        _ => None,
    }
}

fn vec2(n: &Node<'_>, key: &str) -> Option<[f64; 2]> {
    match n.value(key)? {
        Value::Vec2(v) => Some(v),
        _ => None,
    }
}

fn shaped(n: &Node<'_>, key: &str) -> Option<Json> {
    match n.value(key)? {
        Value::Shaped(j) => Some(j),
        _ => None,
    }
}

/// A font as a text layer stores it. Read by hand: a saved document writes `weight` as a float
/// (`400.0`), and may carry a `category` the matcher doesn't know (`sans-serif`), which it
/// treats as the sans list; one that's absent reads as `unknown`.
fn font_of(j: &Json) -> FontRef {
    let s = |k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    FontRef {
        family: s("family"),
        style: s("style"),
        postscript_name: s("postscriptName"),
        weight: j
            .get("weight")
            .and_then(Json::as_f64)
            .map_or(400, |w| w.round().clamp(0.0, f64::from(u16::MAX)) as u16),
        italic: j.get("italic").and_then(Json::as_bool).unwrap_or(false),
        category: j
            .get("category")
            .and_then(Json::as_str)
            .unwrap_or("unknown")
            .to_string(),
    }
}

fn text_layer(n: &Node<'_>) -> TextLayer {
    let position = shaped(n, "position")
        .and_then(|p| Some((p.get("x")?.as_f64()?, p.get("y")?.as_f64()?)))
        .map_or(Point { x: 0.0, y: 0.0 }, |(x, y)| Point { x, y });
    let stroke = shaped(n, "stroke").and_then(|s| {
        Some(TextStroke {
            color: s.get("color")?.as_str()?.to_string(),
            width: s.get("width")?.as_f64()?,
        })
    });
    TextLayer {
        content: text(n, "content").unwrap_or_default(),
        font: shaped(n, "font").map_or_else(|| font_of(&Json::Null), |f| font_of(&f)),
        font_size: float(n, "fontSize").unwrap_or(72.0),
        tracking: float(n, "tracking").unwrap_or(0.0),
        kerning: float(n, "kerning").unwrap_or(100.0),
        line_height: float(n, "lineHeight").unwrap_or(1.2),
        align: match text(n, "align").as_deref() {
            Some("center") => Align::Center,
            Some("right") => Align::Right,
            _ => Align::Left,
        },
        fill: shaped(n, "fill").and_then(|f| f.as_str().map(str::to_string)),
        stroke,
        position,
    }
}

fn pixel_ref(b: &rhizome_core::Binding<'_>) -> PixelMaskRef {
    let num = |k: &str, d: f64| match b.value(k) {
        Some(Value::Float(f)) => f,
        Some(Value::Int(i)) => i as f64,
        _ => d,
    };
    PixelMaskRef {
        channel: match b.value("channel") {
            Some(Value::Choice(c) | Value::Text(c)) if c == "alpha" => PixelChannel::Alpha,
            _ => PixelChannel::Luminance,
        },
        low: num("low", 0.0),
        high: num("high", 1.0),
        invert: b.value("invert") == Some(Value::Bool(true)),
    }
}

fn shape_ref(b: &rhizome_core::Binding<'_>) -> VectorMaskRef {
    let num = |k: &str| match b.value(k) {
        Some(Value::Float(f)) => f,
        Some(Value::Int(i)) => i as f64,
        _ => 0.0,
    };
    let shaped = |k: &str| match b.value(k) {
        Some(Value::Shaped(j)) if !j.is_null() => Some(j),
        _ => None,
    };
    VectorMaskRef {
        feather_px: num("featherPx"),
        expand: num("expand"),
        invert: b.value("invert") == Some(Value::Bool(true)),
        space: shaped("space").and_then(|s| serde_json::from_value(s).ok()),
        attach_transform: shaped("attachTransform").and_then(|t| serde_json::from_value(t).ok()),
    }
}

fn modifier_of(m: &Node<'_>) -> Modifier {
    let mut params: Vec<(String, Json)> = m
        .stored_values()
        .filter_map(|(k, v)| Some((k.strip_prefix("params.")?.to_string(), v.to_json())))
        .collect();
    params.sort_by(|a, b| a.0.cmp(&b.0));
    let mut mask = None;
    let mut driver = None;
    for b in m.bindings() {
        let layer = b.source.name().to_string();
        if *b.on == rhizome_core::On::slot("mask") {
            mask = Some(if b.source.type_name() == "pixel" {
                Mask::Pixel {
                    layer,
                    reference: pixel_ref(&b),
                }
            } else {
                Mask::Shape {
                    layer,
                    reference: shape_ref(&b),
                }
            });
        } else if *b.on == rhizome_core::On::slot("driver") {
            driver = Some(Driver {
                layer,
                kind: match b.value("kind") {
                    Some(Value::Text(k) | Value::Choice(k)) => k,
                    _ => String::new(),
                },
                reference: pixel_ref(&b),
            });
        }
    }
    Modifier {
        id: m.name().to_string(),
        op: m
            .type_name()
            .strip_prefix("op.")
            .unwrap_or(m.type_name())
            .to_string(),
        enabled: m.value("enabled") != Some(Value::Bool(false)),
        params,
        mask,
        driver,
    }
}

/// The pixel layers an enabled modifier reads as a mask or a driver (`enabled_drivers_in`, in
/// `oblique-model`), then the layers a script layer's sprite set names, by their tree names, in
/// binding order and without repeats.
fn reads_of(n: &Node<'_>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for m in n.order("modifiers") {
        if m.value("enabled") == Some(Value::Bool(false)) {
            continue;
        }
        for b in m.bindings() {
            let reads = *b.on == rhizome_core::On::slot("mask")
                || *b.on == rhizome_core::On::slot("driver");
            if reads && b.source.type_name() == "pixel" {
                let name = b.source.name().to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    if let Some(g) = n
        .resolve("generator")
        .filter(|g| g.type_name() == oblique_model::SCRIPT)
    {
        for sprite in sprites_of(&g) {
            if let SpriteSource::Layer { id, .. } = sprite {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    out
}

/// A script's sprite set read from its `sprites` order. An entry that names neither a layer nor a
/// file (a layer deleted by hand-editing) is left out, as the webview's reader leaves it out, so
/// both number the rest the same.
fn sprites_of(g: &Node<'_>) -> Vec<SpriteSource> {
    let mut out = vec![];
    for s in g.order("sprites") {
        let name = text(&s, "name").unwrap_or_default();
        let layer = s
            .bindings()
            .into_iter()
            .find(|b| *b.on == rhizome_core::On::slot("layer") && b.source.type_name() == "pixel");
        if let Some(b) = layer {
            out.push(SpriteSource::Layer {
                id: b.source.name().to_string(),
                name,
            });
        } else if let Some(path) = s.reference("file").and_then(|r| r.file.clone()) {
            out.push(SpriteSource::File { path, name });
        }
    }
    out
}

/// The stored palette: stops by position. Fewer than two stops (an older document, or a
/// hand-edit) reads as the default.
fn palette_of(g: &Node<'_>) -> Vec<(f64, [f64; 3])> {
    let stops: Vec<(f64, [f64; 3])> = shaped(g, "palette")
        .and_then(|j| j.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|s| {
            let c = s.get("colour")?.as_array()?;
            let at = s.get("at")?.as_f64()?;
            let ch = |i: usize| c.get(i).and_then(Json::as_f64).unwrap_or(0.0);
            Some((at, [ch(0), ch(1), ch(2)]))
        })
        .collect();
    if stops.len() < 2 {
        DEFAULT_PALETTE.to_vec()
    } else {
        stops
    }
}

fn generator_of(g: &Node<'_>) -> Generator {
    if g.type_name() != oblique_model::SCRIPT {
        return Generator::Op(modifier_of(g));
    }
    let stored = |key: &str| g.is_set(key).then(|| g.value(key)).flatten();
    Generator::Script(ScriptSource {
        id: g.name().to_string(),
        file: g
            .reference("file")
            .and_then(|r| r.file.clone())
            .unwrap_or_default(),
        params: match g.value("params") {
            Some(Value::Shaped(j)) => j,
            _ => Json::Array(vec![]),
        },
        seed: match stored("seed") {
            Some(Value::Int(i)) => Some(i),
            _ => None,
        },
        units: match stored("units") {
            Some(Value::Choice(c)) => Some(c),
            _ => None,
        },
        colour: match stored("colour") {
            Some(Value::Colour(c)) => Some(c),
            _ => None,
        },
        line_width: match stored("lineWidth") {
            Some(Value::Float(f)) => Some(f),
            _ => None,
        },
        palette: palette_of(g),
        sprites: sprites_of(g),
    })
}

fn layer_of(n: &Node<'_>) -> Result<Layer, CookError> {
    let id = n.name().to_string();
    let label = text(n, "label").unwrap_or_default();
    let kind = match n.type_name() {
        "pixel" => Kind::Pixel {
            source: n
                .reference("source")
                .and_then(|r| r.file.clone())
                .unwrap_or_default(),
            source_size: vec2(n, "sourceSize").unwrap_or([0.0, 0.0]),
            generator: n.resolve("generator").map(|g| generator_of(&g)),
        },
        "vector" => Kind::Vector {
            paths: shaped(n, "paths")
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| {
                    bad(format!(
                        "layer \"{label}\" ({id}) has unreadable paths: {e}"
                    ))
                })?
                .unwrap_or_default(),
            fill_rule: match text(n, "fillRule").as_deref() {
                Some("evenodd") => FillRule::Evenodd,
                _ => FillRule::Nonzero,
            },
        },
        "text" => Kind::Text(Box::new(text_layer(n))),
        other => {
            // a kind this build doesn't know has no readable values: its name stands for it
            return Err(CookError::Unsupported {
                label: if label.is_empty() { id.clone() } else { label },
                id,
                kind: other.to_string(),
            });
        }
    };
    Ok(Layer {
        id,
        node: n.id(),
        label,
        kind,
        visible: n.value("visible") != Some(Value::Bool(false)),
        locked: text(n, "state").as_deref() == Some("locked"),
        transform: Transform2D::from_node(n),
        modifiers: n.order("modifiers").iter().map(modifier_of).collect(),
        reads: reads_of(n),
    })
}

/// Reads the open document's tree. A layer of any kind but `pixel`, `vector` or `text` is
/// refused by name, as `oblique_render::plan_from` refuses it.
pub fn read_scene(tree: &Tree) -> Result<Scene, CookError> {
    read(tree, false)
}

/// [`read_scene`], leaving out the layers of a kind a cook can't make (a mesh or a splat, which
/// the app draws itself) instead of refusing the document. What the app's cook loop reads: one
/// such layer must not stop every other layer cooking. A layer that reads one as a driver reads
/// it as one that isn't there.
pub fn read_scene_lenient(tree: &Tree) -> Result<Scene, CookError> {
    read(tree, true)
}

fn read(tree: &Tree, skip_unsupported: bool) -> Result<Scene, CookError> {
    let doc = tree
        .at("/document/document")
        .ok_or_else(|| bad("no /document/document node"))?;
    let document_size = vec2(&doc, "documentSize").ok_or_else(|| bad("no documentSize"))?;
    let background = match shaped(&doc, "background") {
        Some(b) => match b.get("type").and_then(Json::as_str) {
            Some("color") => b
                .get("color")
                .and_then(Json::as_str)
                .map(|c| Background::Colour(c.to_string())),
            Some("image") => {
                b.get("sourcePath")
                    .and_then(Json::as_str)
                    .map(|p| Background::Image {
                        source: p.to_string(),
                    })
            }
            _ => None,
        },
        None => None,
    };
    let layers = tree.at("/layers").ok_or_else(|| bad("no /layers node"))?;
    let mut out = vec![];
    for n in layers.order("stack") {
        match layer_of(&n) {
            Ok(layer) => out.push(layer),
            Err(CookError::Unsupported { .. }) if skip_unsupported => {}
            Err(e) => return Err(e),
        }
    }
    out.reverse();
    Ok(Scene {
        document_size,
        background,
        layers: out,
    })
}
