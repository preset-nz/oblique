// The compositor's shaders. Everything is premultiplied RGBA8 in non-sRGB textures, so blending
// happens on the same gamma-encoded numbers Canvas 2D blends. A draw is one quad: a local
// rectangle `p.xy` (a bitmap's pixels, or a placeholder's frame) mapped to the target by an affine
// whose inverse is in `r0`/`r1`, with an edge coverage so rotated and fractional edges are
// antialiased as Canvas does.

struct U {
  r0: vec4<f32>,   // inverse affine row 0: (a, c, e) and the gradient length of local x per pixel
  r1: vec4<f32>,   // inverse affine row 1: (b, d, f) and the gradient length of local y per pixel
  p: vec4<f32>,    // local size, opacity, blend mode
  bb: vec4<f32>,   // the quad's box in target pixels: x0 y0 x1 y1
  tgt: vec4<f32>,  // target size
  q: vec4<f32>,    // placeholder: stripe width; and the mip level a minified layer is sampled at
}
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@group(2) @binding(0) var bd: texture_2d<f32>;

struct VO { @builtin(position) pos: vec4<f32> }

@vertex fn vs(@builtin(vertex_index) i: u32) -> VO {
  var c = array<vec2<f32>, 6>(vec2(0., 0.), vec2(1., 0.), vec2(0., 1.), vec2(0., 1.), vec2(1., 0.), vec2(1., 1.));
  let px = mix(u.bb.xy, u.bb.zw, c[i]);
  var o: VO;
  o.pos = vec4(px.x / u.tgt.x * 2.0 - 1.0, 1.0 - px.y / u.tgt.y * 2.0, 0.0, 1.0);
  return o;
}

// Local coordinates of a target pixel.
fn local_at(fc: vec2<f32>) -> vec2<f32> {
  return vec2(u.r0.x * fc.x + u.r0.y * fc.y + u.r0.z, u.r1.x * fc.x + u.r1.y * fc.y + u.r1.z);
}

// How much of the target pixel the local rectangle covers, from each edge's distance in target
// pixels (exact for an axis-aligned edge, a close product at a rotated corner).
fn coverage(s: vec2<f32>) -> f32 {
  let nx = max(u.r0.w, 1e-6);
  let ny = max(u.r1.w, 1e-6);
  let cx = clamp(s.x / nx + 0.5, 0.0, 1.0) * clamp((u.p.x - s.x) / nx + 0.5, 0.0, 1.0);
  let cy = clamp(s.y / ny + 0.5, 0.0, 1.0) * clamp((u.p.y - s.y) / ny + 0.5, 0.0, 1.0);
  return cx * cy;
}

@fragment fn fs_normal(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
  let s = local_at(fc.xy);
  return textureSampleLevel(tex, samp, s / u.p.xy, u.q.y) * (u.p.z * coverage(s));
}

// W3C separable blends on premultiplied colour: s source, d backdrop.
fn blend(id: u32, s: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
  let sa = s.a;
  let da = d.a;
  var rgb: vec3<f32>;
  switch id {
    case 1u: { rgb = s.rgb * (1.0 - da) + d.rgb * (1.0 - sa) + s.rgb * d.rgb; }
    case 2u: { rgb = s.rgb + d.rgb - s.rgb * d.rgb; }
    case 3u: {
      let lo = 2.0 * s.rgb * d.rgb;
      let hi = vec3(sa * da) - 2.0 * (vec3(da) - d.rgb) * (vec3(sa) - s.rgb);
      rgb = s.rgb * (1.0 - da) + d.rgb * (1.0 - sa) + select(hi, lo, 2.0 * d.rgb <= vec3(da));
    }
    case 4u: { rgb = s.rgb + d.rgb - max(s.rgb * da, d.rgb * sa); }
    case 5u: { rgb = s.rgb + d.rgb - min(s.rgb * da, d.rgb * sa); }
    case 6u: { rgb = s.rgb + d.rgb - 2.0 * min(s.rgb * da, d.rgb * sa); }
    default: { rgb = s.rgb + d.rgb * (1.0 - sa); }
  }
  return vec4(rgb, sa + da - sa * da);
}

// A blend other than normal reads the backdrop, which a render target can't be read as, so the
// pass samples a snapshot of the box it is about to draw over.
@fragment fn fs_blend(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
  let d = textureLoad(bd, vec2<i32>(fc.xy), 0);
  let s = local_at(fc.xy);
  let cov = coverage(s);
  if (cov <= 0.0) { return d; }
  let c = textureSampleLevel(tex, samp, s / u.p.xy, u.q.y) * (u.p.z * cov);
  return blend(u32(u.p.w), c, d);
}

// The placeholder for a pixel layer whose picture couldn't be read: diagonal stripes (drawStripedPlaceholder),
// in the layer's own frame `p.xy`, stripes `q.x` wide, two widths apart along x.
@fragment fn fs_stripes(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
  let s = local_at(fc.xy);
  let w = u.p.x;
  let h = u.p.y;
  let sw = u.q.x;
  let root2 = 1.41421356;
  let k = round((s.x - s.y + h) / (2.0 * sw));
  let x0 = -h + k * 2.0 * sw;
  // The stripe is a band of local width `sw` along a line; its edges are antialiased over one
  // target pixel, so each distance is divided by how fast it changes per target pixel (the
  // layer may be scaled unevenly, which stretches the stripes).
  let across = (s.x - s.y - x0) / root2;
  let along = (s.x - x0 + s.y) / root2;
  let g_across = max(length(vec2(u.r0.x - u.r1.x, u.r0.y - u.r1.y)) / root2, 1e-6);
  let g_along = max(length(vec2(u.r0.x + u.r1.x, u.r0.y + u.r1.y)) / root2, 1e-6);
  var on = clamp((sw * 0.5 - abs(across)) / g_across + 0.5, 0.0, 1.0)
         * clamp(along / g_along + 0.5, 0.0, 1.0)
         * clamp((h * root2 - along) / g_along + 0.5, 0.0, 1.0);
  if (k < 0.0 || x0 >= w + h) { on = 0.0; }
  let bg = vec3(58.0, 42.0, 26.0) / 255.0;
  let fg = vec3(245.0, 158.0, 11.0) / 255.0;
  return vec4(mix(bg, fg, on), 1.0) * (u.p.z * coverage(s));
}

// ---- full-target passes ----

@vertex fn vs_full(@builtin(vertex_index) i: u32) -> VO {
  var c = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
  var o: VO;
  o.pos = vec4(c[i], 0.0, 1.0);
  return o;
}

@group(0) @binding(0) var t_snap: texture_2d<f32>;
@group(0) @binding(1) var t_scr: texture_2d<f32>;
@group(0) @binding(2) var t_plane: texture_2d<f32>;

// The masked span's stamp-back: backdrop * (1 - M) + blended * M, M the mask's coverage. It is
// Canvas's destination-out then additive `lighter`, in one pass.
@fragment fn fs_stamp(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
  let p = vec2<i32>(fc.xy);
  let t = textureLoad(t_snap, p, 0);
  let s = textureLoad(t_scr, p, 0);
  let m = textureLoad(t_plane, p, 0).a;
  return t * (1.0 - m) + s * m;
}

@group(0) @binding(0) var t_in: texture_2d<f32>;

// Premultiplied to straight alpha: what getImageData gives.
@fragment fn fs_straight(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
  let c = textureLoad(t_in, vec2<i32>(fc.xy), 0);
  if (c.a <= 0.0) { return vec4(0.0); }
  return vec4(min(c.rgb / c.a, vec3(1.0)), c.a);
}

// The next mip level down: each texel is the area average of the source texels under it, in the
// premultiplied values the layer shaders sample, so a transparent edge halves the alpha and keeps
// its colour. Odd sizes weight the texels a destination texel shares by how much of each it covers.
@fragment fn fs_mip(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
  let sd = vec2<i32>(textureDimensions(t_in));
  let dd = max(sd / vec2<i32>(2), vec2<i32>(1));
  let d = vec2<i32>(fc.xy);
  let ratio = vec2<f32>(sd) / vec2<f32>(dd);
  let lo = vec2<f32>(d) * ratio;
  let hi = vec2<f32>(d + vec2<i32>(1)) * ratio;
  let i0 = vec2<i32>(floor(lo));
  let i1 = min(vec2<i32>(ceil(hi)), sd);
  var sum = vec4<f32>(0.0);
  var total = 0.0;
  for (var y = i0.y; y < i1.y; y++) {
    let wy = max(min(hi.y, f32(y + 1)) - max(lo.y, f32(y)), 0.0);
    for (var x = i0.x; x < i1.x; x++) {
      let wx = max(min(hi.x, f32(x + 1)) - max(lo.x, f32(x)), 0.0);
      sum += textureLoad(t_in, vec2<i32>(x, y), 0) * (wx * wy);
      total += wx * wy;
    }
  }
  return sum / max(total, 1e-6);
}
