//! Known answers, on the pictures `tests/make_pictures.py` writes and on tiny ones made here.
//! The comparison with today's decode is `tests/parity.rs`; these say what each rule is.

use std::path::{Path, PathBuf};

use oblique_image::{decode, resize, ImageError, Rgba8};

fn asset(name: &str) -> Vec<u8> {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docs/image-parity.assets");
    std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn px(img: &Rgba8, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    [
        img.data[i],
        img.data[i + 1],
        img.data[i + 2],
        img.data[i + 3],
    ]
}

fn png(w: u32, h: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(color);
    enc.set_depth(depth);
    enc.write_header().unwrap().write_image_data(data).unwrap();
    out
}

/// The picture a JPEG with EXIF orientation `n` shows, from the raw one: the transform the
/// orientation names, written out here so the crate isn't checked against itself.
fn upright(raw: &Rgba8, n: u32) -> Rgba8 {
    let (w, h) = (raw.width, raw.height);
    let swap = n >= 5;
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    let mut data = vec![0; (ow * oh * 4) as usize];
    for y in 0..oh {
        for x in 0..ow {
            // where the output pixel comes from in the raw picture
            let (sx, sy) = match n {
                1 => (x, y),
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => unreachable!(),
            };
            let from = ((sy * w + sx) * 4) as usize;
            let to = ((y * ow + x) * 4) as usize;
            data[to..to + 4].copy_from_slice(&raw.data[from..from + 4]);
        }
    }
    Rgba8 {
        width: ow,
        height: oh,
        data,
    }
}

#[test]
fn every_exif_orientation_turns_the_picture_upright_and_swaps_the_size() {
    let raw = decode(&asset("orient-1.jpg")).unwrap();
    assert_eq!((raw.width, raw.height), (96, 64));
    for n in 2..=8 {
        let got = decode(&asset(&format!("orient-{n}.jpg"))).unwrap();
        let want = upright(&raw, n);
        assert_eq!(
            (got.width, got.height),
            (want.width, want.height),
            "orientation {n}"
        );
        // the files differ only in the tag, so the pixels must be the same ones, moved
        assert_eq!(got, want, "orientation {n}");
    }
}

#[test]
fn a_png_exif_chunk_turns_the_picture_too() {
    let img = decode(&asset("exif.png")).unwrap();
    assert_eq!((img.width, img.height), (64, 96));
}

#[test]
fn alpha_is_rounded_through_premultiplied_bytes_like_the_canvas() {
    // measured against the webview on a table of every colour at alpha 1 to 32; these are rows of it
    let data = [
        10, 245, 70, 1, //
        200, 55, 120, 6, //
        100, 155, 188, 32, //
        77, 88, 99, 0, //
        9, 8, 7, 255,
    ];
    let img = decode(&png(
        5,
        1,
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &data,
    ))
    .unwrap();
    assert_eq!(px(&img, 0, 0), [0, 255, 0, 1]);
    assert_eq!(px(&img, 1, 0), [213, 43, 128, 6]);
    assert_eq!(px(&img, 2, 0), [104, 151, 191, 32]);
    assert_eq!(px(&img, 3, 0), [0, 0, 0, 0]); // nothing of a transparent pixel's colour survives
    assert_eq!(px(&img, 4, 0), [9, 8, 7, 255]);
}

#[test]
fn sixteen_bit_samples_become_eight() {
    let mut data = vec![];
    for v in [0u16, 0x00ff, 0x0100, 0x7fff, 0x8080, 0xfeff, 0xffff] {
        data.extend(v.to_be_bytes());
        data.extend(v.to_be_bytes());
        data.extend(v.to_be_bytes());
    }
    let img = decode(&png(
        7,
        1,
        png::ColorType::Rgb,
        png::BitDepth::Sixteen,
        &data,
    ))
    .unwrap();
    let got: Vec<u8> = (0..7).map(|x| px(&img, x, 0)[0]).collect();
    // the webview's answers (the 16-bit picture in the parity document matches them exactly)
    assert_eq!(got, [0, 1, 1, 127, 128, 254, 255]); // round(v / 257), not v >> 8
}

#[test]
fn grey_and_grey_alpha_widen_to_rgba() {
    let img = decode(&png(
        2,
        1,
        png::ColorType::Grayscale,
        png::BitDepth::Eight,
        &[10, 200],
    ))
    .unwrap();
    assert_eq!(px(&img, 0, 0), [10, 10, 10, 255]);
    assert_eq!(px(&img, 1, 0), [200, 200, 200, 255]);
    let img = decode(&png(
        1,
        1,
        png::ColorType::GrayscaleAlpha,
        png::BitDepth::Eight,
        &[200, 128],
    ))
    .unwrap();
    assert_eq!(px(&img, 0, 0)[3], 128);
}

#[test]
fn a_profile_with_a_wider_gamut_is_converted_and_clipped() {
    // p3.jpg's patches are drawn in P3's own numbers; the webview's answers at their centres
    let img = decode(&asset("p3.jpg")).unwrap();
    assert_eq!(
        px(&img, 12, 8),
        [255, 0, 0, 255],
        "P3 red is outside sRGB: clipped"
    );
    assert_eq!(px(&img, 36, 8), [0, 255, 0, 255]);
    let [r, g, b, _] = px(&img, 36, 40); // an in-gamut green: moves, doesn't clip
    assert!(
        r.abs_diff(84) <= 2 && g.abs_diff(182) <= 2 && b.abs_diff(102) <= 2,
        "{r} {g} {b}"
    );
}

#[test]
fn a_garbage_profile_is_ignored_as_the_webview_does() {
    let with = decode(&asset("bad-profile.jpg")).unwrap();
    let without = decode(&asset("orient-1.jpg")).unwrap();
    // the same picture at the same quality, one with a profile that isn't one
    let off: u64 = with
        .data
        .iter()
        .zip(&without.data)
        .map(|(a, b)| a.abs_diff(*b) as u64)
        .sum();
    assert!(
        off as f64 / with.data.len() as f64 <= 1.0,
        "mean {}",
        off as f64 / with.data.len() as f64
    );
}

#[test]
fn gamma_is_applied_unless_an_srgb_chunk_says_otherwise() {
    let linear = decode(&asset("gama.png")).unwrap();
    let srgb = decode(&asset("srgb-gama.png")).unwrap();
    // the same ramp row (y = 55): gAMA 1.0 lifts it, sRGB beside it leaves it
    assert!(px(&linear, 10, 55)[0] > 80, "{:?}", px(&linear, 10, 55));
    assert!(px(&srgb, 10, 55)[0] < 40, "{:?}", px(&srgb, 10, 55));
}

#[test]
fn what_isnt_a_png_or_jpeg_is_refused_by_name() {
    assert_eq!(decode(b""), Err(ImageError::UnsupportedFormat));
    assert_eq!(decode(b"GIF89a....."), Err(ImageError::UnsupportedFormat));
    assert_eq!(
        decode(b"RIFF....WEBPVP8 "),
        Err(ImageError::UnsupportedFormat)
    );
    assert!(ImageError::UnsupportedFormat
        .to_string()
        .contains("PNG or JPEG"));
}

#[test]
fn a_file_cut_short_is_an_error_not_half_a_picture() {
    for name in ["exif.png", "texture-srgb.jpg", "progressive.jpg"] {
        let b = asset(name);
        for frac in [0.1, 0.5, 0.97] {
            let cut = &b[..(b.len() as f64 * frac) as usize];
            assert_eq!(
                decode(cut),
                Err(ImageError::Truncated),
                "{name} cut at {frac}"
            );
        }
    }
    assert!(ImageError::Truncated.to_string().contains("cut short"));
}

#[test]
fn a_cmyk_jpeg_is_refused_with_a_way_out() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/refused/cmyk.jpg");
    let b = std::fs::read(&path).unwrap();
    assert_eq!(decode(&b), Err(ImageError::Cmyk));
    assert!(ImageError::Cmyk.to_string().contains("save it as RGB"));
    // an RGB and a grey JPEG are not caught by the check
    assert!(decode(&asset("progressive.jpg")).is_ok());
    assert!(decode(&asset("grey-icc.jpg")).is_ok());
}

#[test]
fn a_picture_over_the_size_limit_is_refused_with_its_size() {
    // only the header: the refusal comes before any pixel is read or allocated
    let mut b = vec![];
    let mut enc = png::Encoder::new(&mut b, 16385, 16384);
    enc.set_color(png::ColorType::Grayscale);
    let mut w = enc.write_header().unwrap();
    w.write_chunk(png::chunk::IDAT, &[]).unwrap();
    drop(w);
    assert_eq!(
        decode(&b),
        Err(ImageError::Size {
            width: 16385,
            height: 16384
        })
    );
}

#[test]
fn a_damaged_png_says_so() {
    let mut b = asset("grey.png");
    let at = b.len() / 2;
    b[at] ^= 0xff;
    b[at + 1] ^= 0xff;
    match decode(&b) {
        Err(ImageError::Corrupt(_)) | Err(ImageError::Truncated) => {}
        other => panic!("{other:?}"),
    }
}

fn img(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Rgba8 {
    let mut data = vec![];
    for y in 0..h {
        for x in 0..w {
            data.extend(f(x, y));
        }
    }
    Rgba8 {
        width: w,
        height: h,
        data,
    }
}

#[test]
fn resize_to_the_same_size_changes_nothing() {
    let a = img(5, 3, |x, y| [x as u8 * 40, y as u8 * 70, 9, 200]);
    assert_eq!(resize(&a, 5, 3), a);
}

#[test]
fn resize_averages_by_half() {
    let a = img(2, 2, |x, y| [(x * 100 + y * 50) as u8, 0, 0, 255]);
    let r = resize(&a, 1, 1);
    assert_eq!(px(&r, 0, 0), [75, 0, 0, 255]);
}

#[test]
fn resize_interpolates_premultiplied_so_a_clear_neighbour_adds_no_colour() {
    // an opaque red next to a clear pixel with a green colour: the clear one carries no weight in
    // the colour, only in the alpha
    let a = img(2, 1, |x, _| {
        if x == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 0]
        }
    });
    let r = resize(&a, 1, 1);
    let [rr, g, _, alpha] = px(&r, 0, 0);
    assert_eq!((rr, g), (255, 0));
    assert!((127..=128).contains(&alpha), "{alpha}");
}

#[test]
fn resize_never_makes_an_empty_picture() {
    let a = img(4, 4, |_, _| [1, 2, 3, 255]);
    let r = resize(&a, 0, 0);
    assert_eq!((r.width, r.height), (1, 1));
    assert_eq!(px(&r, 0, 0), [1, 2, 3, 255]);
}
