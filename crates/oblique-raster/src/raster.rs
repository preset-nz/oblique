//! The four rasterisers the cook calls.
//!
//! Each builds its matrix chain as calls on a Canvas 2D context would (in f64, with
//! [`multiply_matrix`] standing in for `ctx.transform`'s append-on-the-right), turns it into one
//! transform at the end, and fills or strokes the path under it, so a stroke's width is in path
//! space and scales with the matrix, as `lineWidth` does on a canvas.
//!
//! Coverage comes from `zeno`, which computes the exact area of each pixel a path covers, as
//! CoreGraphics does, and which turns a stroke into an outline before filling it (so a stroke
//! under a pixel wide keeps all its ink, where `tiny-skia`'s hairline mode drops 15 to 20% of
//! it). `tiny-skia` holds the pixels and does the compositing: the colour is laid through the
//! coverage as a mask, source-over (destination-out for a shrinking mask), and the pixel mask's
//! bilinear draw is its own.

use serde::Deserialize;
use tiny_skia::{
    BlendMode, ColorU8, FilterQuality, IntSize, Mask, Paint, Pattern, Pixmap, PremultipliedColorU8,
    Rect, SpreadMode, Transform,
};
use zeno::{Cap, Command, Fill, Join, Mask as ZenoMask, Point as ZenoPoint, Stroke, Style};

use crate::colour::parse_colour;
use crate::mask::{box_blur_mask, invert_mask, pixel_mask_plane, PixelMaskRef};
use crate::matrix::{
    doc_to_local_matrix, driver_to_target_matrix, local_to_doc_matrix, multiply_matrix, Matrix2D,
    IDENTITY,
};
use crate::paths::{path_commands_for, PathCommand};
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

fn zeno_transform(m: &Matrix2D) -> zeno::Transform {
    // Canvas [a, b, c, d, e, f]; zeno's (xx, xy, yx, yy, x, y) is the same matrix.
    zeno::Transform::new(
        m[0] as f32,
        m[1] as f32,
        m[2] as f32,
        m[3] as f32,
        m[4] as f32,
        m[5] as f32,
    )
}

fn zeno_fill(rule: FillRule) -> Fill {
    match rule {
        FillRule::Nonzero => Fill::NonZero,
        FillRule::Evenodd => Fill::EvenOdd,
    }
}

/// How far, in device px, a curve may stray from the line segments it is cut into. `zeno`
/// flattens curves itself, but coarsely (a half-pixel control-point test, as FreeType does), and
/// a curve cut that coarse sits inside its outline: a glyph at DRAFT size lost 1% of its ink.
/// CoreGraphics is exact, so the curves are cut here, finely, and `zeno` only ever sees lines.
const FLATNESS: f64 = 0.01;

/// The path as `zeno` commands in path space, with every cubic cut into lines fine enough that
/// they are within [`FLATNESS`] device px of it under `m` (the transform they will be drawn
/// with, so the count follows the scale). Points go to f32 as `tiny-skia` took them. Empty when
/// there is nothing to draw.
fn zeno_path(commands: &[PathCommand], m: &Matrix2D) -> Vec<Command> {
    let pt = |p: &Point| ZenoPoint::new(p.x as f32, p.y as f32);
    let dev = |p: &Point| {
        (
            m[0] * p.x + m[2] * p.y + m[4],
            m[1] * p.x + m[3] * p.y + m[5],
        )
    };
    let mut out = Vec::with_capacity(commands.len());
    let mut from = Point::default();
    for c in commands {
        match c {
            PathCommand::MoveTo(p) => {
                out.push(Command::MoveTo(pt(p)));
                from = *p;
            }
            PathCommand::LineTo(p) => {
                out.push(Command::LineTo(pt(p)));
                from = *p;
            }
            PathCommand::BezierCurveTo { c1, c2, to } => {
                // the second differences bound how far the curve bends, so how many cuts it needs
                let (d0, d1, d2, d3) = (dev(&from), dev(c1), dev(c2), dev(to));
                let bend = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| {
                    (a.0 - 2.0 * b.0 + c.0).hypot(a.1 - 2.0 * b.1 + c.1)
                };
                let dd = bend(d0, d1, d2).max(bend(d1, d2, d3));
                let n = ((0.75 * dd / FLATNESS).sqrt().ceil() as usize).clamp(1, 512);
                for i in 1..n {
                    let u = i as f64 / n as f64;
                    let v = 1.0 - u;
                    let (a, b, c, d) = (v * v * v, 3.0 * v * v * u, 3.0 * v * u * u, u * u * u);
                    out.push(Command::LineTo(ZenoPoint::new(
                        (a * from.x + b * c1.x + c * c2.x + d * to.x) as f32,
                        (a * from.y + b * c1.y + c * c2.y + d * to.y) as f32,
                    )));
                }
                out.push(Command::LineTo(pt(to)));
                from = *to;
            }
            PathCommand::ClosePath => out.push(Command::Close),
        }
    }
    out
}

/// A path's exact coverage over a `width` x `height` raster, one byte per pixel, as a mask to
/// paint through. `style` is a fill (with its rule) or a stroke; a stroke is made into its outline
/// in path space and then transformed, so its width scales with the matrix as `lineWidth` does.
fn coverage(
    path: &[Command],
    style: Style,
    m: &Matrix2D,
    width: u32,
    height: u32,
) -> Result<Mask, RasterError> {
    let (data, _) = ZenoMask::new(path)
        .style(style)
        .transform(Some(zeno_transform(m)))
        .size(width, height)
        .render();
    IntSize::from_wh(width, height)
        .and_then(|size| Mask::from_vec(data, size))
        .ok_or(RasterError::Size { width, height })
}

/// Lay `colour` through `mask` onto the pixmap with `blend` (the whole raster is the rect: the
/// coverage already says where the ink is, and its edges are exact).
fn paint_through(pixmap: &mut Pixmap, mask: &Mask, colour: (u8, u8, u8, u8), blend: BlendMode) {
    let mut paint = paint_of(colour.0, colour.1, colour.2, colour.3);
    paint.anti_alias = false;
    paint.blend_mode = blend;
    if let Some(rect) = Rect::from_xywh(0.0, 0.0, pixmap.width() as f32, pixmap.height() as f32) {
        pixmap.fill_rect(rect, &paint, Transform::identity(), Some(mask));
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

/// [`rasterize_vector`]'s arguments: `paths` over `rect` (the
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

/// White fill, shape in alpha only: R, G and B are 255 in every pixel, covered or not, and the
/// alpha channel carries coverage. Canvas 2D reads back RGB 0 behind zero alpha, which an op that
/// pushes alpha outward (Edge Noise, triage #23) would uncover as black; here the colour is
/// already the fill, so a grown edge stays white. Built from the pixmap's alpha, not un-premultiplied,
/// so no edge pixel lands on 254. `output` decides image or mask interpretation later; the raster
/// itself never changes.
pub fn rasterize_vector(input: &VectorRaster) -> Result<Rgba8, RasterError> {
    let mut pixmap = new_pixmap(input.width, input.height)?;
    let m = factor_and_rect(input.factor, &input.rect);
    let path = zeno_path(&path_commands_for(&input.paths), &m);
    if !path.is_empty() {
        let mask = coverage(
            &path,
            Style::Fill(zeno_fill(input.fill_rule)),
            &m,
            input.width,
            input.height,
        )?;
        paint_through(
            &mut pixmap,
            &mask,
            (255, 255, 255, 255),
            BlendMode::SourceOver,
        );
    }
    let data = alpha_plane(&pixmap)
        .into_iter()
        .flat_map(|a| [255, 255, 255, a])
        .collect();
    Ok(Rgba8 {
        width: input.width,
        height: input.height,
        data,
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

/// [`rasterize_text`]'s arguments. `paths` are `geometry.paths`, in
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
    let path = zeno_path(&path_commands_for(&input.paths), &m);
    if !path.is_empty() {
        let (w, h) = (input.width, input.height);
        if let Some(c) = fill {
            let mask = coverage(&path, Style::Fill(Fill::NonZero), &m, w, h)?;
            paint_through(
                &mut pixmap,
                &mask,
                (c.r, c.g, c.b, c.a),
                BlendMode::SourceOver,
            );
        }
        if let Some((c, width)) = stroke {
            let style = Stroke::new(width as f32).join(Join::Round).clone();
            let mask = coverage(&path, Style::Stroke(style), &m, w, h)?;
            paint_through(
                &mut pixmap,
                &mask,
                (c.r, c.g, c.b, c.a),
                BlendMode::SourceOver,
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

/// The parts of a `VectorMaskRef` the plane reads. They are the reference's, not the shape's, so
/// one vector layer can be soft on one modifier and hard and inverted on another.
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

/// [`rasterize_vector_mask`]'s arguments. The shape is a vector (or
/// text) layer's paths and fill rule, authored in document space; `vector_transform2d` is that
/// layer's own placement over `document_size` (its raster frame); the consumer is the layer whose
/// modifier is masked, `consumer_source_size` its logical frame (the pivot) and `consumer_origin`
/// the origin of its raster rect, which shifts consumer-local space only.
///
/// The shape's own placement counts, so the mask reads the shape where it shows: without it a
/// moved shape painted in its new place and masked from its authored one (dogfood 2026-07-06).
/// Both transforms are read fresh each cook. A node-pinned ref reads the consumer's attach
/// transform instead, so the mask travels with the consumer's pixels (mask-follows-node.md).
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
/// knocked out with destination-out when negative), a stroke-based offset because exact polygon
/// offsetting is not worth a dependency for a feathered selection edge. Then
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
    let path = zeno_path(&path_commands_for(&input.paths), &chain);
    if !path.is_empty() {
        let (w, h) = (input.width, input.height);
        let white = (255, 255, 255, 255);
        let fill = coverage(&path, Style::Fill(zeno_fill(input.fill_rule)), &chain, w, h)?;
        paint_through(&mut pixmap, &fill, white, BlendMode::SourceOver);
        if r.expand != 0.0 {
            let style = Stroke::new((r.expand.abs() * 2.0) as f32)
                .join(Join::Round)
                .cap(Cap::Round)
                .clone();
            let stroke = coverage(&path, Style::Stroke(style), &chain, w, h)?;
            let blend = if r.expand < 0.0 {
                BlendMode::DestinationOut
            } else {
                BlendMode::SourceOver
            };
            paint_through(&mut pixmap, &stroke, white, blend);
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

/// [`rasterize_pixel_mask`]'s arguments, less the driver's raster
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
