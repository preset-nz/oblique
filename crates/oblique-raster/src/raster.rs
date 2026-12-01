//! The four rasterisers the cook injects (`CookDeps`, `src/cook/cook.ts`), on `tiny-skia`.
//!
//! Each builds the same matrix chain the TypeScript builds on its canvas context (in f64, with
//! [`multiply_matrix`] standing in for `ctx.transform`'s append-on-the-right), turns it into one
//! `tiny_skia::Transform` at the end, and fills or strokes the path under it, so a stroke's width
//! is in path space and scales with the matrix, as `lineWidth` does on a canvas.

use serde::Deserialize;
use tiny_skia::{
    BlendMode, ColorU8, FillRule as SkFillRule, FilterQuality, LineCap, LineJoin, Paint, Pattern,
    Pixmap, PremultipliedColorU8, Rect, SpreadMode, Stroke, Transform,
};

use crate::colour::parse_colour;
use crate::mask::{box_blur_mask, invert_mask, pixel_mask_plane, PixelMaskRef};
use crate::matrix::{
    doc_to_local_matrix, driver_to_target_matrix, local_to_doc_matrix, multiply_matrix, Matrix2D,
    IDENTITY,
};
use crate::paths::{build_path, path_commands_for};
use crate::{FillRule, Plane, Point, RasterError, RasterRect, Rgba8, Transform2D, VectorPath};

fn sk_transform(m: &Matrix2D) -> Transform {
    // Canvas [a, b, c, d, e, f]; tiny-skia from_row(sx, ky, kx, sy, tx, ty).
    Transform::from_row(
        m[0] as f32,
        m[1] as f32,
        m[2] as f32,
        m[3] as f32,
        m[4] as f32,
        m[5] as f32,
    )
}

fn sk_fill_rule(rule: FillRule) -> SkFillRule {
    match rule {
        FillRule::Nonzero => SkFillRule::Winding,
        FillRule::Evenodd => SkFillRule::EvenOdd,
    }
}

fn new_pixmap(width: u32, height: u32) -> Result<Pixmap, RasterError> {
    Pixmap::new(width, height).ok_or(RasterError::Size { width, height })
}

fn paint_of(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint.anti_alias = true;
    paint
}

/// `tiny-skia` holds premultiplied RGBA8; `getImageData` gives straight. Fully transparent
/// pixels come out as zeros, and a colour channel never exceeds 255 (the render crate's
/// `fs_straight`, in integer arithmetic).
fn straight_rgba(pixmap: &Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let a = p.alpha();
        if a == 0 {
            out.extend([0, 0, 0, 0]);
            continue;
        }
        let un = |c: u8| ((c as f64 * 255.0 / a as f64) + 0.5).floor().min(255.0) as u8;
        out.extend([un(p.red()), un(p.green()), un(p.blue()), a]);
    }
    out
}

fn alpha_plane(pixmap: &Pixmap) -> Vec<u8> {
    pixmap.pixels().iter().map(|p| p.alpha()).collect()
}

/// `ctx.setTransform(factor, 0, 0, factor, 0, 0)`, then `ctx.translate(-rect origin)`, which is
/// skipped at the origin so a layer on the page draws exactly the calls it always did.
fn factor_and_rect(factor: f64, rect: &RasterRect) -> Matrix2D {
    let m = [factor, 0.0, 0.0, factor, 0.0, 0.0];
    if rect.x != 0.0 || rect.y != 0.0 {
        multiply_matrix(&m, &[1.0, 0.0, 0.0, 1.0, -rect.x, -rect.y])
    } else {
        m
    }
}

// ---------------------------------------------------------------- vector layers

/// `rasterizeVector`'s arguments (`src/scene/vectorRasterize.ts`): `paths` over `rect` (the
/// node's raster rect) at the cook target `width` x `height` (the rect's size times the level
/// factor), so a document-space point `p` lands at target pixel `(p - rect origin) * factor`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorRaster {
    pub paths: Vec<VectorPath>,
    pub fill_rule: FillRule,
    pub rect: RasterRect,
    pub width: u32,
    pub height: u32,
    pub factor: f64,
}

/// White fill on transparent: the alpha channel carries coverage. `output` decides image or mask
/// interpretation later; the raster itself never changes.
pub fn rasterize_vector(input: &VectorRaster) -> Result<Rgba8, RasterError> {
    let mut pixmap = new_pixmap(input.width, input.height)?;
    let m = factor_and_rect(input.factor, &input.rect);
    if let Some(path) = build_path(&path_commands_for(&input.paths)) {
        pixmap.fill_path(
            &path,
            &paint_of(255, 255, 255, 255),
            sk_fill_rule(input.fill_rule),
            sk_transform(&m),
            None,
        );
    }
    Ok(Rgba8 {
        width: input.width,
        height: input.height,
        data: straight_rgba(&pixmap),
    })
}

// ---------------------------------------------------------------- text layers

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct TextStroke {
    /// A CSS colour string.
    pub color: String,
    /// Document px, centred on the outline.
    pub width: f64,
}

/// The parts of a `TextNode` the fill reads: `fill` (a CSS colour, `None` for no fill), `stroke`
/// and `position`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct TextStyle {
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default)]
    pub stroke: Option<TextStroke>,
    pub position: Point,
}

/// `rasterizeText`'s arguments (`src/scene/textRasterize.ts`). `paths` are `geometry.paths`, in
/// anchor space (origin at the align anchor on the first line's baseline), so `node.position` is
/// applied here: moving text never needs the text engine.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextRaster {
    pub node: TextStyle,
    pub paths: Vec<VectorPath>,
    pub rect: RasterRect,
    pub width: u32,
    pub height: u32,
    pub factor: f64,
}

/// Fill in `node.fill` (nonzero), then the stroke on top: centred, round joins, `stroke.width`,
/// `stroke.color`. Fill and stroke both absent give a transparent raster. A colour that isn't
/// one the app writes is an error naming it.
pub fn rasterize_text(input: &TextRaster) -> Result<Rgba8, RasterError> {
    let fill = match input.node.fill.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => Some(parse_colour(s)?),
        None => None,
    };
    let stroke = match &input.node.stroke {
        Some(s) if s.width > 0.0 => Some((parse_colour(&s.color)?, s.width)),
        _ => None,
    };
    let mut pixmap = new_pixmap(input.width, input.height)?;
    let m = multiply_matrix(
        &factor_and_rect(input.factor, &input.rect),
        &[
            1.0,
            0.0,
            0.0,
            1.0,
            input.node.position.x,
            input.node.position.y,
        ],
    );
    let transform = sk_transform(&m);
    if let Some(path) = build_path(&path_commands_for(&input.paths)) {
        if let Some(c) = fill {
            pixmap.fill_path(
                &path,
                &paint_of(c.r, c.g, c.b, c.a),
                SkFillRule::Winding,
                transform,
                None,
            );
        }
        if let Some((c, width)) = stroke {
            let stroke = Stroke {
                width: width as f32,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(
                &path,
                &paint_of(c.r, c.g, c.b, c.a),
                &stroke,
                transform,
                None,
            );
        }
    }
    Ok(Rgba8 {
        width: input.width,
        height: input.height,
        data: straight_rgba(&pixmap),
    })
}

// ---------------------------------------------------------------- vector masks

/// Which frame a mask's shape is read in: `Document` (the default) pins it to where it sits on
/// the page; `Node` binds it to the consumer's frame at attach time through `attachTransform`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaskSpace {
    Document,
    Node,
}

/// The parts of a `VectorMaskRef` the plane reads.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorMaskRef {
    pub feather_px: f64,
    pub expand: f64,
    pub invert: bool,
    #[serde(default)]
    pub space: Option<MaskSpace>,
    /// The consumer's transform when the mask was bound; present iff `space` is `Node`.
    #[serde(default)]
    pub attach_transform: Option<Transform2D>,
}

/// `rasterizeVectorMask`'s arguments (`src/scene/maskRasterize.ts`). The shape is a vector (or
/// text) layer's paths and fill rule, authored in document space; `vector_transform2d` is that
/// layer's own placement over `document_size` (its raster frame); the consumer is the layer whose
/// modifier is masked, `consumer_source_size` its logical frame (the pivot) and `consumer_origin`
/// the origin of its raster rect, which shifts consumer-local space only.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorMask {
    pub paths: Vec<VectorPath>,
    pub fill_rule: FillRule,
    #[serde(rename = "ref")]
    pub reference: VectorMaskRef,
    pub vector_transform2d: Transform2D,
    pub document_size: [f64; 2],
    pub consumer_transform2d: Transform2D,
    pub consumer_source_size: [f64; 2],
    pub width: u32,
    pub height: u32,
    pub factor: f64,
    #[serde(default)]
    pub consumer_origin: Point,
}

/// The shape's alpha, filled, expanded (a round-join round-cap stroke of width `2 |expand|`,
/// knocked out with destination-out when negative: a stroke-based offset, as Canvas does it),
/// feathered by `featherPx * factor` when that is at least 0.5, then inverted if asked.
pub fn rasterize_vector_mask(input: &VectorMask) -> Result<Plane, RasterError> {
    let mut pixmap = new_pixmap(input.width, input.height)?;
    let r = &input.reference;

    // path-local -> composited document (the vector's own placement), then document ->
    // consumer-local (the consumer's current transform, or the attach snapshot when node-pinned),
    // then consumer-local -> the consumer's raster rect, then cook factor. Canvas appends on the
    // right, so this is factor . translate(-origin) . toLocal . placement.
    let frame = match (r.space, &r.attach_transform) {
        (Some(MaskSpace::Node), Some(attach)) => attach,
        _ => &input.consumer_transform2d,
    };
    let m = doc_to_local_matrix(
        frame,
        input.consumer_source_size[0],
        input.consumer_source_size[1],
    );
    let vm = local_to_doc_matrix(
        &input.vector_transform2d,
        input.document_size[0],
        input.document_size[1],
    );
    let mut chain = [input.factor, 0.0, 0.0, input.factor, 0.0, 0.0];
    if input.consumer_origin.x != 0.0 || input.consumer_origin.y != 0.0 {
        chain = multiply_matrix(
            &chain,
            &[
                1.0,
                0.0,
                0.0,
                1.0,
                -input.consumer_origin.x,
                -input.consumer_origin.y,
            ],
        );
    }
    chain = multiply_matrix(&chain, &m);
    chain = multiply_matrix(&chain, &vm);
    let transform = sk_transform(&chain);

    if let Some(path) = build_path(&path_commands_for(&input.paths)) {
        let white = paint_of(255, 255, 255, 255);
        pixmap.fill_path(
            &path,
            &white,
            sk_fill_rule(input.fill_rule),
            transform,
            None,
        );
        if r.expand != 0.0 {
            let stroke = Stroke {
                width: (r.expand.abs() * 2.0) as f32,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            let mut paint = white;
            if r.expand < 0.0 {
                paint.blend_mode = BlendMode::DestinationOut;
            }
            pixmap.stroke_path(&path, &paint, &stroke, transform, None);
        }
    }

    let mut plane = alpha_plane(&pixmap);
    let feather = r.feather_px * input.factor;
    if feather >= 0.5 {
        box_blur_mask(
            &mut plane,
            input.width as usize,
            input.height as usize,
            feather,
        );
    }
    if r.invert {
        invert_mask(&mut plane);
    }
    Ok(Plane {
        width: input.width,
        height: input.height,
        data: plane,
    })
}

// ---------------------------------------------------------------- pixel masks

/// `rasterizePixelMask`'s arguments (`src/scene/maskRasterize.ts`), less the driver's raster
/// (which is bytes, and passed beside). A pixel driver is always document-space: its placement
/// into the document, then the document into the consumer's local frame.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelMask {
    #[serde(rename = "ref")]
    pub reference: PixelMaskRef,
    pub driver_transform2d: Transform2D,
    pub driver_source_size: [f64; 2],
    pub consumer_transform2d: Transform2D,
    pub consumer_source_size: [f64; 2],
    pub width: u32,
    pub height: u32,
    pub factor: f64,
    #[serde(default)]
    pub consumer_origin: Point,
}

/// The driver's cooked raster (straight-alpha RGBA8, whatever size it was cooked at) drawn at its
/// source extent through `driver_to_target_matrix` with bilinear sampling, read back as straight
/// RGBA and turned into the plane by [`pixel_mask_plane`]. No raster (the driver hasn't cooked,
/// or has no source) is the plane of an all-transparent buffer.
pub fn rasterize_pixel_mask(
    raster: Option<&Rgba8>,
    input: &PixelMask,
) -> Result<Plane, RasterError> {
    let mut pixmap = new_pixmap(input.width, input.height)?;
    if let Some(raster) = raster {
        let (rw, rh) = (raster.width, raster.height);
        if raster.data.len() != rw as usize * rh as usize * 4 {
            return Err(RasterError::Raster(format!(
                "{} bytes for {rw} x {rh}",
                raster.data.len()
            )));
        }
        let mut source = new_pixmap(rw, rh)?;
        for (dst, px) in source
            .pixels_mut()
            .iter_mut()
            .zip(raster.data.chunks_exact(4))
        {
            let c = ColorU8::from_rgba(px[0], px[1], px[2], px[3]).premultiply();
            *dst = PremultipliedColorU8::from_rgba(c.red(), c.green(), c.blue(), c.alpha())
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
        let m = driver_to_target_matrix(
            &input.driver_transform2d,
            input.driver_source_size,
            &input.consumer_transform2d,
            input.consumer_source_size,
            input.factor,
            input.consumer_origin,
        );
        let [sw, sh] = input.driver_source_size;
        // drawImage(raster, 0, 0, sw, sh) scales the raster to the source extent first
        let to_source = Transform::from_scale((sw / rw as f64) as f32, (sh / rh as f64) as f32);
        let mut paint = Paint::default();
        paint.shader = Pattern::new(
            source.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Bilinear,
            1.0,
            to_source,
        );
        paint.anti_alias = true;
        if let Some(rect) = Rect::from_xywh(0.0, 0.0, sw as f32, sh as f32) {
            pixmap.fill_rect(rect, &paint, sk_transform(&m), None);
        }
    }
    let plane = pixel_mask_plane(&straight_rgba(&pixmap), &input.reference);
    Ok(Plane {
        width: input.width,
        height: input.height,
        data: plane,
    })
}

#[allow(dead_code)]
const _: Matrix2D = IDENTITY;
