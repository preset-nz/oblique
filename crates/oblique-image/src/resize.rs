use oblique_model::Rgba8;

/// `realDownscale`: the picture drawn at a size, read back as straight alpha.
pub fn resize(src: &Rgba8, width: u32, height: u32) -> Rgba8 {
    let (width, height) = (width.max(1), height.max(1));
    if (src.width, src.height) == (width, height) {
        return src.clone();
    }
    // the canvas holds premultiplied colour, and draws by interpolating that
    let premul: Vec<u8> = src
        .data
        .chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
            [m(p[0]), m(p[1]), m(p[2]), p[3]]
        })
        .collect();
    let mut data = vec![0u8; (width * height * 4) as usize];
    let sx = src.width as f64 / width as f64;
    let sy = src.height as f64 / height as f64;
    for y in 0..height {
        for x in 0..width {
            let fx = ((x as f64 + 0.5) * sx - 0.5).clamp(0.0, (src.width - 1) as f64);
            let fy = ((y as f64 + 0.5) * sy - 0.5).clamp(0.0, (src.height - 1) as f64);
            let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
            let (x1, y1) = ((x0 + 1).min(src.width - 1), (y0 + 1).min(src.height - 1));
            let (tx, ty) = (fx - x0 as f64, fy - y0 as f64);
            let mut px = [0u32; 4];
            for (c, out) in px.iter_mut().enumerate() {
                let p = |xx: u32, yy: u32| premul[((yy * src.width + xx) * 4) as usize + c] as f64;
                let v = p(x0, y0) * (1.0 - tx) * (1.0 - ty)
                    + p(x1, y0) * tx * (1.0 - ty)
                    + p(x0, y1) * (1.0 - tx) * ty
                    + p(x1, y1) * tx * ty;
                *out = v.round() as u32;
            }
            let a = px[3];
            let o = ((y * width + x) * 4) as usize;
            if a == 0 {
                continue;
            }
            for c in 0..3 {
                data[o + c] = ((px[c] * 255 + a / 2) / a).min(255) as u8;
            }
            data[o + 3] = a as u8;
        }
    }
    Rgba8 {
        width,
        height,
        data,
    }
}
