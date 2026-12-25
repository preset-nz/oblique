//! Oblique's document on rhizome (Epic 21, guidance `projects/oblique/features/21-rhizome/`):
//! the object model and its commands. No Tauri: the document host and the webview's commands
//! are `src-tauri/src/document/`, and a CLI links this crate alone (Epic 29).
//!
//! - `/document/document`: the scene-level fields, made with every new document (`seed`).
//! - `/layers/<id>`: pixel, vector and text layers, named by their Oblique id; the stack is
//!   the order `stack` on `/layers`, index 0 = top.
//! - `/layers/<id>/<modifier id>`: modifiers, one kind per op from the sidecar's `list_ops`
//!   (`op.<name>`), in the layer's order `modifiers`. An op's params are namespaced
//!   (`params.<name>`) so they never meet the modifier's own values (`enabled`).
//! - A generator layer (Epic 30) is a pixel layer whose source is an op instead of a file: its
//!   `generator` reference points at a child `/layers/<id>/<generator id>` of the same kind a
//!   modifier is (`op.<name>`, category `generate`), which is not in the layer's `modifiers`
//!   order. The child's params are set through `modifier.set`, addressed by the child's own id.
//! - A modifier mask is a binding from a vector or text layer onto the modifier's `mask`
//!   slot, carrying the mask reference's own values. A pixel layer binds there too, as the
//!   layer that drives the mask (layer-as-driver.md), with the values `driver_values` declares.
//! - A modifier whose op offers a driver (`Op.drivers`) has a second slot, `driver`: a pixel layer
//!   bound there sets that op's value per pixel (Epic 27, blur-radius.md), carrying the same
//!   values plus the `kind` of driver it is.
//!
//! The webview edits only through commands (rhizome decision 46).

use rhizome_core::{Edit, Node, NodeId, NodeType, On, Origin, Ref, Shape, Tree, Value, ValueSpec};
use rhizome_pom::{payload, Commands, Kinds, ObjectModel};
use serde::Deserialize;
use serde_json::{json, Value as Json};

mod level;
mod rgba;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

pub use level::{buffer_size, Level};
pub use rgba::Rgba8;

pub const EXTENSION: &str = "oblique";

/// Starts the source path of a file held in memory until a save gives it a place
/// (`pending://<kind>/<file>`).
pub const PENDING_SCHEME: &str = "pending://";

const BLEND: &[&str] = &[
    "normal",
    "multiply",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "difference",
];

/// The keys a layer's transform and props live under. A locked layer refuses `transform2d.*`;
/// the compositing props stay writable.
const TRANSFORM_AND_PROPS: &[&str] = &[
    "transform2d.position",
    "transform2d.scale",
    "transform2d.rotation",
    "label",
    "visible",
    "blendMode",
    "opacity",
    "output",
];

/// POM built-in commands that write the tree. Oblique's own commands replace them, so they refuse.
const NOT_MOVED: &[&str] = &[
    "value.set",
    "node.add",
    "edit.delete",
    "edit.duplicate",
    "edit.paste",
    "preset.apply",
    "preset.save",
    "preset.update",
    "preset.rename",
    "preset.delete",
    "preset.import",
];

const TEXT_KEYS: &[&str] = &[
    "content",
    "font",
    "fontSize",
    "tracking",
    "kerning",
    "lineHeight",
    "align",
    "fill",
    "stroke",
    "position",
];

/// One op as `list_ops` reports it (src/sidecar/opsCache.ts `OpDescriptor`).
#[derive(Clone, Debug, Deserialize)]
pub struct Op {
    pub name: String,
    /// The panel label ("Gaussian blur"), for undo step names. Optional on the wire.
    #[serde(default)]
    pub label: Option<String>,
    /// One sentence on what the op does to the picture. Optional on the wire.
    #[serde(default)]
    pub description: Option<String>,
    /// What the op is to someone browsing (`colour`, `film`): an id from the sidecar's
    /// category list. Optional on the wire.
    #[serde(default)]
    pub category: Option<String>,
    pub params: Vec<OpParam>,
    /// What a layer can drive on this op (Epic 27): each is a kind a modifier's driver may
    /// carry. Empty, and absent on the wire, for an op that offers none.
    #[serde(default)]
    pub drivers: Vec<OpDriver>,
    /// Which backend runs the op, `python` or `rust`: what the cook partitions a stack's runs
    /// on (`partitionRuns`). Absent on the wire means `python`, as `list_ops` of an older
    /// sidecar had no other.
    #[serde(default = "default_backend")]
    pub backend: String,
    /// The op draws a histogram of the picture reaching it, which a draft cook asks for
    /// (`@op(histogram=True)`, levels). Absent on the wire means it doesn't.
    #[serde(default)]
    pub histogram: bool,
}

fn default_backend() -> String {
    "python".to_string()
}

/// One driver an op offers, as `list_ops` reports it: `kind` is what the document's driver
/// binding carries (`radius`); the words are the sidecar's, for the panel.
#[derive(Clone, Debug, Deserialize)]
pub struct OpDriver {
    pub kind: String,
    /// What the picker says ("Blur follows a layer"). Optional on the wire.
    #[serde(default)]
    pub label: Option<String>,
    /// One sentence on what the driver does. Optional on the wire.
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OpParam {
    pub name: String,
    /// The panel label ("Cell size"), for undo step names. Optional on the wire.
    #[serde(default)]
    pub label: Option<String>,
    /// One sentence on what the control does. Optional on the wire.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub default: Json,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default)]
    pub choices: Vec<String>,
    /// Display labels for some of the choices, by choice. Optional on the wire.
    #[serde(default)]
    pub choice_labels: std::collections::BTreeMap<String, String>,
    /// How the param moves with the resolution level: `spatial` (a pixel distance, which the
    /// cook multiplies by the level's factor) or `none`. Absent on the wire means `none`.
    #[serde(default)]
    pub scale: Option<String>,
    /// `max` is a hard limit, refused past it, not just the slider's end. Absent on the wire
    /// means soft, which every param but one the op itself clamps (solid's opacity) wants.
    #[serde(default)]
    pub hard_max: bool,
}

/// The op catalogue: what modifier kinds exist (rhizome decision 52).
#[derive(Default)]
pub struct Catalogue(pub Vec<Op>);

/// The op catalogue as the sidecar reports it, for tools that have no window to ask:
/// `OBLIQUE_OPS` (a `list_ops` JSON file) if set, else read from the sidecar's own `OPS`
/// through `uv`. Shared by the `real_projects` test and `just docs`.
pub fn sidecar_catalogue() -> Result<Catalogue, String> {
    let text = match std::env::var("OBLIQUE_OPS") {
        Ok(path) => std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?,
        Err(_) => {
            let sidecar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sidecar");
            let out = std::process::Command::new("uv")
                .arg("run")
                .arg("--project")
                .arg(&sidecar)
                .args(["python", "-I", "-c"])
                .arg(
                    "import json, sys\nsys.path.insert(0, sys.argv[1])\nfrom ops import OPS\n\
                     print(json.dumps([o.to_dict() for o in OPS.values()]))",
                )
                .arg(&sidecar)
                .output()
                .map_err(|e| {
                    format!("uv: {e} (set OBLIQUE_OPS to a list_ops JSON file instead)")
                })?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into_owned());
            }
            String::from_utf8(out.stdout).map_err(|e| e.to_string())?
        }
    };
    let ops: Vec<Op> = serde_json::from_str(&text)
        .map_err(|e| format!("the op catalogue as list_ops JSON: {e}"))?;
    Ok(Catalogue(ops))
}

pub struct Oblique;

/// The sidecar category of an op that is a layer's source rather than a modifier.
const GENERATE: &str = "generate";

/// The node kind of a script generator (sketchbook story 1): a Python file as a pixel layer's source.
pub const SCRIPT: &str = "script";

/// The node kind of one entry in a script's sprite set (sketchbook story 2): a child of the
/// `script` node, in its `sprites` order. It names a pixel layer (a binding on its `layer` slot) or
/// a file (its `file` reference).
pub const SPRITE: &str = "sprite";

/// How many sprites the script draws before a layer's own: `Dot`, `Streak`, `Ring` and `Puff`. The
/// first of a layer's own is this index.
pub const BUILTIN_SPRITES: usize = 4;

/// A modifier's node type: `op.<name>`.
pub fn op_type(name: &str) -> String {
    format!("op.{name}")
}

/// Where an op's params live on a modifier (src/rhizome/adapter.ts `PARAM_PREFIX`).
const PARAM_PREFIX: &str = "params.";

/// An op param's value key on a modifier: `params.<name>`.
pub fn param_key(name: &str) -> String {
    format!("{PARAM_PREFIX}{name}")
}

/// An op param as a value. The sidecar's label and description come across when it has them
/// (it has no units); missing words stay unset rather than being made up.
fn param_spec(p: &OpParam) -> Option<ValueSpec> {
    let mut spec = param_value(p)?;
    if let Some(label) = &p.label {
        spec = spec.label(label);
    }
    if let Some(description) = &p.description {
        spec = spec.description(description);
    }
    if !p.choice_labels.is_empty() {
        let labels: Vec<(&str, &str)> = p
            .choice_labels
            .iter()
            // a label for a choice the param lacks is dropped, not a panic on a bad catalogue
            .filter(|(choice, _)| p.choices.contains(choice))
            .map(|(choice, label)| (choice.as_str(), label.as_str()))
            .collect();
        spec = spec.choice_labels(&labels);
    }
    Some(spec)
}

fn param_value(p: &OpParam) -> Option<ValueSpec> {
    let key = param_key(&p.name);
    let f = |d: &Json| d.as_f64().unwrap_or(0.0);
    Some(match p.kind.as_str() {
        // an op's max is the slider's end; a typed value may go past it (rhizome decision 53),
        // unless the op says `hard_max`: it clamps there itself, so the document refuses more
        // a missing end is no limit on that side; a given min always holds
        "float" => match (p.min, p.max) {
            (None, None) => ValueSpec::float_unbounded(&*key, f(&p.default)),
            (lo, hi) => {
                let spec = ValueSpec::float(
                    &*key,
                    lo.unwrap_or(-f64::MAX)..=hi.unwrap_or(f64::MAX),
                    f(&p.default),
                );
                if p.hard_max && hi.is_some() {
                    spec
                } else {
                    spec.soft_max()
                }
            }
        },
        "int" => {
            let lo = p.min.unwrap_or(i64::MIN as f64) as i64;
            let hi = p.max.unwrap_or(i64::MAX as f64) as i64;
            let spec = ValueSpec::int(&*key, lo..=hi, p.default.as_i64().unwrap_or(0));
            if p.hard_max && p.max.is_some() {
                spec
            } else {
                spec.soft_max()
            }
        }
        "bool" => ValueSpec::bool(&*key, p.default.as_bool().unwrap_or(false)),
        "enum" => {
            let choices: Vec<&str> = p.choices.iter().map(String::as_str).collect();
            let d = p
                .default
                .as_str()
                .or(choices.first().copied())
                .unwrap_or("");
            ValueSpec::choice(&*key, &choices, d)
        }
        "color" => ValueSpec::text(&*key, p.default.as_str().unwrap_or("#000000")),
        _ => return None,
    })
}

fn transform2d() -> Shape {
    Shape::record([
        ("x", Shape::Float),
        ("y", Shape::Float),
        ("scaleX", Shape::Float),
        ("scaleY", Shape::Float),
        ("rotation", Shape::Float),
    ])
}

fn point() -> Shape {
    Shape::record([("x", Shape::Float), ("y", Shape::Float)])
}

/// What every layer has (`SceneNode`).
fn layer(name: &str) -> NodeType {
    NodeType::new(name)
        .group("layer")
        .in_categories(&["layers"])
        .text("label", "")
        .described("Name", "What the layer is called in the layer list.")
        .choice("state", &["active", "locked"], "active")
        .described(
            "State",
            "A locked layer can't be moved, scaled or rotated; its look can still change.",
        )
        .choice("output", &["image", "mask", "transform", "data"], "image")
        .described(
            "Output",
            "What the layer hands on: its picture, a mask for other layers, a transform, or data.",
        )
        .bool("visible", true)
        .described("Visible", "Shows or hides the layer on the canvas.")
        .choice("blendMode", BLEND, "normal")
        .described(
            "Blend mode",
            "How the layer's colours mix with the layers beneath it.",
        )
        .float("opacity", 0.0..=1.0, 1.0)
        .described(
            "Opacity",
            "How solid the layer is, from fully see-through (0) to fully solid (1).",
        )
        // transform2d is optional in Oblique (identity when absent): split so a drag writes
        // one key, and "set" tells present from absent
        .vec2("transform2d.position", [0.0, 0.0])
        .described(
            "Position",
            "Where the layer sits, as a shift in document pixels.",
        )
        .unit("px")
        .vec2("transform2d.scale", [1.0, 1.0])
        .described(
            "Scale",
            "How much the layer is stretched across and down; 1 is its own size.",
        )
        .float_unbounded("transform2d.rotation", 0.0)
        .described(
            "Rotation",
            "How far the layer is turned around its own centre.",
        )
        .unit("rad")
        .floats("transform", &[0.0; 16])
        .described(
            "Transform",
            "A full transform handed on to other layers when the output is a transform.",
        )
        .reference("cameraId")
}

/// The values a modifier mask carries (`VectorMaskRef` less its node).
fn mask_values() -> Vec<ValueSpec> {
    vec![
        ValueSpec::text("refId", "").described("Mask layer", "Which layer shapes the mask."),
        ValueSpec::float_unbounded("featherPx", 0.0)
            .described("Feather", "Softens the mask's edge so the effect fades in.")
            .unit("px"),
        ValueSpec::float_unbounded("expand", 0.0)
            .described(
                "Expand",
                "Grows the masked area outwards, or shrinks it when negative.",
            )
            .unit("px"),
        ValueSpec::bool("invert", false)
            .described("Invert", "Swaps the masked and unmasked areas."),
        ValueSpec::shaped(
            "space",
            Shape::optional(Shape::choice(&["document", "node"])),
        )
        .described(
            "Space",
            "Whether the mask stays fixed on the document or travels with the layer.",
        ),
        ValueSpec::shaped("attachTransform", Shape::optional(transform2d())).described(
            "Attached transform",
            "Where the mask sits relative to the layer when it travels with it.",
        ),
    ]
}

/// The values a pixel layer's binding carries (`PixelMaskRef` less its layer): as the layer that
/// drives a mask (layer-as-driver.md), or the driver an op offers, which also names its `kind`
/// (Epic 27, blur-radius.md).
fn driver_values() -> Vec<ValueSpec> {
    vec![
        ValueSpec::text("refId", "").described("Mask layer", "Which layer drives the mask."),
        ValueSpec::text("kind", "").described(
            "Driver",
            "Which of the op's drivers this layer is: the setting it makes follow the layer.",
        ),
        ValueSpec::choice("channel", &["luminance", "alpha"], "luminance").described(
            "Channel",
            "What the mask reads from the layer: how light it is, or how solid.",
        ),
        ValueSpec::float("low", 0.0..=1.0, 0.0).described(
            "Low",
            "The level read from the layer that gives no effect; anything below it gives none either.",
        ),
        ValueSpec::float("high", 0.0..=1.0, 1.0).described(
            "High",
            "The level read from the layer that gives the full effect; anything above it does too.",
        ),
        ValueSpec::bool("invert", false).described(
            "Invert",
            "Swaps where the effect is strong and where it is weak.",
        ),
    ]
}

impl ObjectModel for Oblique {
    const NAME: &'static str = "Oblique";
    const EXTENSION: &'static str = EXTENSION;
    type Projection = ();
    type Context = Catalogue;

    fn kinds(k: &mut Kinds, ops: &Catalogue) {
        k.category("document", Origin::Loaded)
            .category("layers", Origin::Loaded);
        k.kind(
            NodeType::new("document")
                .label("Document")
                .summary("The canvas everything is built on: its size, background and notes.")
                .group("document")
                .in_categories(&["document"])
                .text("sceneId", "")
                .described("Scene id", "An internal id for the document; you never need to change it.")
                .vec2("documentSize", [0.0, 0.0])
                .described("Size", "The width and height of the canvas.")
                .unit("px")
                .choice("resolution", &["draft", "working", "baked"], "working")
                .described(
                    "Resolution",
                    "How much detail is shown while you work: draft is quickest, baked is full size.",
                )
                .text("note", "")
                .described("Note", "Free text kept with the document.")
                .shaped(
                    "background",
                    Shape::optional(Shape::record([
                        ("type", Shape::choice(&["color", "image"])),
                        ("color", Shape::optional(Shape::Text)),
                        ("sourcePath", Shape::optional(Shape::Text)),
                        ("sourceSize", Shape::optional(Shape::Vec2)),
                    ])),
                )
                .described("Background", "What sits behind every layer: a flat colour or an image.")
                .reference("defaultCameraId"),
        )
        .not_deletable()
        .not_duplicable()
        .max_per_parent(1);

        k.kind(
            layer("pixel")
                .label("Pixel layer")
                .summary("A picture, such as a photo you've opened.")
                .reference("source")
                .reference("generator")
                .vec2("sourceSize", [0.0, 0.0])
                .described(
                    "Source size",
                    "The width and height of the picture the layer shows.",
                )
                .unit("px")
                .bindable(driver_values()),
        );
        k.kind(
            layer("vector")
                .label("Vector layer")
                .summary("Drawn shapes with smooth edges, which can also mask other layers.")
                .shaped(
                    "paths",
                    Shape::list(Shape::record([
                        (
                            "anchors",
                            Shape::list(Shape::record([
                                ("point", point()),
                                ("handleIn", Shape::optional(point())),
                                ("handleOut", Shape::optional(point())),
                            ])),
                        ),
                        ("closed", Shape::Bool),
                    ])),
                )
                .described("Paths", "The outlines that make up the shape, point by point.")
                .choice("fillRule", &["nonzero", "evenodd"], "nonzero")
                .described(
                    "Fill rule",
                    "How overlapping outlines fill: non-zero fills them all, even-odd leaves holes where they cross.",
                )
                .choice("role", &["layer", "selection"], "layer")
                .described(
                    "Role",
                    "Whether the vector is a drawn layer or a saved selection.",
                )
                .bindable(mask_values()),
        );
        k.kind(
            layer("text")
                .label("Text layer")
                .summary("Typed words in any installed font, which can also mask other layers.")
                .text("content", "")
                .described("Content", "The words the layer shows.")
                .shaped(
                    "font",
                    Shape::record([
                        ("family", Shape::Text),
                        ("style", Shape::Text),
                        ("postscriptName", Shape::Text),
                        ("weight", Shape::Float),
                        ("italic", Shape::Bool),
                        ("category", Shape::Text),
                    ]),
                )
                .described("Font", "Which typeface the words are set in.")
                .float_unbounded("fontSize", 72.0)
                .described("Size", "How tall the letters are.")
                .unit("px")
                .float_unbounded("tracking", 0.0)
                .described(
                    "Tracking",
                    "Opens up or tightens the space between every letter, in thousandths of an em.",
                )
                .float("kerning", 0.0..=200.0, 100.0)
                .described(
                    "Kerning",
                    "How much of the font's own pair spacing is used; 100 is as the font intends.",
                )
                .float_unbounded("lineHeight", 1.2)
                .described(
                    "Line height",
                    "The space between lines, as a multiple of the font size.",
                )
                .choice("align", &["left", "center", "right"], "left")
                .described("Align", "Which edge the lines of text line up against.")
                .shaped("fill", Shape::optional(Shape::Text))
                .described(
                    "Fill",
                    "The colour inside the letters; empty leaves them unfilled.",
                )
                .shaped(
                    "stroke",
                    Shape::optional(Shape::record([
                        ("color", Shape::Text),
                        ("width", Shape::Float),
                    ])),
                )
                .described(
                    "Stroke",
                    "An outline around the letters, with its own colour and width.",
                )
                .shaped("position", point())
                .described("Text origin", "Where the text starts on the canvas.")
                .bindable(mask_values()),
        );
        for op in &ops.0 {
            // A `generate` op is a layer's source, not a modifier: nothing switches it off or
            // masks it, so its kind has neither an `enabled` value nor a `mask` slot (a command
            // that tries one is refused), and it isn't in the `modifier` group.
            let generator = op.category.as_deref() == Some(GENERATE);
            let mut t = NodeType::new(&op_type(&op.name))
                .in_categories(&["layers"])
                .group(if generator { "generator" } else { "modifier" });
            if let Some(label) = &op.label {
                t = t.label(label);
            }
            if let Some(description) = &op.description {
                t = t.summary(description);
            }
            if let Some(category) = &op.category {
                t = t.category(category);
            }
            if !generator {
                t = t
                    .bool("enabled", true)
                    .described(
                        "Enabled",
                        "Turns the effect on or off without losing its settings.",
                    )
                    .slot("mask");
                // a driver slot only on an op that offers one: binding to any other is refused
                if !op.drivers.is_empty() {
                    t = t.slot("driver");
                }
            }
            for p in &op.params {
                if let Some(spec) = param_spec(p) {
                    t = t.value(spec);
                }
            }
            k.kind(t);
        }
        // A script generator (sketchbook story 1): one fixed kind, registered here and not from the
        // catalogue, because a script's params aren't known when the model loads. Only values are
        // stored; the schema comes from describing the file each time.
        k.kind(
            NodeType::new(SCRIPT)
                .label("Script")
                .summary("A Python file that places points and lines; Oblique draws them.")
                .in_categories(&["layers"])
                .group("generator")
                .reference("file")
                .shaped(
                    "params",
                    Shape::list(Shape::record([
                        ("name", Shape::Text),
                        ("number", Shape::optional(Shape::Float)),
                        ("flag", Shape::optional(Shape::Bool)),
                        ("choice", Shape::optional(Shape::Text)),
                        ("colour", Shape::optional(Shape::Colour)),
                    ])),
                )
                .described("Params", "The script's own settings, by name.")
                .int("seed", 0..=i64::from(u32::MAX), 0)
                .described(
                    "Seed",
                    "The script's random seed: the same seed draws the same picture. Shows when the script declares it.",
                )
                .choice("units", &["mm", "px", "unit"], "mm")
                .described(
                    "Units",
                    "What the script's coordinates mean: millimetres at 300 dpi, document pixels, or 0 to 1 across the page. Shows when the script declares it.",
                )
                .colour("colour", [0.0, 0.0, 0.0, 1.0])
                .described(
                    "Colour",
                    "What a point or line without a colour of its own is drawn in. Shows when the script declares it.",
                )
                .float("lineWidth", 0.0..=1000.0, 0.3)
                .described(
                    "Line width",
                    "How wide a line without a width of its own is, in the script's units. Shows when the script declares it.",
                )
                .shaped(
                    "palette",
                    Shape::list(Shape::record([("at", Shape::Float), ("colour", Shape::Colour)])),
                )
                .described(
                    "Palette",
                    "The colours a point's value picks from: stops from 0 to 1, with the colour at each. A point with a colour of its own ignores it. Shows when the script declares it.",
                ),
        );
        // One entry of a script's sprite set: a layer's picture or an image file, stamped at each
        // point that names it. The sprite's index is its place in the script's `sprites` order,
        // after the four built-ins.
        k.kind(
            NodeType::new(SPRITE)
                .label("Sprite")
                .summary("A picture a script's points are drawn as: a layer's, or an image file's.")
                .in_categories(&["layers"])
                .group("generator")
                .text("name", "")
                .described(
                    "Name",
                    "What the sprite is called in the script's sprite list.",
                )
                .reference("file")
                .slot("layer"),
        );
    }

    /// Oblique's empty document: size 0×0 until the first import or the document setup sets
    /// it, resolution `working` (store.ts `makeEmptyScene`).
    fn seed(tx: &mut Edit<'_>, _: &Catalogue) -> rhizome_core::Result<()> {
        let doc = tx.add("/document", "document", "document")?;
        tx.set_value(doc, "sceneId", Value::Text(doc.to_string()))
    }

    fn commands(c: &mut Commands<Self>) {
        // A layer TypeScript built, on top of the stack. Its id is its name: a duplicate is
        // refused.
        c.add(
            "layer.add",
            |_| "New Layer".into(),
            |_, p| p.get("node").is_some_and(Json::is_object),
            |d, p| {
                let a: NodeArgs = payload(p)?;
                let label = format!("New {}", a.node["type"].as_str().unwrap_or("layer"));
                let (_, commit) = d.edit(&label, |tx| {
                    let at = add_layer(tx, &a.node)?;
                    let mut stack: Vec<NodeId> = stack_of(tx);
                    stack.retain(|id| *id != at);
                    stack.insert(0, at);
                    tx.set_order("/layers", "stack", stack)
                })?;
                Ok(commit.into())
            },
        );
        // Values by the node they sit on, one edit, all or nothing. A layer takes its transform and
        // props (a locked layer refuses its transform only: lock-state-machine.md); a modifier takes
        // `enabled` and its params under `modifier.set`'s rules. Same shape as POM's built-in
        // `values.set`, which this replaces. Text props go through `text.set`.
        c.add(
            "values.set",
            |_| "Set Values".into(),
            |_, p| p.get("changes").is_some_and(Json::is_array),
            |d, p| {
                let a: SetManyArgs = payload(p)?;
                let label = match a.changes.as_slice() {
                    [one] => values_label(d, one),
                    _ => "Set Values".to_string(),
                };
                let (_, commit) = d.edit(&label, |tx| {
                    for ch in &a.changes {
                        set_by_node(tx, ch)?;
                    }
                    Ok(())
                })?;
                Ok(commit.into())
            },
        );
        // Text props, with the label following the content while it's automatic.
        c.add(
            "text.set",
            |_| "Edit Text".into(),
            |_, p| p.get("patch").is_some_and(Json::is_object),
            |d, p| {
                let a: TextArgs = payload(p)?;
                let (_, commit) = d.edit("Edit Text", |tx| {
                    let at = live(tx, &a.at)?;
                    if tx.at(at).map(|n| n.type_name() != "text").unwrap_or(true) {
                        return Err(structural(format!("{} isn't a text layer", a.at)));
                    }
                    refuse_locked(tx, at)?;
                    let n = tx.at(at).expect("live");
                    let text = |k: &str| match n.value(k) {
                        Some(Value::Text(s)) => s,
                        _ => String::new(),
                    };
                    let (label, content) = (text("label"), text("content"));
                    for (k, v) in a.patch.as_object().into_iter().flatten() {
                        if !TEXT_KEYS.contains(&k.as_str()) {
                            return Err(structural(format!("`{k}` isn't a text prop")));
                        }
                        set(tx, at, k, v)?;
                    }
                    let new = a.patch.get("content").and_then(Json::as_str);
                    if let Some(new) = new.filter(|_| label == text_label(&content)) {
                        tx.set_value(at, "label", Value::Text(text_label(new)))?;
                    }
                    Ok(())
                })?;
                Ok(commit.into())
            },
        );
        // Points a pixel layer at another file. With a size that differs from the layer's it also
        // fits the transform into the old footprint and refits the node-space masks it
        // consumes (image-source.md decisions 5 and 6), all in one undo step.
        c.add(
            "layer.set_source",
            |_| "Replace Image".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("sourcePath").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: SourceArgs = payload(p)?;
                let (_, commit) = d.edit("Replace Image", |tx| set_source(tx, &a))?;
                Ok(commit.into())
            },
        );
        // A save gives a held file its place beside the project, and takes it back if the save
        // fails. The same picture under another name, so a locked layer takes it too.
        c.add(
            "layer.keep_source",
            |_| "Replace Image".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("sourcePath").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: SourceArgs = payload(p)?;
                let (_, commit) = d.edit("Replace Image", |tx| keep_source(tx, &a))?;
                Ok(commit.into())
            },
        );
        // Points a script layer at another Python file: the script node's `file` reference, as
        // `layer.add` wrote it. The path is kept as typed. One undo step; the same path is none.
        c.add(
            "layer.set_script_file",
            |_| "Relink Script".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("file").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: ScriptFileArgs = payload(p)?;
                let (_, commit) = d.edit("Relink Script", |tx| set_script_file(tx, &a))?;
                Ok(commit.into())
            },
        );
        // A script layer's sprite set (sketchbook story 2): a pixel layer's picture or an image
        // file, added last, removed or moved by index. The sprite's number in the script is its
        // index here plus the four built-ins.
        c.add(
            "layer.add_sprite",
            |_| "Add Sprite".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && (p.get("layer").is_some_and(Json::is_string)
                        != p.get("file").is_some_and(Json::is_string))
            },
            |d, p| {
                let a: SpriteAddArgs = payload(p)?;
                let (_, commit) = d.edit("Add Sprite", |tx| add_sprite(tx, &a))?;
                Ok(commit.into())
            },
        );
        c.add(
            "layer.remove_sprite",
            |_| "Remove Sprite".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string) && p.get("index").is_some_and(Json::is_u64)
            },
            |d, p| {
                let a: SpriteIndexArgs = payload(p)?;
                let (_, commit) = d.edit("Remove Sprite", |tx| {
                    let (_, sprite, _) = sprite_at(tx, &a.at, a.index)?;
                    tx.remove(sprite)
                })?;
                Ok(commit.into())
            },
        );
        // Moves a sprite to index `to` of the set, clamped to the ends, as a modifier moves. A
        // script that names its sprites by number draws something else after a move; the set is
        // the layer's, in the inspector's order.
        c.add(
            "layer.move_sprite",
            |_| "Reorder Sprites".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("index").is_some_and(Json::is_u64)
                    && p.get("to").is_some_and(Json::is_i64)
            },
            |d, p| {
                let a: SpriteMoveArgs = payload(p)?;
                let (_, commit) = d.edit("Reorder Sprites", |tx| {
                    let (script, sprite, mut order) = sprite_at(tx, &a.at, a.index)?;
                    order.retain(|id| *id != sprite);
                    let to = a.to.clamp(0, order.len() as i64) as usize;
                    order.insert(to, sprite);
                    tx.set_order(script, "sprites", order)
                })?;
                Ok(commit.into())
            },
        );
        // Deletes a layer and its modifiers. rhizome drops every binding the layer was the
        // source of (`State::forget`), so no modifier keeps a dangling mask: the rule the
        // store's `pruneMaskState` applies, written once. A locked layer may go, as today. A
        // sprite entry that named the layer goes too, so a script's set has no empty row.
        c.add(
            "layer.remove",
            |_| "Delete Layer".into(),
            |_, p| p.get("at").is_some_and(Json::is_string),
            |d, p| {
                let a: AtArgs = payload(p)?;
                let (_, commit) = d.edit("Delete Layer", |tx| {
                    let at = layer_at(tx, &a.at)?;
                    for sprite in sprites_naming(tx, at) {
                        tx.remove(sprite)?;
                    }
                    tx.remove(at)
                })?;
                Ok(commit.into())
            },
        );
        // Moves a layer to index `to` of the stack (index 0 = top) with the store's
        // `reorderNode` semantics: splice out, splice in. An index out of range is clamped to
        // the nearest end, so a stale or careless caller still moves the layer to the edge.
        // Compositing only, so a locked layer may move (lock-state-machine.md).
        c.add(
            "layer.reorder",
            |_| "Move Layer".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string) && p.get("to").is_some_and(Json::is_i64)
            },
            |d, p| {
                let a: ReorderArgs = payload(p)?;
                let (_, commit) = d.edit("Move Layer", |tx| {
                    let at = layer_at(tx, &a.at)?;
                    let mut stack = stack_of(tx);
                    let from = stack
                        .iter()
                        .position(|id| *id == at)
                        .ok_or_else(|| structural(format!("{} isn't in the stack", a.at)))?;
                    stack.remove(from);
                    let to = a.to.clamp(0, stack.len() as i64) as usize;
                    stack.insert(to, at);
                    tx.set_order("/layers", "stack", stack)
                })?;
                Ok(commit.into())
            },
        );
        // The copy of a layer, with the ids TypeScript picked (it selects the copy at once, so
        // this follows the store's own `duplicateNode`): `copyNode`'s rules, written once.
        c.add(
            "layer.duplicate",
            |_| "Duplicate Layer".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("id").is_some_and(Json::is_string)
                    && p.get("modifierIds").is_some_and(Json::is_array)
                    && p.get("maskIds").is_some_and(Json::is_array)
            },
            |d, p| {
                let a: DuplicateArgs = payload(p)?;
                let (_, commit) = d.edit("Duplicate Layer", |tx| duplicate_layer(tx, &a))?;
                Ok(commit.into())
            },
        );
        // A modifier on top of a layer's modifiers, with TypeScript's id (the caller uses it at
        // once). Every param is written explicitly, from the catalogue's default or from
        // `params` where the caller has a value of its own (Duplicate Modifier), so the row
        // names what it holds the way `layer.add`'s do. A locked layer refuses.
        c.add(
            "modifier.add",
            |_| "Add Modifier".into(),
            |_, p| {
                ["at", "id", "type"]
                    .iter()
                    .all(|k| p.get(k).is_some_and(Json::is_string))
            },
            |d, p| {
                let a: ModifierAddArgs = payload(p)?;
                let label = format!("Add {}", op_label(d.context(), &a.kind));
                let (_, commit) = d.edit(&label, |tx| add_modifier(tx, &a))?;
                Ok(commit.into())
            },
        );
        // Removes a modifier. Its mask binding goes with it; the layer that was the mask stays.
        c.add(
            "modifier.remove",
            |_| "Remove Modifier".into(),
            |_, p| p.get("at").is_some_and(Json::is_string),
            |d, p| {
                let a: AtArgs = payload(p)?;
                let (_, commit) = d.edit("Remove Modifier", |tx| {
                    let (m, layer) = modifier_at(tx, &a.at)?;
                    refuse_locked(tx, layer)?;
                    tx.remove(m)
                })?;
                Ok(commit.into())
            },
        );
        // Moves a modifier to index `to` of its layer's `modifiers` with the store's
        // `reorderModifier` semantics: splice out, splice in, clamped to the ends.
        c.add(
            "modifier.reorder",
            |_| "Move Modifier".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string) && p.get("to").is_some_and(Json::is_i64)
            },
            |d, p| {
                let a: ReorderArgs = payload(p)?;
                let (_, commit) = d.edit("Move Modifier", |tx| {
                    let (m, layer) = modifier_at(tx, &a.at)?;
                    refuse_locked(tx, layer)?;
                    let mut order = modifiers_of(tx, layer);
                    let from = order
                        .iter()
                        .position(|id| *id == m)
                        .ok_or_else(|| structural(format!("{} isn't in the order", a.at)))?;
                    order.remove(from);
                    let to = a.to.clamp(0, order.len() as i64) as usize;
                    order.insert(to, m);
                    tx.set_order(layer, "modifiers", order)
                })?;
                Ok(commit.into())
            },
        );
        // One modifier value: `enabled`, or an op param by its tree key (`params.<name>`; a bare
        // name could not tell a param called `enabled` from the switch). A value past a
        // param's max is kept (decision 53), a wrong type or one under its min is refused.
        c.add(
            "modifier.set",
            |_| "Set Modifier".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("key").is_some_and(Json::is_string)
                    && p.get("value").is_some()
            },
            |d, p| {
                let a: SetArgs = payload(p)?;
                let label = set_label(d, &a);
                let (_, commit) = d.edit(&label, |tx| set_modifier_value(tx, &a))?;
                Ok(commit.into())
            },
        );
        // Masks a modifier with a vector or text layer, replacing any mask it has. Sent again
        // with the same source and new numbers it is the edit of feather, expand or invert.
        // The mask keeps its `refId` while it lasts; a new one takes the modifier's own id.
        c.add(
            "mask.attach",
            |_| "Attach Mask".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("source").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: AttachArgs = payload(p)?;
                let (_, commit) = d.edit("Attach Mask", |tx| {
                    let (m, layer) = modifier_at(tx, &a.at)?;
                    refuse_locked(tx, layer)?;
                    let source = layer_at(tx, &a.source)?;
                    if tx.at(source).expect("live").type_name() == "pixel" {
                        return Err(structural(format!(
                            "{} is a pixel layer: it drives a mask through mask.attach_layer",
                            a.source
                        )));
                    }
                    let ref_id = mask_ref_id(tx, m);
                    let values = mask_binding(
                        ref_id,
                        [a.feather_px, a.expand],
                        a.invert,
                        a.space.as_deref(),
                        a.attach_transform.as_ref(),
                    );
                    tx.bind(m, On::slot("mask"), source, values)
                })?;
                Ok(commit.into())
            },
        );
        // "Mask from layer" (layer-as-driver.md): a pixel layer's cooked raster drives the
        // modifier's mask, read as luminance or alpha through the levels `low` and `high`, then
        // inverted or not. Replaces any mask the modifier has; sent again with the same layer and
        // new numbers it is the edit of those, so a levels scrub in a gesture is one step. A
        // layer the consumer already drives (a cycle, the consumer itself included) is refused
        // with the reason.
        c.add(
            "mask.attach_layer",
            |_| "Mask from Layer".into(),
            |_, p| {
                ["at", "source", "channel"]
                    .iter()
                    .all(|k| p.get(k).is_some_and(Json::is_string))
            },
            |d, p| {
                let a: DriverArgs = payload(p)?;
                let (_, commit) = d.edit("Mask from Layer", |tx| attach_layer(tx, &a))?;
                Ok(commit.into())
            },
        );
        // Takes the mask off a modifier. The layer that was the mask stays.
        c.add(
            "mask.detach",
            |_| "Remove Mask".into(),
            |_, p| p.get("at").is_some_and(Json::is_string),
            |d, p| {
                let a: AtArgs = payload(p)?;
                let (_, commit) = d.edit("Remove Mask", |tx| {
                    let (m, layer) = modifier_at(tx, &a.at)?;
                    refuse_locked(tx, layer)?;
                    let (source, _) = mask_of(tx, m)
                        .ok_or_else(|| structural(format!("{} has no mask", a.at)))?;
                    tx.unbind(m, On::slot("mask"), source)
                })?;
                Ok(commit.into())
            },
        );
        // "Blur follows a layer" and its kin (Epic 27, blur-radius.md): a pixel layer's cooked
        // raster sets one of the op's values per pixel, read as luminance or alpha through the
        // levels `low` and `high`, then inverted or not. `kind` is one the op offers. A modifier
        // has one driver; sent again with the same layer and new numbers it is the edit of
        // those, so a levels scrub in a gesture is one step. A layer the consumer already
        // follows, through a mask or a driver, is refused with the reason, as are a locked
        // consumer and a kind the op doesn't offer. A mask and a driver may sit on one modifier.
        c.add(
            "driver.attach",
            |_| "Follow Layer".into(),
            |_, p| {
                ["at", "kind", "source", "channel"]
                    .iter()
                    .all(|k| p.get(k).is_some_and(Json::is_string))
            },
            |d, p| {
                let a: FollowArgs = payload(p)?;
                offers_driver(d, &a.at, &a.kind)?;
                let (_, commit) = d.edit("Follow Layer", |tx| attach_driver(tx, &a))?;
                Ok(commit.into())
            },
        );
        // Takes the driver off a modifier. The layer that was driving stays.
        c.add(
            "driver.detach",
            |_| "Stop Following Layer".into(),
            |_, p| p.get("at").is_some_and(Json::is_string),
            |d, p| {
                let a: AtArgs = payload(p)?;
                let (_, commit) = d.edit("Stop Following Layer", |tx| {
                    let (m, layer) = modifier_at(tx, &a.at)?;
                    refuse_locked(tx, layer)?;
                    let (source, _) = driver_of(tx, m)
                        .ok_or_else(|| structural(format!("{} follows no layer", a.at)))?;
                    tx.unbind(m, On::slot("driver"), source)
                })?;
                Ok(commit.into())
            },
        );
        // "Follows layer" (mask-follows-node.md): `node` snapshots the consumer's current
        // transform into `attachTransform`, `document` clears it and `space`. Already in
        // that space, nothing changes and nothing is a step.
        c.add(
            "mask.set_space",
            |_| "Mask Follows Layer".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("space").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: SpaceArgs = payload(p)?;
                let (_, commit) = d.edit("Mask Follows Layer", |tx| set_mask_space(tx, &a))?;
                Ok(commit.into())
            },
        );
        // "Mask from Selection": a hidden vector layer on top of the stack, bound as the
        // modifier's mask pinned to the consumer's current transform, and the replace rule,
        // all one step. TypeScript picked the layer's id and built its paths.
        c.add(
            "mask.from_marquee",
            |_| "Mask from Selection".into(),
            |_, p| {
                ["at", "vectorId", "fillRule", "label"]
                    .iter()
                    .all(|k| p.get(k).is_some_and(Json::is_string))
                    && p.get("paths").is_some_and(Json::is_array)
            },
            |d, p| {
                let a: MarqueeArgs = payload(p)?;
                let (_, commit) = d.edit("Mask from Selection", |tx| mask_from_marquee(tx, &a))?;
                Ok(commit.into())
            },
        );
        // "Save Selection" (save-selection.md): the first half of Mask from Selection. A hidden
        // vector layer with the selection role on top of the stack, bound to nothing. TypeScript
        // picked the layer's id and built its paths.
        c.add(
            "selection.save",
            |_| "Save Selection".into(),
            |_, p| {
                ["vectorId", "fillRule", "label"]
                    .iter()
                    .all(|k| p.get(k).is_some_and(Json::is_string))
                    && p.get("paths").is_some_and(Json::is_array)
            },
            |d, p| {
                let a: SelectionArgs = payload(p)?;
                let (_, commit) = d.edit("Save Selection", |tx| save_selection(tx, &a))?;
                Ok(commit.into())
            },
        );
        // Replaces a vector layer's paths wholesale (path-editing.md): an anchor or handle drag,
        // an inserted or deleted anchor, a reordered path. One value, so inside a gesture the
        // webview's per-frame writes are latest-wins and the drag is one undo step. A locked
        // layer refuses (lock-state-machine.md); a malformed `paths` leaves the tree untouched.
        c.add(
            "vector.set_paths",
            |_| "Edit Path".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("paths").is_some_and(Json::is_array)
            },
            |d, p| {
                let a: PathsArgs = payload(p)?;
                let (_, commit) = d.edit("Edit Path", |tx| {
                    let at = vector_at(tx, &a.at)?;
                    set(tx, at, "paths", &a.paths)
                })?;
                Ok(commit.into())
            },
        );
        // A vector layer's fill rule: how overlapping paths rasterise. The same guards.
        c.add(
            "vector.set_fill_rule",
            |_| "Fill Rule".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("fillRule").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: FillRuleArgs = payload(p)?;
                let (_, commit) = d.edit("Fill Rule", |tx| {
                    let at = vector_at(tx, &a.at)?;
                    set(tx, at, "fillRule", &json!(a.fill_rule))
                })?;
                Ok(commit.into())
            },
        );
        // Convert to Outlines: the text layer becomes a vector layer in place in the stack, in one
        // step. TypeScript shapes the text and sends the resulting paths and the new id (it
        // selects the new layer at once, so this follows the store's `convertTextToOutlines`).
        c.add(
            "text.to_outlines",
            |_| "Convert to Outlines".into(),
            |_, p| {
                ["at", "id"]
                    .iter()
                    .all(|k| p.get(k).is_some_and(Json::is_string))
                    && p.get("paths").is_some_and(Json::is_array)
            },
            |d, p| {
                let a: OutlinesArgs = payload(p)?;
                let (_, commit) = d.edit("Convert to Outlines", |tx| text_to_outlines(tx, &a))?;
                Ok(commit.into())
            },
        );
        // POM's other built-ins that write the tree would bypass the rules above, so they
        // refuse: Oblique's own commands replace them. Undo, redo, the file commands, copy and
        // export stay as POM has them.
        for id in NOT_MOVED {
            c.add(
                id,
                |_| "Not on rhizome yet".into(),
                |_, _| true,
                move |_, _| Err(structural(format!("`{id}` isn't on rhizome yet")).into()),
            );
        }
        c.add(
            "document.set_size",
            |_| "Document Size".into(),
            |_, p| p.get("size").is_some_and(Json::is_array),
            |d, p| {
                let a: SizeArgs = payload(p)?;
                let (_, commit) = d.edit("Document Size", |tx| set_document_size(tx, &a.size))?;
                Ok(commit.into())
            },
        );
        // The document background (background-colour.md, background-image.md): `null` clears
        // it, a colour is `{type: "color", color}`, an image `{type: "image", sourcePath,
        // sourceSize}`. Cleared is *unset*, not a stored null, so the scene reads back with no
        // `background` key, as the store has it. The decoded bitmap is the webview's.
        c.add(
            "document.set_background",
            |_| "Background".into(),
            |_, p| p.get("background").is_some(),
            |d, p| {
                let a: BackgroundArgs = payload(p)?;
                let background = background_value(&a.background)?;
                let (_, commit) = d.edit("Background", |tx| {
                    let doc = live(tx, DOCUMENT_AT)?;
                    match &background {
                        Some(b) => set(tx, doc, "background", b),
                        None => tx.reset(doc, "background"),
                    }
                })?;
                Ok(commit.into())
            },
        );
        // The composition note (composition-note.md). An empty string clears it, which unsets
        // the value so a saved file stays clean, as `setNote('')` removes the key.
        c.add(
            "document.set_note",
            |_| "Edit Note".into(),
            |_, p| p.get("note").is_some_and(Json::is_string),
            |d, p| {
                let a: NoteArgs = payload(p)?;
                let (_, commit) = d.edit("Edit Note", |tx| {
                    let doc = live(tx, DOCUMENT_AT)?;
                    if a.note.is_empty() {
                        tx.reset(doc, "note")
                    } else {
                        tx.set_value(doc, "note", Value::Text(a.note.clone()))
                    }
                })?;
                Ok(commit.into())
            },
        );
        // Lock or unlock a layer (lock-state-machine.md). The bake is the webview's: it cooks
        // the full-resolution bitmap first and sends this once that has succeeded. Any layer
        // kind can be locked, and unlocking a locked layer is exactly what this is for, so it
        // is the one layer command that does not refuse a locked layer. Already in that state,
        // nothing changes and nothing is a step.
        c.add(
            "layer.set_state",
            |_| "Lock Layer".into(),
            |_, p| {
                p.get("at").is_some_and(Json::is_string)
                    && p.get("state").is_some_and(Json::is_string)
            },
            |d, p| {
                let a: StateArgs = payload(p)?;
                let label = if a.state == "locked" {
                    "Lock Layer"
                } else {
                    "Unlock Layer"
                };
                let (_, commit) = d.edit(label, |tx| {
                    if !["active", "locked"].contains(&a.state.as_str()) {
                        return Err(structural(format!("`{}` isn't a layer state", a.state)));
                    }
                    let at = layer_at(tx, &a.at)?;
                    tx.set_value(at, "state", Value::Choice(a.state.clone()))
                })?;
                Ok(commit.into())
            },
        );
    }
}

const DOCUMENT_AT: &str = "/document/document";

/// A background as `document.set_background` takes it, in the one shape the store writes: a
/// colour has no image fields and an image no colour, so two equal backgrounds are equal trees.
/// `None` is "no background".
fn background_value(j: &Json) -> rhizome_core::Result<Option<Json>> {
    if j.is_null() {
        return Ok(None);
    }
    let o = j
        .as_object()
        .ok_or_else(|| structural("a background is null or a record"))?;
    let only = |keys: &[&str]| -> rhizome_core::Result<()> {
        match o.keys().find(|k| !keys.contains(&k.as_str())) {
            Some(k) => Err(structural(format!(
                "a {} background has no `{k}`",
                o["type"]
            ))),
            None => Ok(()),
        }
    };
    match o.get("type").and_then(Json::as_str) {
        Some("color") => {
            only(&["type", "color"])?;
            let color = o
                .get("color")
                .and_then(Json::as_str)
                .ok_or_else(|| structural("a colour background needs a `color`"))?;
            Ok(Some(json!({"type": "color", "color": color})))
        }
        Some("image") => {
            only(&["type", "sourcePath", "sourceSize"])?;
            let path = o
                .get("sourcePath")
                .and_then(Json::as_str)
                .ok_or_else(|| structural("an image background needs a `sourcePath`"))?;
            let size = o
                .get("sourceSize")
                .and_then(Json::as_array)
                .filter(|a| {
                    a.len() == 2 && a.iter().all(|n| n.as_f64().is_some_and(f64::is_finite))
                })
                .ok_or_else(|| structural("an image background needs a two-number `sourceSize`"))?;
            Ok(Some(
                json!({"type": "image", "sourcePath": path, "sourceSize": size}),
            ))
        }
        _ => Err(structural("a background is a `color` or an `image`")),
    }
}

#[derive(Deserialize)]
struct BackgroundArgs {
    background: Json,
}

#[derive(Deserialize)]
struct NoteArgs {
    note: String,
}

#[derive(Deserialize)]
struct StateArgs {
    at: String,
    state: String,
}

#[derive(Deserialize)]
struct NodeArgs {
    node: Json,
}

#[derive(Deserialize)]
struct SetArgs {
    at: String,
    key: String,
    value: Json,
}

#[derive(Deserialize)]
struct SetManyArgs {
    changes: Vec<SetArgs>,
}

#[derive(Deserialize)]
struct TextArgs {
    at: String,
    patch: Json,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceArgs {
    at: String,
    source_path: String,
    source_size: Option<[f64; 2]>,
}

#[derive(Deserialize)]
struct ScriptFileArgs {
    at: String,
    file: String,
}

#[derive(Deserialize)]
struct SpriteAddArgs {
    at: String,
    #[serde(default)]
    layer: Option<String>,
    #[serde(default)]
    file: Option<String>,
}

#[derive(Deserialize)]
struct SpriteIndexArgs {
    at: String,
    index: usize,
}

#[derive(Deserialize)]
struct SpriteMoveArgs {
    at: String,
    index: usize,
    to: i64,
}

#[derive(Deserialize)]
struct AtArgs {
    at: String,
}

#[derive(Deserialize)]
struct ReorderArgs {
    at: String,
    to: i64,
}

/// `modifier_ids[i]` and `mask_ids[i]` belong to the original's i-th modifier; a modifier
/// with no mask has `null` for its mask id.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DuplicateArgs {
    at: String,
    id: String,
    modifier_ids: Vec<String>,
    mask_ids: Vec<Option<String>>,
    /// The id of the copy's generator, when the original has one (Epic 30).
    #[serde(default)]
    generator_id: Option<String>,
}

#[derive(Deserialize)]
struct ModifierAddArgs {
    at: String,
    id: String,
    #[serde(rename = "type")]
    kind: String,
    /// Param values by param name that differ from the catalogue's defaults.
    #[serde(default)]
    params: serde_json::Map<String, Json>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachArgs {
    at: String,
    source: String,
    feather_px: f64,
    expand: f64,
    invert: bool,
    space: Option<String>,
    attach_transform: Option<Json>,
}

#[derive(Deserialize)]
struct DriverArgs {
    at: String,
    source: String,
    channel: String,
    low: f64,
    high: f64,
    invert: bool,
}

#[derive(Deserialize)]
struct FollowArgs {
    at: String,
    kind: String,
    source: String,
    channel: String,
    low: f64,
    high: f64,
    invert: bool,
}

#[derive(Deserialize)]
struct SpaceArgs {
    at: String,
    space: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarqueeArgs {
    at: String,
    vector_id: String,
    paths: Json,
    fill_rule: String,
    label: String,
    feather_px: f64,
    expand: f64,
    invert: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectionArgs {
    vector_id: String,
    paths: Json,
    fill_rule: String,
    label: String,
}

#[derive(Deserialize)]
struct PathsArgs {
    at: String,
    paths: Json,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FillRuleArgs {
    at: String,
    fill_rule: String,
}

#[derive(Deserialize)]
struct OutlinesArgs {
    at: String,
    id: String,
    paths: Json,
}

#[derive(Deserialize)]
struct SizeArgs {
    size: Json,
}

/// store.ts `textLabel`: the first non-blank line, trimmed and cut to 32 characters with a
/// trailing `…`, or `Text`.
pub fn text_label(content: &str) -> String {
    let Some(line) = content.split('\n').map(str::trim).find(|l| !l.is_empty()) else {
        return "Text".into();
    };
    let chars: Vec<char> = line.chars().collect();
    if chars.len() > 32 {
        format!("{}…", chars[..32].iter().collect::<String>())
    } else {
        line.to_string()
    }
}

fn structural(m: impl Into<String>) -> rhizome_core::Error {
    rhizome_core::Error::Structural(m.into())
}

fn live(tx: &Edit<'_>, at: &str) -> rhizome_core::Result<NodeId> {
    tx.at(at)
        .map(|n| n.id())
        .ok_or_else(|| rhizome_core::Error::NotFound(at.into()))
}

fn refuse_locked(tx: &Edit<'_>, at: NodeId) -> rhizome_core::Result<()> {
    let n = tx.at(at).expect("live");
    if n.value("state") == Some(Value::Choice("locked".into())) {
        return Err(structural(format!("{} is locked", n.path())));
    }
    Ok(())
}

/// The layer at `at`: a pixel, vector or text node directly under `/layers`. The layer
/// commands refuse anything else, so none of them reaches a modifier (story 4's) or the document.
fn layer_at(tx: &Edit<'_>, at: &str) -> rhizome_core::Result<NodeId> {
    let id = live(tx, at)?;
    let n = tx.at(id).expect("live");
    let under_layers = n
        .parent()
        .is_some_and(|p| p.path().to_string() == "/layers");
    if !under_layers || !["pixel", "vector", "text"].contains(&n.type_name()) {
        return Err(structural(format!("{at} isn't a layer")));
    }
    Ok(id)
}

/// A `Transform2D` (src/scene/types.ts): `(x, y)` is the translation of the node's source box,
/// which scales and rotates about its own centre. Public so the render and raster crates read
/// layers' placements as this one type; it (de)serialises as the scene's camelCase JSON.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transform2D {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    /// Radians.
    pub rotation: f64,
}

impl Transform2D {
    /// A layer's placement as its node stores it: `transform2d.position`, `.scale` and
    /// `.rotation`. `None` when the node stores none of the three (it sits unplaced); when it
    /// stores any, the others read as the identity (position 0,0, scale 1,1, rotation 0).
    pub fn from_node(n: &Node<'_>) -> Option<Transform2D> {
        let vec2 = |key: &str| match n.value(key) {
            Some(Value::Vec2(v)) => Some(v),
            _ => None,
        };
        let stored = [
            "transform2d.position",
            "transform2d.scale",
            "transform2d.rotation",
        ]
        .iter()
        .any(|k| n.is_set(k));
        stored.then(|| {
            let [x, y] = vec2("transform2d.position").unwrap_or([0.0, 0.0]);
            let [scale_x, scale_y] = vec2("transform2d.scale").unwrap_or([1.0, 1.0]);
            let rotation = match n.value("transform2d.rotation") {
                Some(Value::Float(f)) => f,
                Some(Value::Int(i)) => i as f64,
                _ => 0.0,
            };
            Transform2D {
                x,
                y,
                scale_x,
                scale_y,
                rotation,
            }
        })
    }

    fn from_json(j: &Json) -> Option<Transform2D> {
        let f = |k: &str| j.get(k).and_then(Json::as_f64);
        Some(Transform2D {
            x: f("x")?,
            y: f("y")?,
            scale_x: f("scaleX")?,
            scale_y: f("scaleY")?,
            rotation: f("rotation")?,
        })
    }

    fn to_json(self) -> Json {
        json!({
            "x": self.x, "y": self.y,
            "scaleX": self.scale_x, "scaleY": self.scale_y,
            "rotation": self.rotation,
        })
    }
}

/// `-1` for a negative scale, else `1` (a zero scale reads as unflipped).
fn sign_of(n: f64) -> f64 {
    if n < 0.0 {
        -1.0
    } else {
        1.0
    }
}

/// The transform that makes a new source of `new_size` fit uniformly inside the old footprint
/// (`old_size` scaled by `old`), centred on the old centre. Rotation and flip signs survive. A
/// collapsed old footprint (a zero scale) has no box to fit: the scale is kept and only the
/// centre is preserved. Ported from `fitReplacedTransform` (src/scene/sourceFit.ts).
fn fit_replaced_transform(old: Transform2D, old_size: [f64; 2], new_size: [f64; 2]) -> Transform2D {
    let [w0, h0] = old_size;
    let [w1, h1] = new_size;
    let footprint_w = w0 * old.scale_x.abs();
    let footprint_h = h0 * old.scale_y.abs();
    let fits = footprint_w > 0.0 && footprint_h > 0.0 && w1 > 0.0 && h1 > 0.0;
    let s = fits.then(|| (footprint_w / w1).min(footprint_h / h1));
    Transform2D {
        x: old.x + w0 / 2.0 - w1 / 2.0,
        y: old.y + h0 / 2.0 - h1 / 2.0,
        scale_x: s.map_or(old.scale_x, |s| s * sign_of(old.scale_x)),
        scale_y: s.map_or(old.scale_y, |s| s * sign_of(old.scale_y)),
        rotation: old.rotation,
    }
}

/// A node-space mask's `attachTransform` after its consumer's source was replaced: the
/// snapshot's rotation and centre are kept and each axis scales by the node's own scale ratio,
/// so the mask covers the same canvas region as before. Ported from `refitAttachTransform`
/// (src/scene/sourceFit.ts), where the algebra is derived.
fn refit_attach_transform(
    attach: Transform2D,
    old_node: Transform2D,
    new_node: Transform2D,
    old_size: [f64; 2],
    new_size: [f64; 2],
) -> Transform2D {
    let ratio = |old: f64, new: f64| if old == 0.0 { 1.0 } else { new / old };
    Transform2D {
        x: attach.x + old_size[0] / 2.0 - new_size[0] / 2.0,
        y: attach.y + old_size[1] / 2.0 - new_size[1] / 2.0,
        scale_x: attach.scale_x * ratio(old_node.scale_x, new_node.scale_x),
        scale_y: attach.scale_y * ratio(old_node.scale_y, new_node.scale_y),
        rotation: attach.rotation,
    }
}

/// The keys a modifier mask binding carries: a shape's (`mask_values`) and a driver layer's
/// (`driver_values`). A binding has only its own kind's; the others read as absent.
const MASK_KEYS: [&str; 9] = [
    "refId",
    "featherPx",
    "expand",
    "invert",
    "space",
    "attachTransform",
    "channel",
    "low",
    "high",
];

/// The keys a modifier's driver binding carries (`driver_values` less `refId`).
const DRIVER_KEYS: [&str; 5] = ["kind", "channel", "low", "high", "invert"];

/// `document.set_size` (layer-overflow.md): the size, and in the same undo step each text or
/// vector layer's transform, so the layer stays where it was on the page. Such a layer's
/// logical frame is the page, and it turns and scales about the page's centre: when the centre
/// moves from `c` to `c'`, a layer with rotation and scale `M` keeps every pixel in place with
/// `t' = t + (I − M)(c − c')`. A node-pinned mask's `attachTransform` is a transform in the same
/// frame and takes the same step. An unmoved layer (`M = I`) is left as it is, and pixel layers
/// don't follow the page at all, except a generator layer, whose `sourceSize` is the page.
///
/// Locked layers take the step too (Georg, 2026-11-21): their bake is drawn at the rect it was
/// baked over inside the page's frame, so without it a rotated or scaled one would shift. This is
/// the one write to a locked layer's transform; `values.set` still refuses one by hand
/// (lock-state-machine.md), and the webview follows it through its resize-only placement
/// (`keepLockedInPlace`).
fn set_document_size(tx: &mut Edit<'_>, size: &Json) -> rhizome_core::Result<()> {
    let doc = live(tx, DOCUMENT_AT)?;
    let size_of = |tx: &Edit<'_>| match tx.at(doc).expect("live").value("documentSize") {
        Some(Value::Vec2(v)) => v,
        _ => [0.0, 0.0],
    };
    let old = size_of(tx);
    set(tx, doc, "documentSize", size)?;
    let new = size_of(tx);
    if new == old {
        return Ok(());
    }
    // c − c': the old page centre less the new one
    let shift = [(old[0] - new[0]) / 2.0, (old[1] - new[1]) / 2.0];

    for layer in stack_of(tx) {
        let n = tx.at(layer).expect("live");
        // a generator layer's page is the document's too (Epic 30): it follows like text and vector
        let generated = n.type_name() == "pixel" && generator_of(tx, layer).is_some();
        if !generated && !["vector", "text"].contains(&n.type_name()) {
            continue;
        }
        if generated {
            tx.set_value(layer, "sourceSize", Value::Vec2(new))?;
        }
        let n = tx.at(layer).expect("live");
        // node-pinned masks this layer consumes, read before anything is written
        let mut refits = vec![];
        for modifier in n.order("modifiers") {
            for b in modifier.bindings() {
                if *b.on != On::slot("mask")
                    || b.value("space") != Some(Value::Shaped(json!("node")))
                {
                    continue;
                }
                let Some(Value::Shaped(j)) = b.value("attachTransform") else {
                    continue;
                };
                let Some(attach) = Transform2D::from_json(&j).and_then(|a| kept_in_place(a, shift))
                else {
                    continue;
                };
                let values: Vec<(&'static str, Value)> = MASK_KEYS
                    .iter()
                    .filter_map(|k| Some((*k, b.value(k)?)))
                    .map(|(k, v)| {
                        if k == "attachTransform" {
                            (k, Value::Shaped(attach.to_json()))
                        } else {
                            (k, v)
                        }
                    })
                    .collect();
                refits.push((modifier.id(), b.source.id(), values));
            }
        }
        if let Some(p) = kept_in_place(placement_of(tx, layer), shift) {
            tx.set_value(layer, "transform2d.position", Value::Vec2([p.x, p.y]))?;
            tx.set_value(
                layer,
                "transform2d.scale",
                Value::Vec2([p.scale_x, p.scale_y]),
            )?;
            tx.set_value(layer, "transform2d.rotation", Value::Float(p.rotation))?;
        }
        for (modifier, source, values) in refits {
            tx.bind(modifier, On::slot("mask"), source, values)?;
        }
    }
    Ok(())
}

/// `p` with its translation stepped by `(I − M)·shift`, `M` being its rotation and scale
/// (`localToDocMatrix`'s linear part: scale first, then rotate). `None` when that step is zero,
/// as it is for any transform without rotation or scale.
fn kept_in_place(p: Transform2D, shift: [f64; 2]) -> Option<Transform2D> {
    let (sin, cos) = p.rotation.sin_cos();
    let mx = cos * p.scale_x * shift[0] - sin * p.scale_y * shift[1];
    let my = sin * p.scale_x * shift[0] + cos * p.scale_y * shift[1];
    let (dx, dy) = (shift[0] - mx, shift[1] - my);
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    Some(Transform2D {
        x: p.x + dx,
        y: p.y + dy,
        ..p
    })
}

/// `layer.keep_source`: the path alone, and only to or from a held file.
fn keep_source(tx: &mut Edit<'_>, a: &SourceArgs) -> rhizome_core::Result<()> {
    let at = layer_at(tx, &a.at)?;
    let held = |path: &str| path.starts_with(PENDING_SCHEME);
    let was = tx
        .at(at)
        .and_then(|n| n.reference("source"))
        .and_then(|r| r.file.as_deref())
        .map(held);
    if was.is_none_or(|was| was == held(&a.source_path)) {
        return Err(structural(format!("{} has no held file to move", a.at)));
    }
    tx.set_ref(at, "source", Ref::file(&a.source_path))
}

/// `layer.set_source`: the path always; with a different size, the fit and the mask refits.
fn set_source(tx: &mut Edit<'_>, a: &SourceArgs) -> rhizome_core::Result<()> {
    let at = live(tx, &a.at)?;
    if tx.at(at).map(|n| n.type_name() != "pixel").unwrap_or(true) {
        return Err(structural(format!("{} isn't a pixel layer", a.at)));
    }
    if generator_of(tx, at).is_some() {
        return Err(structural(format!(
            "{} is a generator layer: it has no image to replace",
            a.at
        )));
    }
    refuse_locked(tx, at)?;

    let n = tx.at(at).expect("live");
    let old_size = match n.value("sourceSize") {
        Some(Value::Vec2(v)) => v,
        _ => [0.0, 0.0],
    };
    // an unset transform reads as its defaults: the identity
    let pair = |key: &str, default: [f64; 2]| match n.value(key) {
        Some(Value::Vec2(v)) => v,
        _ => default,
    };
    let [x, y] = pair("transform2d.position", [0.0, 0.0]);
    let [scale_x, scale_y] = pair("transform2d.scale", [1.0, 1.0]);
    let rotation = match n.value("transform2d.rotation") {
        Some(Value::Float(r)) => r,
        _ => 0.0,
    };
    let old = Transform2D {
        x,
        y,
        scale_x,
        scale_y,
        rotation,
    };

    // Node-space masks this layer consumes: each modifier's mask binding that follows the
    // layer and holds its snapshot. Collected first, written after.
    struct Refit {
        modifier: NodeId,
        source: NodeId,
        values: Vec<(&'static str, Value)>,
        attach: Transform2D,
    }
    let mut refits = vec![];
    for modifier in n.order("modifiers") {
        for b in modifier.bindings() {
            if *b.on != On::slot("mask") {
                continue;
            }
            if b.value("space") != Some(Value::Shaped(json!("node"))) {
                continue;
            }
            let Some(Value::Shaped(j)) = b.value("attachTransform") else {
                continue;
            };
            let Some(attach) = Transform2D::from_json(&j) else {
                continue;
            };
            refits.push(Refit {
                modifier: modifier.id(),
                source: b.source.id(),
                values: MASK_KEYS
                    .iter()
                    .filter_map(|k| Some((*k, b.value(k)?)))
                    .collect(),
                attach,
            });
        }
    }

    tx.set_ref(at, "source", Ref::file(&a.source_path))?;
    let Some(new_size) = a.source_size.filter(|s| *s != old_size) else {
        return Ok(());
    };
    let new = fit_replaced_transform(old, old_size, new_size);
    tx.set_value(at, "sourceSize", Value::Vec2(new_size))?;
    tx.set_value(at, "transform2d.position", Value::Vec2([new.x, new.y]))?;
    tx.set_value(
        at,
        "transform2d.scale",
        Value::Vec2([new.scale_x, new.scale_y]),
    )?;
    tx.set_value(at, "transform2d.rotation", Value::Float(new.rotation))?;
    for r in refits {
        let attach = refit_attach_transform(r.attach, old, new, old_size, new_size);
        let values = r.values.into_iter().map(|(k, v)| {
            if k == "attachTransform" {
                (k, Value::Shaped(attach.to_json()))
            } else {
                (k, v)
            }
        });
        tx.bind(r.modifier, On::slot("mask"), r.source, values)?;
    }
    Ok(())
}

/// `layer.set_script_file`: the script node's `file` reference, on a layer whose generator is a
/// script and that isn't locked. A blank path is refused: a script layer always names a file.
fn set_script_file(tx: &mut Edit<'_>, a: &ScriptFileArgs) -> rhizome_core::Result<()> {
    let at = live(tx, &a.at)?;
    if tx.at(at).map(|n| n.type_name() != "pixel").unwrap_or(true) {
        return Err(structural(format!("{} isn't a pixel layer", a.at)));
    }
    let script = generator_of(tx, at)
        .filter(|g| tx.at(*g).is_some_and(|n| n.type_name() == SCRIPT))
        .ok_or_else(|| structural(format!("{} isn't a script layer", a.at)))?;
    refuse_locked(tx, at)?;
    if a.file.trim().is_empty() {
        return Err(structural("a script layer needs a file"));
    }
    tx.set_ref(script, "file", Ref::file(&a.file))
}

/// A palette a script's values can be read through: two stops or more, each at 0 to 1, in order.
/// The shape (a list of `at` and `colour` records) is checked by the value itself.
fn check_palette(j: &Json) -> rhizome_core::Result<()> {
    let stops = j.as_array().map(Vec::as_slice).unwrap_or_default();
    if stops.len() < 2 {
        return Err(structural("A palette needs at least two stops."));
    }
    let mut last = 0.0;
    for stop in stops {
        let at = stop.get("at").and_then(Json::as_f64).unwrap_or(f64::NAN);
        if !(0.0..=1.0).contains(&at) {
            return Err(structural("A palette stop has to sit between 0 and 1."));
        }
        if at < last {
            return Err(structural(
                "Palette stops have to run in order, from 0 at the start to 1 at the end.",
            ));
        }
        last = at;
    }
    Ok(())
}

fn layer_label(tx: &Edit<'_>, id: NodeId) -> String {
    match tx.at(id).and_then(|n| n.value("label")) {
        Some(Value::Text(l)) if !l.is_empty() => l,
        _ => tx.at(id).map(|n| n.name().to_string()).unwrap_or_default(),
    }
}

/// The `script` node of a script layer at `at` that isn't locked, with its layer.
fn script_to_edit(tx: &Edit<'_>, at: &str) -> rhizome_core::Result<(NodeId, NodeId)> {
    let layer = live(tx, at)?;
    if tx
        .at(layer)
        .map(|n| n.type_name() != "pixel")
        .unwrap_or(true)
    {
        return Err(structural(format!("{at} isn't a pixel layer")));
    }
    let script = generator_of(tx, layer)
        .filter(|g| tx.at(*g).is_some_and(|n| n.type_name() == SCRIPT))
        .ok_or_else(|| structural(format!("{at} isn't a script layer")))?;
    refuse_locked(tx, layer)?;
    Ok((layer, script))
}

/// `layer.add_sprite`: one `sprite` child of the script node, last in its `sprites` order.
fn add_sprite(tx: &mut Edit<'_>, a: &SpriteAddArgs) -> rhizome_core::Result<()> {
    let (layer, script) = script_to_edit(tx, &a.at)?;
    match (&a.layer, &a.file) {
        (Some(source), None) => {
            let source = live(tx, source)?;
            let label = layer_label(tx, source);
            let n = tx.at(source).expect("live");
            let under_layers = n
                .parent()
                .is_some_and(|p| p.path().to_string() == "/layers");
            if !under_layers || n.type_name() != "pixel" {
                return Err(structural(format!(
                    "“{label}” isn't a pixel layer, so it can't be a sprite."
                )));
            }
            if let Some(why) = sprite_refusal(tx, layer, source) {
                return Err(structural(why));
            }
            let sprite = tx.add_unique(script, SPRITE, "sprite")?;
            tx.set_value(sprite, "name", Value::Text(label))?;
            tx.bind(
                sprite,
                On::slot("layer"),
                source,
                Vec::<(&str, Value)>::new(),
            )?;
            append_sprite(tx, script, sprite)
        }
        (None, Some(file)) => {
            if file.trim().is_empty() {
                return Err(structural("A sprite file needs a path."));
            }
            let sprite = tx.add_unique(script, SPRITE, "sprite")?;
            let base = file.rsplit(['/', '\\']).next().unwrap_or(file);
            tx.set_value(sprite, "name", Value::Text(base.to_string()))?;
            tx.set_ref(sprite, "file", Ref::file(file))?;
            append_sprite(tx, script, sprite)
        }
        _ => Err(structural("A sprite is one layer or one file, not both.")),
    }
}

fn append_sprite(tx: &mut Edit<'_>, script: NodeId, sprite: NodeId) -> rhizome_core::Result<()> {
    let mut order = sprites_in_order(tx, script);
    order.push(sprite);
    tx.set_order(script, "sprites", order)
}

/// A script node's sprites, in set order.
fn sprites_in_order(tx: &Edit<'_>, script: NodeId) -> Vec<NodeId> {
    tx.at(script)
        .map(|n| n.order("sprites").iter().map(|s| s.id()).collect())
        .unwrap_or_default()
}

/// The sprite at `index` of the script layer at `at`, with its script node and the whole order.
fn sprite_at(
    tx: &Edit<'_>,
    at: &str,
    index: usize,
) -> rhizome_core::Result<(NodeId, NodeId, Vec<NodeId>)> {
    let (_, script) = script_to_edit(tx, at)?;
    let order = sprites_in_order(tx, script);
    let sprite = *order.get(index).ok_or_else(|| {
        structural(format!(
            "{at} has {} sprites of its own, so there is no number {index}",
            order.len()
        ))
    })?;
    Ok((script, sprite, order))
}

/// Why `sprite` can't be in `script_layer`'s sprite set, if it can't: it is the script layer, or
/// it already reads it, directly or through the layers it reads. The same walk as a mask's driver
/// (`cycle_between`), which counts sprite edges through `drivers_of`, so story 3's geometry inputs
/// extend one function.
fn sprite_refusal(tx: &Edit<'_>, script_layer: NodeId, sprite: NodeId) -> Option<String> {
    let name = |id| layer_label(tx, id);
    cycle_between(tx, script_layer, sprite, |sprite, script| {
        format!("“{sprite}” already reads “{script}”, so it can't be one of its sprites.")
    })
    .map(|why| match why {
        Cycle::Itself => format!("“{}” can't use itself as a sprite.", name(script_layer)),
        Cycle::Through(text) => text,
    })
}

/// The sprite entries, on any script layer, that name `layer` as their picture.
fn sprites_naming(tx: &Edit<'_>, layer: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    for consumer in stack_of(tx) {
        let Some(n) = tx.at(consumer) else { continue };
        let Some(script) = n.resolve("generator").filter(|g| g.type_name() == SCRIPT) else {
            continue;
        };
        for sprite in script.order("sprites") {
            if sprite
                .bindings()
                .iter()
                .any(|b| *b.on == On::slot("layer") && b.source.id() == layer)
            {
                out.push(sprite.id());
            }
        }
    }
    out
}

/// What a layer's copy takes from the original besides its own identity.
const NOT_COPIED: [&str; 5] = [
    "label",
    "state",
    "transform2d.position",
    "transform2d.scale",
    "transform2d.rotation",
];

/// A modifier of the original, read out before the copy is written.
struct ModifierCopy {
    type_name: String,
    id: String,
    values: Vec<(String, Value)>,
    /// The mask binding: its source, and its values with the new `refId` already in.
    mask: Option<(NodeId, Vec<(&'static str, Value)>)>,
    /// The driver binding: its source and values, copied as they are (it has no ref to renew).
    driver: Option<(NodeId, Vec<(&'static str, Value)>)>,
}

/// A sprite entry read for a duplicate: written again under the copy's own script node.
struct SpriteCopy {
    name: String,
    values: Vec<(String, Value)>,
    file: Option<Ref>,
    layer: Option<NodeId>,
}

/// `layer.duplicate`: `copyNode` (src/scene/store.ts) in the tree. Label `"<label> copy"`,
/// active and never locked, the transform the original's exactly (an unmoved original reads as
/// the identity; the copy sits in place, triage 14), modifiers copied under fresh ids, each mask binding copied onto the
/// copy's modifier with the same source and values under a fresh `refId`, and the copy
/// inserted directly above the original.
fn duplicate_layer(tx: &mut Edit<'_>, a: &DuplicateArgs) -> rhizome_core::Result<()> {
    let src = layer_at(tx, &a.at)?;
    let stack = stack_of(tx);
    let index = stack
        .iter()
        .position(|id| *id == src)
        .ok_or_else(|| structural(format!("{} isn't in the stack", a.at)))?;

    // Everything is read first and written after: `tx.at` borrows the tree.
    let n = tx.at(src).expect("live");
    let modifiers = n.order("modifiers");
    if a.modifier_ids.len() != modifiers.len() || a.mask_ids.len() != modifiers.len() {
        return Err(structural(format!(
            "{} has {} modifiers, but {} ids and {} mask ids came",
            a.at,
            modifiers.len(),
            a.modifier_ids.len(),
            a.mask_ids.len()
        )));
    }
    let kind = n.type_name().to_string();
    let values: Vec<(String, Value)> = n
        .stored_values()
        .filter(|(k, _)| !NOT_COPIED.contains(k))
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    let refs: Vec<(String, Ref)> = n
        .node_type()
        .map(|t| t.refs().to_vec())
        .unwrap_or_default()
        .into_iter()
        // the copy's generator is a child of its own, not the original's (below)
        .filter(|k| k.as_str() != "generator")
        .filter_map(|k| Some((k.clone(), n.reference(&k)?.clone())))
        .collect();
    let generator = match n.resolve("generator") {
        None => None,
        Some(g) => {
            let id = a.generator_id.clone().ok_or_else(|| {
                structural(format!(
                    "{} has a generator, but no generator id came",
                    a.at
                ))
            })?;
            Some((
                g.type_name().to_string(),
                id,
                g.stored_values()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect::<Vec<_>>(),
                // a script's `file`: only values were copied, which is right for an op child alone
                g.node_type()
                    .map(|t| t.refs().to_vec())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|k| Some((k.clone(), g.reference(&k)?.clone())))
                    .collect::<Vec<_>>(),
                // a script's sprite set (sketchbook story 2): each entry as it is, in order
                g.order("sprites")
                    .iter()
                    .map(|sp| SpriteCopy {
                        name: sp.name().to_string(),
                        values: sp
                            .stored_values()
                            .map(|(k, v)| (k.to_string(), v.clone()))
                            .collect(),
                        file: sp.reference("file").cloned(),
                        layer: sp
                            .bindings()
                            .into_iter()
                            .find(|b| *b.on == On::slot("layer"))
                            .map(|b| b.source.id()),
                    })
                    .collect::<Vec<_>>(),
            ))
        }
    };
    let label = match n.value("label") {
        Some(Value::Text(s)) => s,
        _ => String::new(),
    };
    let pair = |key: &str, default: [f64; 2]| match n.value(key) {
        Some(Value::Vec2(v)) => v,
        _ => default,
    };
    let [x, y] = pair("transform2d.position", [0.0, 0.0]);
    let scale = pair("transform2d.scale", [1.0, 1.0]);
    let rotation = match n.value("transform2d.rotation") {
        Some(Value::Float(r)) => r,
        _ => 0.0,
    };
    let mut copies = vec![];
    for (i, m) in modifiers.iter().enumerate() {
        let mask = match m.bindings().into_iter().find(|b| *b.on == On::slot("mask")) {
            None => None,
            Some(b) => {
                let ref_id = a.mask_ids[i].clone().ok_or_else(|| {
                    structural(format!(
                        "{}: a masked modifier came with no mask id",
                        m.path()
                    ))
                })?;
                let values = MASK_KEYS
                    .iter()
                    .filter_map(|k| {
                        let v = if *k == "refId" {
                            Value::Text(ref_id.clone())
                        } else {
                            b.value(k)?
                        };
                        Some((*k, v))
                    })
                    .collect();
                Some((b.source.id(), values))
            }
        };
        let driver = m
            .bindings()
            .into_iter()
            .find(|b| *b.on == On::slot("driver"))
            .map(|b| {
                let values = DRIVER_KEYS
                    .iter()
                    .filter_map(|k| Some((*k, b.value(k)?)))
                    .collect();
                (b.source.id(), values)
            });
        copies.push(ModifierCopy {
            type_name: m.type_name().to_string(),
            id: a.modifier_ids[i].clone(),
            values: m
                .stored_values()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            mask,
            driver,
        });
    }

    let copy = tx.add("/layers", &kind, &a.id)?;
    for (k, v) in values {
        tx.set_value(copy, &k, v)?;
    }
    for (k, r) in refs {
        tx.set_ref(copy, k.as_str(), r)?;
    }
    if let Some((type_name, id, values, child_refs, sprites)) = generator {
        let child = tx.add(copy, &type_name, &id)?;
        for (k, v) in values {
            tx.set_value(child, &k, v)?;
        }
        for (k, r) in child_refs {
            tx.set_ref(child, k.as_str(), r)?;
        }
        let mut set_order = vec![];
        for sp in sprites {
            let node = tx.add(child, SPRITE, &sp.name)?;
            for (k, v) in sp.values {
                tx.set_value(node, &k, v)?;
            }
            if let Some(r) = sp.file {
                tx.set_ref(node, "file", r)?;
            }
            if let Some(source) = sp.layer {
                tx.bind(node, On::slot("layer"), source, Vec::<(&str, Value)>::new())?;
            }
            set_order.push(node);
        }
        if !set_order.is_empty() {
            tx.set_order(child, "sprites", set_order)?;
        }
        tx.set_ref(copy, "generator", Ref::here(child))?;
    }
    tx.set_value(copy, "label", Value::Text(format!("{label} copy")))?;
    tx.set_value(copy, "state", Value::Choice("active".into()))?;
    tx.set_value(copy, "transform2d.position", Value::Vec2([x, y]))?;
    tx.set_value(copy, "transform2d.scale", Value::Vec2(scale))?;
    tx.set_value(copy, "transform2d.rotation", Value::Float(rotation))?;

    let mut order = vec![];
    for m in copies {
        let node = tx.add(copy, &m.type_name, &m.id)?;
        order.push(node);
        for (k, v) in m.values {
            tx.set_value(node, &k, v)?;
        }
        if let Some((source, values)) = m.mask {
            tx.bind(node, On::slot("mask"), source, values)?;
        }
        if let Some((source, values)) = m.driver {
            tx.bind(node, On::slot("driver"), source, values)?;
        }
    }
    if !order.is_empty() {
        tx.set_order(copy, "modifiers", order)?;
    }
    let mut stack = stack;
    stack.insert(index, copy);
    tx.set_order("/layers", "stack", stack)
}

// ---- modifiers and masks ----

/// The panel label of an op, for undo step names: the catalogue's, else its name made
/// readable (`gaussian_blur` -> `Gaussian blur`).
fn op_label(cx: &Catalogue, name: &str) -> String {
    let label =
        cx.0.iter()
            .find(|o| o.name == name)
            .and_then(|o| o.label.clone());
    label.unwrap_or_else(|| readable(name))
}

fn readable(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// The undo step name of a `values.set` with one change: a script's values by the control's
/// name, anything else by its key.
fn values_label(d: &rhizome_pom::Document<Oblique>, ch: &SetArgs) -> String {
    let script = d
        .tree()
        .at(ch.at.as_str())
        .is_some_and(|n| n.type_name() == SCRIPT);
    let name = match ch.key.as_str() {
        "seed" if script => "Seed",
        "units" if script => "Units",
        "colour" if script => "Colour",
        "lineWidth" if script => "Line Width",
        "palette" if script => "Palette",
        "params" if script => "Script Setting",
        key => key,
    };
    format!("Set {name}")
}

/// The undo step name of a `modifier.set`: "Enable Modifier", "Disable Modifier" or
/// "Set <param label>".
fn set_label(d: &rhizome_pom::Document<Oblique>, a: &SetArgs) -> String {
    if a.key == "enabled" {
        let on = a.value.as_bool().unwrap_or(true);
        return if on {
            "Enable Modifier"
        } else {
            "Disable Modifier"
        }
        .into();
    }
    let Some(param) = a.key.strip_prefix(PARAM_PREFIX) else {
        return "Set Modifier".into();
    };
    let op = d
        .tree()
        .at(a.at.as_str())
        .map(|n| n.type_name().trim_start_matches("op.").to_string());
    let label = op.and_then(|op| {
        d.context()
            .0
            .iter()
            .find(|o| o.name == op)
            .and_then(|o| o.params.iter().find(|p| p.name == param))
            .and_then(|p| p.label.clone())
    });
    format!("Set {}", label.unwrap_or_else(|| readable(param)))
}

/// The modifier at `at` and the layer it belongs to. The modifier commands refuse anything
/// else, so none of them reaches a layer (story 3's) or the document.
fn modifier_at(tx: &Edit<'_>, at: &str) -> rhizome_core::Result<(NodeId, NodeId)> {
    let id = live(tx, at)?;
    let n = tx.at(id).expect("live");
    let layer = n.parent().filter(|p| {
        ["pixel", "vector", "text"].contains(&p.type_name())
            && p.parent()
                .is_some_and(|g| g.path().to_string() == "/layers")
    });
    match layer {
        Some(l) if n.type_name().starts_with("op.") => Ok((id, l.id())),
        _ => Err(structural(format!("{at} isn't a modifier"))),
    }
}

/// One modifier value, as `modifier.set` and `values.set` take it: `enabled`, or an op param by its
/// tree key. Refused when the modifier's layer is locked. A value past a param's max is kept
/// (decision 53), a wrong type or one under its min is refused, by the schema.
fn set_modifier_value(tx: &mut Edit<'_>, a: &SetArgs) -> rhizome_core::Result<()> {
    let (m, layer) = modifier_at(tx, &a.at)?;
    refuse_locked(tx, layer)?;
    if a.key != "enabled" && !a.key.starts_with(PARAM_PREFIX) {
        return Err(structural(format!("`{}` isn't a modifier value", a.key)));
    }
    set(tx, m, &a.key, &a.value)
}

/// The values a script node takes through `values.set`.
const SCRIPT_KEYS: [&str; 6] = ["params", "seed", "units", "colour", "lineWidth", "palette"];

/// The layer a script node is the generator of, when `at` is a script node.
fn script_layer(tx: &Edit<'_>, at: NodeId) -> Option<NodeId> {
    let n = tx.at(at)?;
    if n.type_name() != SCRIPT {
        return None;
    }
    let p = n.parent()?;
    (p.type_name() == "pixel" && p.parent()?.path().to_string() == "/layers").then(|| p.id())
}

/// One change of `values.set`, routed by the node it names.
fn set_by_node(tx: &mut Edit<'_>, ch: &SetArgs) -> rhizome_core::Result<()> {
    let at = live(tx, &ch.at)?;
    if layer_at(tx, &ch.at).is_ok() {
        if TRANSFORM_AND_PROPS.contains(&ch.key.as_str()) {
            // compositing-only props stay writable on a locked layer (lock-state-machine.md);
            // only the transform is guarded
            if ch.key.starts_with("transform2d.") {
                refuse_locked(tx, at)?;
            }
            return set(tx, at, &ch.key, &ch.value);
        }
        if TEXT_KEYS.contains(&ch.key.as_str()) {
            return Err(structural(format!(
                "`{}` is a text prop: use text.set",
                ch.key
            )));
        }
    } else if modifier_at(tx, &ch.at).is_ok() {
        return set_modifier_value(tx, ch);
    } else if let Some(layer) = script_layer(tx, at) {
        // a script's own values: `params` as the whole list in one change, so a slider drag is
        // one undo step, and the node's seed, units, colour and line width
        if !SCRIPT_KEYS.contains(&ch.key.as_str()) {
            return Err(structural(format!("`{}` isn't a script value", ch.key)));
        }
        refuse_locked(tx, layer)?;
        if ch.key == "palette" {
            check_palette(&ch.value)?;
        }
        return set(tx, at, &ch.key, &ch.value);
    }
    Err(structural(format!(
        "{}: `{}` can't be set with values.set",
        ch.at, ch.key
    )))
}

fn modifiers_of(tx: &Edit<'_>, layer: NodeId) -> Vec<NodeId> {
    tx.at(layer)
        .map(|l| l.order("modifiers").iter().map(|n| n.id()).collect())
        .unwrap_or_default()
}

/// `modifier.add`: the modifier last in its layer's order, every param written.
fn add_modifier(tx: &mut Edit<'_>, a: &ModifierAddArgs) -> rhizome_core::Result<()> {
    let layer = layer_at(tx, &a.at)?;
    refuse_locked(tx, layer)?;
    let m = tx.add(layer, &op_type(&a.kind), &a.id)?;
    let defaults: Vec<(String, Value)> = tx
        .at(m)
        .and_then(|n| n.node_type().map(|t| t.values().to_vec()))
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.key.starts_with(PARAM_PREFIX))
        .map(|s| (s.key, s.default))
        .collect();
    tx.set_value(m, "enabled", Value::Bool(true))?;
    for (key, default) in defaults {
        tx.set_value(m, &key, default)?;
    }
    for (name, v) in &a.params {
        set(tx, m, &param_key(name), v)?;
    }
    let mut order = modifiers_of(tx, layer);
    order.push(m);
    tx.set_order(layer, "modifiers", order)
}

/// A generator layer's generator: the child of the layer named by `generator.id`, of the op's own
/// kind (`op.<name>`), every param written (the catalogue's default, or the value `params` carries)
/// as `modifier.add` writes a modifier's. The layer's `generator` reference points at it. It is not
/// in the layer's `modifiers` order.
fn add_generator(tx: &mut Edit<'_>, layer: NodeId, g: &Json) -> rhizome_core::Result<()> {
    let id = g["id"]
        .as_str()
        .ok_or_else(|| structural("a generator without an id"))?;
    if g["kind"] == SCRIPT {
        // `{"id", "kind": "script", "file", "seed"}`: the file as a reference. No value is
        // stored until it is set (a payload's `seed` is), so the script's own defaults apply.
        let child = tx.add(layer, SCRIPT, id)?;
        if let Some(seed) = g.get("seed").filter(|s| !s.is_null()) {
            set(tx, child, "seed", seed)?;
        }
        tx.set_ref(child, "file", Ref::file(g["file"].as_str().unwrap_or("")))?;
        return tx.set_ref(layer, "generator", Ref::here(child));
    }
    let kind = g["op"].as_str().unwrap_or("");
    let child = tx.add(layer, &op_type(kind), id)?;
    let defaults: Vec<(String, Value)> = tx
        .at(child)
        .and_then(|n| n.node_type().map(|t| t.values().to_vec()))
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.key.starts_with(PARAM_PREFIX))
        .map(|s| (s.key, s.default))
        .collect();
    for (key, default) in defaults {
        tx.set_value(child, &key, default)?;
    }
    for (name, v) in g["params"].as_object().into_iter().flatten() {
        set(tx, child, &param_key(name), v)?;
    }
    tx.set_ref(layer, "generator", Ref::here(child))
}

/// The generator child of a layer, when it has one that still exists.
fn generator_of(tx: &Edit<'_>, layer: NodeId) -> Option<NodeId> {
    tx.at(layer)?.resolve("generator").map(|g| g.id())
}

/// A modifier's mask: its source layer and the `refId` it carries, if it has one.
fn mask_of(tx: &Edit<'_>, modifier: NodeId) -> Option<(NodeId, Option<String>)> {
    let n = tx.at(modifier)?;
    let b = n
        .bindings()
        .into_iter()
        .find(|b| *b.on == On::slot("mask"))?;
    let ref_id = match b.value("refId") {
        Some(Value::Text(s)) if !s.is_empty() => Some(s),
        _ => None,
    };
    Some((b.source.id(), ref_id))
}

/// The `refId` a mask on `modifier` goes by: the one it has, else the modifier's own id, which
/// no other mask can share. The store picks the same (`setModifierVectorMask`), so the two
/// agree on an id neither was told.
fn mask_ref_id(tx: &Edit<'_>, modifier: NodeId) -> String {
    mask_of(tx, modifier)
        .and_then(|(_, r)| r)
        .unwrap_or_else(|| tx.at(modifier).expect("live").name().to_string())
}

/// The values a mask binding carries (`mask_values`). `space` and `attachTransform` are left
/// out for a document-space mask, which reads as unset.
fn mask_binding(
    ref_id: String,
    [feather_px, expand]: [f64; 2],
    invert: bool,
    space: Option<&str>,
    attach: Option<&Json>,
) -> Vec<(&'static str, Value)> {
    let mut values = vec![
        ("refId", Value::Text(ref_id)),
        ("featherPx", Value::Float(feather_px)),
        ("expand", Value::Float(expand)),
        ("invert", Value::Bool(invert)),
    ];
    if let Some(space) = space {
        values.push(("space", Value::Shaped(json!(space))));
    }
    if let Some(attach) = attach.filter(|a| !a.is_null()) {
        values.push(("attachTransform", Value::Shaped(attach.clone())));
    }
    values
}

/// A layer's transform; an unmoved layer reads as the identity.
fn placement_of(tx: &Edit<'_>, layer: NodeId) -> Transform2D {
    let n = tx.at(layer).expect("live");
    let pair = |key: &str, default: [f64; 2]| match n.value(key) {
        Some(Value::Vec2(v)) => v,
        _ => default,
    };
    let [x, y] = pair("transform2d.position", [0.0, 0.0]);
    let [scale_x, scale_y] = pair("transform2d.scale", [1.0, 1.0]);
    let rotation = match n.value("transform2d.rotation") {
        Some(Value::Float(r)) => r,
        _ => 0.0,
    };
    Transform2D {
        x,
        y,
        scale_x,
        scale_y,
        rotation,
    }
}

/// `mask.set_space`.
fn set_mask_space(tx: &mut Edit<'_>, a: &SpaceArgs) -> rhizome_core::Result<()> {
    let (m, layer) = modifier_at(tx, &a.at)?;
    refuse_locked(tx, layer)?;
    if !["document", "node"].contains(&a.space.as_str()) {
        return Err(structural(format!("`{}` isn't a mask space", a.space)));
    }
    let n = tx.at(m).expect("live");
    let b = n
        .bindings()
        .into_iter()
        .find(|b| *b.on == On::slot("mask"))
        .ok_or_else(|| structural(format!("{} has no mask", a.at)))?;
    if b.source.type_name() == "pixel" {
        return Err(structural(format!(
            "{}'s mask is driven by a layer, which is always placed on the document",
            a.at
        )));
    }
    let following = b.value("space") == Some(Value::Shaped(json!("node")));
    if following == (a.space == "node") {
        return Ok(());
    }
    let number = |k: &str| match b.value(k) {
        Some(Value::Float(f)) => f,
        _ => 0.0,
    };
    let (source, feather_px, expand) = (b.source.id(), number("featherPx"), number("expand"));
    let invert = b.value("invert") == Some(Value::Bool(true));
    let ref_id = mask_ref_id(tx, m);
    let attach = (a.space == "node").then(|| placement_of(tx, layer).to_json());
    let values = mask_binding(
        ref_id,
        [feather_px, expand],
        invert,
        attach.as_ref().map(|_| "node"),
        attach.as_ref(),
    );
    tx.bind(m, On::slot("mask"), source, values)
}

/// The pixel layers whose cooked raster `layer`'s cook reads: the drivers of its modifiers'
/// masks (layer-as-driver.md) and the layers its modifiers' drivers follow (Epic 27).
/// `pixelDriversOf` in src/scene/maskInputs.ts is the twin.
pub fn drivers_of(tx: &Edit<'_>, layer: NodeId) -> Vec<NodeId> {
    tx.at(layer)
        .map(|n| drivers_in_node(&n, false))
        .unwrap_or_default()
}

/// [`drivers_of`] on an open document's tree, for a reader with no edit in hand (the cook).
pub fn drivers_in(tree: &Tree, layer: NodeId) -> Vec<NodeId> {
    tree.get(layer)
        .map(|n| drivers_in_node(&n, false))
        .unwrap_or_default()
}

/// [`drivers_in`] for the enabled modifiers only: the layers a cook of `layer` reads, as
/// `fullResDriverRasters` (src/cook/cook.ts) walks them. A disabled modifier counts for a cycle
/// check (enabling it must not close one) but costs the cook nothing.
pub fn enabled_drivers_in(tree: &Tree, layer: NodeId) -> Vec<NodeId> {
    tree.get(layer)
        .map(|n| drivers_in_node(&n, true))
        .unwrap_or_default()
}

fn drivers_in_node(n: &Node<'_>, enabled_only: bool) -> Vec<NodeId> {
    let mut out = vec![];
    for m in n.order("modifiers") {
        if enabled_only && m.value("enabled") != Some(Value::Bool(true)) {
            continue;
        }
        for b in m.bindings() {
            let id = b.source.id();
            let reads = *b.on == On::slot("mask") || *b.on == On::slot("driver");
            if reads && b.source.type_name() == "pixel" && !out.contains(&id) {
                out.push(id);
            }
        }
    }
    // a script layer reads the layers in its sprite set (sketchbook story 2). This is the one
    // place a layer's inputs are listed for a cycle check: story 3 adds geometry inputs here.
    for id in sprite_layers_of(n) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The pixel layers a script layer's sprite set names, in set order, without repeats.
fn sprite_layers_of(layer: &Node<'_>) -> Vec<NodeId> {
    let mut out = vec![];
    let Some(script) = layer
        .resolve("generator")
        .filter(|g| g.type_name() == SCRIPT)
    else {
        return out;
    };
    for sprite in script.order("sprites") {
        for b in sprite.bindings() {
            let id = b.source.id();
            if *b.on == On::slot("layer") && b.source.type_name() == "pixel" && !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// Why `driver` can't drive a mask on one of `consumer`'s modifiers, if it can't: it is the
/// consumer, or its own look already depends on the consumer, directly or through other
/// drivers. `driverRefusal` (src/scene/maskInputs.ts) gives the panel the same answer.
fn driver_refusal(tx: &Edit<'_>, consumer: NodeId, driver: NodeId) -> Option<String> {
    cycle_between(tx, consumer, driver, |driver, consumer| {
        format!("“{driver}” already takes a mask from “{consumer}”, so it can't drive one there.")
    })
    .map(|why| match why {
        Cycle::Itself => "A layer can't drive a mask on its own modifiers.".to_string(),
        Cycle::Through(text) => text,
    })
}

/// What stops `driver` being followed by `consumer`'s modifier: the same as for a mask, worded
/// for a driver. Mask and driver edges both count (`drivers_of`).
fn follow_refusal(tx: &Edit<'_>, consumer: NodeId, driver: NodeId) -> Option<String> {
    cycle_between(tx, consumer, driver, |driver, consumer| {
        format!(
            "“{driver}” already takes its look from “{consumer}”, so “{consumer}” can't follow it."
        )
    })
    .map(|why| match why {
        Cycle::Itself => "A layer can't drive its own modifiers.".to_string(),
        Cycle::Through(text) => text,
    })
}

enum Cycle {
    Itself,
    Through(String),
}

fn cycle_between(
    tx: &Edit<'_>,
    consumer: NodeId,
    driver: NodeId,
    through: impl Fn(&str, &str) -> String,
) -> Option<Cycle> {
    let label = |id: NodeId| match tx.at(id).and_then(|n| n.value("label")) {
        Some(Value::Text(l)) => l,
        _ => String::new(),
    };
    if consumer == driver {
        return Some(Cycle::Itself);
    }
    let mut seen = vec![driver];
    let mut stack = vec![driver];
    while let Some(id) = stack.pop() {
        for d in drivers_of(tx, id) {
            if d == consumer {
                return Some(Cycle::Through(through(&label(driver), &label(consumer))));
            }
            if !seen.contains(&d) {
                seen.push(d);
                stack.push(d);
            }
        }
    }
    None
}

/// `mask.attach_layer`.
fn attach_layer(tx: &mut Edit<'_>, a: &DriverArgs) -> rhizome_core::Result<()> {
    let (m, layer) = modifier_at(tx, &a.at)?;
    refuse_locked(tx, layer)?;
    let source = layer_at(tx, &a.source)?;
    if tx.at(source).expect("live").type_name() != "pixel" {
        return Err(structural(format!("{} isn't a pixel layer", a.source)));
    }
    if let Some(why) = driver_refusal(tx, layer, source) {
        return Err(structural(why));
    }
    let ref_id = mask_ref_id(tx, m);
    tx.bind(
        m,
        On::slot("mask"),
        source,
        [
            ("refId", Value::Text(ref_id)),
            ("channel", Value::Choice(a.channel.clone())),
            ("low", Value::Float(a.low)),
            ("high", Value::Float(a.high)),
            ("invert", Value::Bool(a.invert)),
        ],
    )
}

/// A modifier's driver: its source layer and the `kind` it carries, if it has one.
fn driver_of(tx: &Edit<'_>, modifier: NodeId) -> Option<(NodeId, String)> {
    let n = tx.at(modifier)?;
    let b = n
        .bindings()
        .into_iter()
        .find(|b| *b.on == On::slot("driver"))?;
    let kind = match b.value("kind") {
        Some(Value::Text(k)) => k,
        _ => String::new(),
    };
    Some((b.source.id(), kind))
}

/// Refuses a driver `kind` the modifier at `at` doesn't offer, naming the op. The catalogue
/// is the op's home backend's own list (`list_ops`), so the words and the kinds are the
/// sidecar's. An `at` that isn't a modifier is left to the edit, which says so.
fn offers_driver(
    d: &rhizome_pom::Document<Oblique>,
    at: &str,
    kind: &str,
) -> rhizome_pom::Result<()> {
    let Some(n) = d.tree().at(at) else {
        return Ok(());
    };
    let Some(name) = n.type_name().strip_prefix("op.") else {
        return Ok(());
    };
    let op = d.context().0.iter().find(|o| o.name == name);
    if op.is_some_and(|o| o.drivers.iter().any(|x| x.kind == kind)) {
        return Ok(());
    }
    let what = op_label(d.context(), name);
    Err(structural(format!("{what} offers no driver called “{kind}”.")).into())
}

/// `driver.attach`.
fn attach_driver(tx: &mut Edit<'_>, a: &FollowArgs) -> rhizome_core::Result<()> {
    let (m, layer) = modifier_at(tx, &a.at)?;
    refuse_locked(tx, layer)?;
    let source = layer_at(tx, &a.source)?;
    if tx.at(source).expect("live").type_name() != "pixel" {
        return Err(structural(format!("{} isn't a pixel layer", a.source)));
    }
    if let Some(why) = follow_refusal(tx, layer, source) {
        return Err(structural(why));
    }
    tx.bind(
        m,
        On::slot("driver"),
        source,
        [
            ("kind", Value::Text(a.kind.clone())),
            ("channel", Value::Choice(a.channel.clone())),
            ("low", Value::Float(a.low)),
            ("high", Value::Float(a.high)),
            ("invert", Value::Bool(a.invert)),
        ],
    )
}

/// A selection node: marked with the selection role, or (a document from before the role)
/// labelled the way `mask.from_marquee` labelled them. No upgrade on open: this is the one
/// place the fallback lives. TypeScript's twin is `isSelectionNode` (src/scene/types.ts).
fn is_selection(n: &Node<'_>) -> bool {
    n.value("role") == Some(Value::Choice("selection".into()))
        || matches!(n.value("label"), Some(Value::Text(l)) if l.starts_with("Selection ("))
}

/// The hidden selection layer both `mask.from_marquee` and `selection.save` make: a vector
/// layer with the selection role, off, at the top of the stack.
fn add_selection_layer(
    tx: &mut Edit<'_>,
    id: &str,
    paths: &Json,
    fill_rule: &str,
    label: &str,
) -> rhizome_core::Result<NodeId> {
    let v = tx.add("/layers", "vector", id)?;
    set(tx, v, "label", &json!(label))?;
    set(tx, v, "visible", &json!(false))?;
    set(tx, v, "paths", paths)?;
    set(tx, v, "fillRule", &json!(fill_rule))?;
    set(tx, v, "role", &json!("selection"))?;
    let mut stack = stack_of(tx);
    stack.retain(|x| *x != v);
    stack.insert(0, v);
    tx.set_order("/layers", "stack", stack)?;
    Ok(v)
}

/// `selection.save`.
fn save_selection(tx: &mut Edit<'_>, a: &SelectionArgs) -> rhizome_core::Result<()> {
    add_selection_layer(tx, &a.vector_id, &a.paths, &a.fill_rule, &a.label)?;
    Ok(())
}

/// `mask.from_marquee`.
fn mask_from_marquee(tx: &mut Edit<'_>, a: &MarqueeArgs) -> rhizome_core::Result<()> {
    let (m, layer) = modifier_at(tx, &a.at)?;
    refuse_locked(tx, layer)?;
    // what the mask pointed at before, read first: the replace rule needs it
    let previous = mask_of(tx, m).map(|(source, _)| source);
    let ref_id = mask_ref_id(tx, m);
    let consumer = placement_of(tx, layer);

    let v = add_selection_layer(tx, &a.vector_id, &a.paths, &a.fill_rule, &a.label)?;

    // a selection made on the image belongs to the image (mask-follows-node.md)
    let values = mask_binding(
        ref_id,
        [a.feather_px, a.expand],
        a.invert,
        Some("node"),
        Some(&consumer.to_json()),
    );
    tx.bind(m, On::slot("mask"), v, values)?;

    // The replace rule: the previous source goes when it is a selection of ours (not a
    // layer the user made) and nothing else uses it.
    if let Some(prev) = previous.filter(|p| *p != v && *p != layer) {
        let n = tx.at(prev).expect("live");
        if is_selection(&n) && n.bound_to().is_empty() {
            tx.remove(prev)?;
        }
    }
    Ok(())
}

// ---- vectors and text ----

/// The vector layer at `at`, unlocked: what the path commands write to.
fn vector_at(tx: &Edit<'_>, at: &str) -> rhizome_core::Result<NodeId> {
    let id = layer_at(tx, at)?;
    if tx.at(id).expect("live").type_name() != "vector" {
        return Err(structural(format!("{at} isn't a vector layer")));
    }
    refuse_locked(tx, id)?;
    Ok(id)
}

/// What Convert to Outlines carries from the text layer to the vector layer, besides the
/// modifiers: the compositing props and the transform. Read as stored, so a text layer that was
/// never moved gives a vector layer that was never moved (the store carries `transform2d` only
/// when it is set). The 3D `transform` and `cameraId` are not carried, as in the store.
const OUTLINE_CARRIED: [&str; 8] = [
    "label",
    "output",
    "visible",
    "blendMode",
    "opacity",
    "transform2d.position",
    "transform2d.scale",
    "transform2d.rotation",
];

/// `text.to_outlines`: `convertTextToOutlines` (src/scene/store.ts) in the tree. The vector
/// layer takes the text layer's place in the stack. Its modifiers are moved over, not copied,
/// so they keep their ids and their own mask bindings (a binding is stored on its target). Every
/// binding sourced from the text layer is re-bound to the vector layer with the same values;
/// bindings are keyed by the source's node id, so removing the text layer would otherwise drop
/// them.
fn text_to_outlines(tx: &mut Edit<'_>, a: &OutlinesArgs) -> rhizome_core::Result<()> {
    let text = layer_at(tx, &a.at)?;
    if tx.at(text).expect("live").type_name() != "text" {
        return Err(structural(format!("{} isn't a text layer", a.at)));
    }
    refuse_locked(tx, text)?;
    let stack = stack_of(tx);
    let index = stack
        .iter()
        .position(|id| *id == text)
        .ok_or_else(|| structural(format!("{} isn't in the stack", a.at)))?;

    // Everything is read first and written after: `tx.at` borrows the tree.
    let n = tx.at(text).expect("live");
    let carried: Vec<(String, Value)> = n
        .stored_values()
        .filter(|(k, _)| OUTLINE_CARRIED.contains(k))
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    let modifiers: Vec<NodeId> = n.order("modifiers").iter().map(|m| m.id()).collect();
    // the bindings this layer is the source of: (target, slot or key, values)
    let mut repointed = vec![];
    for b in n.bound_to() {
        let values: Vec<(&'static str, Value)> = MASK_KEYS
            .iter()
            .filter_map(|k| Some((*k, b.value(k)?)))
            .collect();
        repointed.push((b.target.id(), b.on.clone(), values));
    }

    let v = tx.add("/layers", "vector", &a.id)?;
    for (k, value) in carried {
        tx.set_value(v, &k, value)?;
    }
    tx.set_value(v, "state", Value::Choice("active".into()))?;
    set(tx, v, "paths", &a.paths)?;
    set(tx, v, "fillRule", &json!("nonzero"))?;

    for m in &modifiers {
        tx.move_to(*m, v)?;
    }
    if !modifiers.is_empty() {
        tx.set_order(v, "modifiers", modifiers)?;
    }
    for (target, on, values) in repointed {
        tx.unbind(target, on.clone(), text)?;
        tx.bind(target, on, v, values)?;
    }

    let mut stack = stack;
    stack[index] = v;
    tx.set_order("/layers", "stack", stack)?;
    tx.remove(text)
}

fn stack_of(tx: &Edit<'_>) -> Vec<NodeId> {
    tx.at("/layers")
        .map(|l| l.order("stack").iter().map(|n| n.id()).collect())
        .unwrap_or_default()
}

fn set(tx: &mut Edit<'_>, at: NodeId, key: &str, j: &Json) -> rhizome_core::Result<()> {
    let n = tx.at(at).expect("live");
    let kind = n
        .node_type()
        .and_then(|t| t.values().iter().find(|s| s.key == key).map(|s| s.kind))
        .ok_or_else(|| structural(format!("{}: no value `{key}`", n.path())))?;
    let v = Value::from_json(kind, j)
        .ok_or_else(|| structural(format!("{}: `{key}` = {j} doesn't fit", n.path())))?;
    tx.set_value(at, key, v)
}

/// Writes an Oblique `SceneNode` (JSON) as a layer under `/layers`, named by its id, with its
/// modifiers.
pub fn add_layer(tx: &mut Edit<'_>, n: &Json) -> rhizome_core::Result<NodeId> {
    let id = n["id"]
        .as_str()
        .ok_or_else(|| structural("a layer without an id"))?;
    let kind = n["type"].as_str().unwrap_or("");
    if !["pixel", "vector", "text"].contains(&kind) {
        return Err(structural(format!(
            "{id}: no `{kind}` layers on rhizome yet"
        )));
    }
    let at = tx.add("/layers", kind, id)?;
    for key in [
        "label",
        "state",
        "output",
        "visible",
        "blendMode",
        "opacity",
    ] {
        set(tx, at, key, &n[key])?;
    }
    if let Some(t) = n.get("transform2d").filter(|t| t.is_object()) {
        set(tx, at, "transform2d.position", &json!([t["x"], t["y"]]))?;
        set(
            tx,
            at,
            "transform2d.scale",
            &json!([t["scaleX"], t["scaleY"]]),
        )?;
        set(tx, at, "transform2d.rotation", &t["rotation"])?;
    }
    if let Some(m) = n.get("transform").filter(|m| m.is_array()) {
        set(tx, at, "transform", m)?;
    }
    match kind {
        "pixel" => {
            // a generator layer's source is its generator, not a file: no `source` ref
            match n.get("generator").filter(|g| g.is_object()) {
                Some(g) => add_generator(tx, at, g)?,
                None => {
                    let path = n["sourcePath"].as_str().unwrap_or("");
                    tx.set_ref(at, "source", Ref::file(path))?;
                }
            }
            set(tx, at, "sourceSize", &n["sourceSize"])?;
        }
        "vector" => {
            set(tx, at, "paths", &n["paths"])?;
            set(tx, at, "fillRule", &n["fillRule"])?;
            if n["role"] == "selection" {
                set(tx, at, "role", &n["role"])?;
            }
        }
        _ => {
            for key in TEXT_KEYS {
                set(tx, at, key, &n[*key])?;
            }
        }
    }
    let mut order = vec![];
    for m in n["modifiers"].as_array().into_iter().flatten() {
        let mid = m["id"]
            .as_str()
            .ok_or_else(|| structural("a modifier without an id"))?;
        let op = m["type"].as_str().unwrap_or("");
        let mat = tx.add(at, &op_type(op), mid)?;
        order.push(mat);
        set(tx, mat, "enabled", &m["enabled"])?;
        for (k, v) in m["params"].as_object().into_iter().flatten() {
            set(tx, mat, &param_key(k), v)?;
        }
    }
    if !order.is_empty() {
        tx.set_order(at, "modifiers", order)?;
    }
    Ok(at)
}
