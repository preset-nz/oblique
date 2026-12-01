# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=11"]
# ///
"""The pictures of the `image-parity` document (Epic 29 story 4): `just image-parity-pictures`.

Each one isolates a thing the decoder has to get the way the webview's `createImageBitmap` does:
EXIF orientation 1 to 8 on an asymmetric JPEG, wide-gamut and grey ICC profiles on JPEGs, an
embedded profile, a gamma only, and an EXIF chunk on PNGs, 16-bit, grey, grey with alpha and
palette PNGs, a semi-transparent one with very low alpha, a progressive JPEG;
and a CMYK JPEG in `refused/`, which decode turns down.

Every ICC profile is built here, from primaries and a tone curve: nothing is copied from a
system's ColorSync folder or anyone's profile. The PNGs are written by hand (chunk by chunk) so
the chunk order and the bit depths are exactly what each file is meant to test. Pillow writes the
JPEGs and checks every file opens again. The pictures are committed: Pillow's and libjpeg's bytes
aren't the same on every machine, so `just check` doesn't regenerate them.

`manifest.json` beside them records each file's oriented size (what `createImageBitmap` reports),
which the document generator (`tests/gen_doc.rs`) writes into each layer's `sourceSize`.
"""

from __future__ import annotations

import io
import json
import math
import struct
import sys
import zlib
from pathlib import Path

from PIL import Image, ImageCms, ImageDraw

OUT = (
    Path(sys.argv[1])
    if len(sys.argv) > 1
    else Path(__file__).parent / "docs" / "image-parity.assets"
)

# ---------------------------------------------------------------- ICC profiles, built here

D65 = (0.3127, 0.3290)
# the D50 white point the profile connection space is defined on
D50_XYZ = (0.9642, 1.0, 0.8249)

BRADFORD = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
]


def mat_mul(a, b):
    return [
        [sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)]
        for i in range(len(a))
    ]


def mat_vec(m, v):
    return [sum(m[i][k] * v[k] for k in range(3)) for i in range(3)]


def mat_inv(m):
    (a, b, c), (d, e, f), (g, h, i) = m
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    return [
        [(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
        [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
        [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det],
    ]


def xy_to_xyz(x, y):
    return [x / y, 1.0, (1 - x - y) / y]


def adapted_colorants(primaries, white=D65):
    """RGB to XYZ columns for these primaries and white, Bradford-adapted to D50 (what an ICC
    profile's rXYZ, gXYZ and bXYZ hold)."""
    p = [xy_to_xyz(*xy) for xy in primaries]
    cols = [
        [p[j][i] for j in range(3)] for i in range(3)
    ]  # 3x3 with the primaries as columns
    s = mat_vec(mat_inv(cols), xy_to_xyz(*white))
    to_xyz = [[cols[i][j] * s[j] for j in range(3)] for i in range(3)]
    src = mat_vec(BRADFORD, xy_to_xyz(*white))
    dst = mat_vec(BRADFORD, D50_XYZ)
    scale = [[dst[i] / src[i] if i == j else 0.0 for j in range(3)] for i in range(3)]
    adapt = mat_mul(mat_inv(BRADFORD), mat_mul(scale, BRADFORD))
    full = mat_mul(adapt, to_xyz)
    return [[full[i][j] for i in range(3)] for j in range(3)]  # per channel: its XYZ


def s15(v: float) -> bytes:
    return struct.pack(">i", round(v * 65536))


def tag_xyz(xyz) -> bytes:
    return b"XYZ \0\0\0\0" + b"".join(s15(c) for c in xyz)


def tag_text(text: str) -> bytes:
    return b"text\0\0\0\0" + text.encode("ascii") + b"\0"


def tag_desc(text: str) -> bytes:
    ascii_ = text.encode("ascii") + b"\0"
    return (
        b"desc\0\0\0\0"
        + struct.pack(">I", len(ascii_))
        + ascii_
        + struct.pack(">II", 0, 0)  # no Unicode text
        + struct.pack(">HB", 0, 0)
        + b"\0" * 67  # no Macintosh text
    )


def tag_curve_gamma(gamma: float) -> bytes:
    return b"curv\0\0\0\0" + struct.pack(">IH", 1, round(gamma * 256))


def tag_curve_srgb() -> bytes:
    pts = []
    for i in range(1024):
        v = i / 1023
        lin = v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4
        pts.append(round(lin * 65535))
    return (
        b"curv\0\0\0\0"
        + struct.pack(">I", len(pts))
        + struct.pack(f">{len(pts)}H", *pts)
    )


def icc_profile(colour_space: bytes, tags: list[tuple[bytes, bytes]]) -> bytes:
    table = b""
    body = b""
    offset = 128 + 4 + 12 * len(tags)
    for sig, data in tags:
        pad = (-len(data)) % 4
        table += sig + struct.pack(">II", offset + len(body), len(data))
        body += data + b"\0" * pad
    size = offset + len(body)
    header = struct.pack(">I", size) + b"\0\0\0\0"
    header += struct.pack(">I", 0x02400000)  # version 2.4
    header += b"mntr" + colour_space + b"XYZ "
    header += struct.pack(">6H", 2026, 12, 1, 0, 0, 0)
    header += b"acsp" + b"\0\0\0\0" + b"\0" * 4  # platform, flags
    header += b"\0" * 4 + b"\0" * 4 + b"\0" * 8  # manufacturer, model, attributes
    header += struct.pack(">I", 0)  # perceptual
    header += s15(D50_XYZ[0]) + s15(D50_XYZ[1]) + s15(D50_XYZ[2])
    header += b"\0" * 4  # creator
    header += b"\0" * 44
    assert len(header) == 128, len(header)
    return header + struct.pack(">I", len(tags)) + table + body


def rgb_profile(name: str, primaries, trc: bytes) -> bytes:
    r, g, b = adapted_colorants(primaries)
    return icc_profile(
        b"RGB ",
        [
            (b"desc", tag_desc(name)),
            (
                b"cprt",
                tag_text(
                    "Generated by make_pictures.py for a test; no rights reserved"
                ),
            ),
            (b"wtpt", tag_xyz(D50_XYZ)),
            (b"rXYZ", tag_xyz(r)),
            (b"gXYZ", tag_xyz(g)),
            (b"bXYZ", tag_xyz(b)),
            (b"rTRC", trc),
            (b"gTRC", trc),
            (b"bTRC", trc),
        ],
    )


def grey_profile(name: str, gamma: float) -> bytes:
    return icc_profile(
        b"GRAY",
        [
            (b"desc", tag_desc(name)),
            (
                b"cprt",
                tag_text(
                    "Generated by make_pictures.py for a test; no rights reserved"
                ),
            ),
            (b"wtpt", tag_xyz(D50_XYZ)),
            (b"kTRC", tag_curve_gamma(gamma)),
        ],
    )


P3_PRIMARIES = [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)]
SRGB_PRIMARIES = [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)]
ADOBE_LIKE_PRIMARIES = [(0.640, 0.330), (0.210, 0.710), (0.150, 0.060)]

P3 = rgb_profile(
    "Test wide gamut (P3 primaries, sRGB curve)", P3_PRIMARIES, tag_curve_srgb()
)
WIDE = rgb_profile(
    "Test wide gamut (Adobe-like primaries, gamma 2.2)",
    ADOBE_LIKE_PRIMARIES,
    tag_curve_gamma(2.2),
)
SRGB = rgb_profile(
    "Test sRGB (sRGB primaries and curve)", SRGB_PRIMARIES, tag_curve_srgb()
)
GREY = grey_profile("Test grey (gamma 1.8)", 1.8)

# ---------------------------------------------------------------- PNG by hand


def chunk(kind: bytes, data: bytes = b"") -> bytes:
    return (
        struct.pack(">I", len(data))
        + kind
        + data
        + struct.pack(">I", zlib.crc32(kind + data))
    )


def png(
    w: int,
    h: int,
    colour_type: int,
    depth: int,
    raw_rows: list[bytes],
    before_plte: list[bytes] = (),
    plte: bytes | None = None,
    trns: bytes | None = None,
    after_plte: list[bytes] = (),
) -> bytes:
    """A PNG with the ancillary chunks where they are given: gAMA, iCCP and eXIf before PLTE or
    IDAT, as the specification asks."""
    out = b"\x89PNG\r\n\x1a\n"
    out += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, depth, colour_type, 0, 0, 0))
    for c in before_plte:
        out += c
    if plte is not None:
        out += chunk(b"PLTE", plte)
    if trns is not None:
        out += chunk(b"tRNS", trns)
    for c in after_plte:
        out += c
    raw = b"".join(b"\0" + row for row in raw_rows)
    out += chunk(b"IDAT", zlib.compress(raw, 9))
    out += chunk(b"IEND")
    return out


def iccp_chunk(name: str, profile: bytes) -> bytes:
    return chunk(b"iCCP", name.encode("latin-1") + b"\0\0" + zlib.compress(profile, 9))


def gama_chunk(gamma: float) -> bytes:
    return chunk(b"gAMA", struct.pack(">I", round(gamma * 100000)))


def srgb_chunk() -> bytes:
    return chunk(b"sRGB", bytes([0]))


def chrm_chunk(white, red, green, blue) -> bytes:
    return chunk(
        b"cHRM",
        struct.pack(
            ">8I", *(round(v * 100000) for xy in (white, red, green, blue) for v in xy)
        ),
    )


def exif_orientation(n: int) -> bytes:
    """A minimal big-endian TIFF block holding only the Orientation tag."""
    return (
        b"MM\0*"
        + struct.pack(">IHHHIHH", 8, 1, 0x0112, 3, 1, n, 0)
        + struct.pack(">I", 0)
    )


def rows_of(w, h, pixel):
    return [b"".join(pixel(x, y) for x in range(w)) for y in range(h)]


# ---------------------------------------------------------------- the pictures


def asymmetric(w=96, h=64) -> Image.Image:
    """A picture no turn or flip leaves looking the same: a gradient with an F in white, a red
    block in the top left, a blue one in the bottom right."""
    img = Image.new("RGB", (w, h))
    px = img.load()
    for y in range(h):
        for x in range(w):
            px[x, y] = (40 + x * 120 // w, 60 + y * 140 // h, 150 - x * 60 // w)
    d = ImageDraw.Draw(img)
    d.rectangle([14, 12, 24, 52], fill=(255, 255, 255))  # the stem of an F
    d.rectangle([14, 12, 46, 20], fill=(255, 255, 255))  # its top bar
    d.rectangle([14, 28, 36, 35], fill=(255, 255, 255))  # its middle bar
    d.rectangle([0, 0, 9, 9], fill=(230, 40, 40))
    d.rectangle([w - 18, h - 14, w - 1, h - 1], fill=(30, 60, 230))
    d.ellipse([60, 8, 82, 30], fill=(250, 220, 40))
    return img


def patches(w=96, h=64) -> Image.Image:
    """Saturated colours that sit outside sRGB when read as P3 (or the wide profile), the same
    colours inside it, and a grey ramp: so clipping, mapping and no conversion give three
    different answers."""
    img = Image.new("RGB", (w, h), (128, 128, 128))
    d = ImageDraw.Draw(img)
    cells = [
        (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 128, 0),
        (0, 255, 255), (255, 0, 255), (255, 255, 0), (200, 40, 90),
        (190, 110, 110), (110, 180, 110), (110, 110, 190), (170, 150, 90),
    ]  # fmt: skip
    for i, c in enumerate(cells):
        x, y = (i % 4) * 24, (i // 4) * 16
        d.rectangle([x, y, x + 23, y + 15], fill=c)
    for x in range(w):
        v = round(255 * x / (w - 1))
        d.line([(x, 48), (x, 63)], fill=(v, v, v))
    return img


def grey_picture(w=96, h=64) -> Image.Image:
    img = Image.new("L", (w, h))
    px = img.load()
    for y in range(h):
        for x in range(w):
            v = round(255 * x / (w - 1))
            if y > 40 and (x // 8) % 2 == 0:
                v = 255 - v
            px[x, y] = v
    return img


def texture(w=192, h=128) -> Image.Image:
    """Something nearer a photograph than the flat patches: soft colour fields, a few hard edges
    and fine detail, so the residue on ordinary pictures can be told from that on the stress cases."""
    from PIL import ImageFilter

    img = Image.new("RGB", (w, h))
    px = img.load()
    for y in range(h):
        for x in range(w):
            u, v = x / w, y / h
            px[x, y] = (
                round(127 + 110 * math.sin(6.0 * u + 2.0 * v)),
                round(127 + 100 * math.sin(5.0 * v - 3.0 * u + 1.0)),
                round(127 + 110 * math.cos(4.0 * u * v + 2.0 * u)),
            )
    d = ImageDraw.Draw(img)
    d.ellipse([20, 20, 90, 100], fill=(235, 190, 60))
    d.polygon([(100, 110), (150, 20), (185, 105)], fill=(30, 50, 140))
    d.rectangle([60, 70, 120, 78], fill=(250, 250, 250))
    img = img.filter(ImageFilter.GaussianBlur(1.2))
    px = img.load()
    for y in range(h):  # fine detail: a hash-like grain, the same on every run
        for x in range(w):
            n = ((x * 73856093) ^ (y * 19349663)) % 17 - 8
            r, g, b = px[x, y]
            px[x, y] = (
                max(0, min(255, r + n)),
                max(0, min(255, g + n)),
                max(0, min(255, b + n)),
            )
    return img


def check_profile(profile: bytes, label: str) -> None:
    """The profile must load, and say what it was built to say."""
    p = ImageCms.ImageCmsProfile(io.BytesIO(profile))
    print(
        f"  profile {label}: {ImageCms.getProfileDescription(p).strip()}",
        file=sys.stderr,
    )
    if b"RGB " in profile[16:20]:
        srgb = ImageCms.createProfile("sRGB")
        t = ImageCms.buildTransform(p, srgb, "RGB", "RGB", renderingIntent=1)
        # a mid grey must stay a mid grey; a saturated red is further out in sRGB's terms
        grey = ImageCms.applyTransform(
            Image.new("RGB", (1, 1), (128, 128, 128)), t
        ).getpixel((0, 0))
        assert max(abs(grey[0] - grey[1]), abs(grey[1] - grey[2])) <= 2, (label, grey)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    manifest: dict[str, dict] = {}

    def done(name: str, w: int, h: int, note: str) -> None:
        path = OUT / name
        with Image.open(path) as im:
            im.load()  # Pillow must be able to read what was written
        manifest[name] = {"width": w, "height": h, "note": note}
        print(f"  {name}: {w} x {h}, {path.stat().st_size} bytes", file=sys.stderr)

    for label, prof in (("P3", P3), ("wide", WIDE), ("sRGB", SRGB), ("grey", GREY)):
        check_profile(prof, label)

    # JPEG orientations 1 to 8: the same raw pixels, the tag says how to turn them upright
    base = asymmetric()
    for n in range(1, 9):
        exif = Image.Exif()
        exif[0x0112] = n
        name = f"orient-{n}.jpg"
        base.save(OUT / name, "JPEG", quality=90, exif=exif.tobytes())
        w, h = (96, 64) if n <= 4 else (64, 96)
        done(name, w, h, f"EXIF orientation {n}")

    patches().save(OUT / "p3.jpg", "JPEG", quality=92, icc_profile=P3)
    done("p3.jpg", 96, 64, "Display-P3-like profile: primaries outside sRGB")
    grey_picture().save(OUT / "grey-icc.jpg", "JPEG", quality=92, icc_profile=GREY)
    done("grey-icc.jpg", 96, 64, "grey JPEG with a gamma 1.8 profile")
    base.save(OUT / "progressive.jpg", "JPEG", quality=85, progressive=True)
    done("progressive.jpg", 96, 64, "progressive JPEG")
    # refused by decode, so not one of the document's pictures (tests/decode.rs)
    refused = Path(__file__).parent / "refused"
    refused.mkdir(exist_ok=True)
    base.convert("CMYK").save(refused / "cmyk.jpg", "JPEG", quality=90)

    texture().save(OUT / "texture-srgb.jpg", "JPEG", quality=88, icc_profile=SRGB)
    done(
        "texture-srgb.jpg",
        192,
        128,
        "photo-like JPEG with an sRGB profile (the common case)",
    )
    # a profile that isn't one: the bytes of an APP2 ICC marker with nothing readable in them
    bad = base.copy()
    bad.save(
        OUT / "bad-profile.jpg",
        "JPEG",
        quality=90,
        icc_profile=b"this is not an ICC profile" * 8,
    )
    done("bad-profile.jpg", 96, 64, "JPEG whose embedded profile is garbage")

    # PNG with an embedded profile (iCCP): the patches again, read as the wide profile's colours
    w, h = 96, 64
    pat = patches().load()
    rows = rows_of(w, h, lambda x, y: bytes(pat[x, y]))
    (OUT / "iccp.png").write_bytes(
        png(w, h, 2, 8, rows, before_plte=[iccp_chunk("Test wide gamut", WIDE)])
    )
    done("iccp.png", w, h, "PNG with an iCCP profile (Adobe-like primaries, gamma 2.2)")

    # gAMA only, and a gamma far from sRGB's so "applied" and "ignored" are obvious
    (OUT / "gama.png").write_bytes(png(w, h, 2, 8, rows, before_plte=[gama_chunk(1.0)]))
    done("gama.png", w, h, "PNG with gAMA 1.0 and nothing else")

    # sRGB chunk and a gamma that disagrees with it: which wins?
    (OUT / "srgb-gama.png").write_bytes(
        png(w, h, 2, 8, rows, before_plte=[srgb_chunk(), gama_chunk(1.0)])
    )
    done("srgb-gama.png", w, h, "PNG with sRGB and gAMA 1.0 together")
    # an ordinary gamma (2.2, what sRGB is near) and chromaticities that aren't sRGB's
    (OUT / "gama-chrm.png").write_bytes(
        png(
            w,
            h,
            2,
            8,
            rows,
            before_plte=[gama_chunk(0.45455), chrm_chunk(D65, *P3_PRIMARIES)],
        )
    )
    done("gama-chrm.png", w, h, "PNG with gAMA 0.45455 and cHRM at P3's primaries")

    # chromaticities with no gamma beside them
    (OUT / "chrm.png").write_bytes(
        png(w, h, 2, 8, rows, before_plte=[chrm_chunk(D65, *P3_PRIMARIES)])
    )
    done("chrm.png", w, h, "PNG with cHRM at P3's primaries and no gAMA")

    # eXIf with Orientation 6 on a PNG: the raw picture is 96 x 64
    asym = asymmetric().load()
    arows = rows_of(w, h, lambda x, y: bytes(asym[x, y]))
    (OUT / "exif.png").write_bytes(
        png(w, h, 2, 8, arows, before_plte=[chunk(b"eXIf", exif_orientation(6))])
    )
    done(
        "exif.png",
        64,
        96,
        "PNG with an eXIf chunk, Orientation 6 (96 x 64 stored; 64 x 96 if applied)",
    )

    # 16-bit RGB: x is the high byte, y picks the low byte, so every rounding rule shows
    w16, h16 = 256, 64

    def px16(x, y):
        lo = y * 4
        return struct.pack(
            ">HHH",
            (x << 8) | lo,
            ((255 - x) << 8) | ((lo + 85) & 255),
            (((x * 3) & 255) << 8) | ((lo + 170) & 255),
        )

    (OUT / "rgb16.png").write_bytes(png(w16, h16, 2, 16, rows_of(w16, h16, px16)))
    done(
        "rgb16.png",
        w16,
        h16,
        "16-bit RGB; low bytes cover 0 to 252 for every high byte",
    )

    # 8-bit grey, and grey with alpha
    wg, hg = 96, 64

    def grey(x, y):
        v = round(255 * x / (wg - 1))
        return bytes([v if (y // 8) % 2 == 0 else 255 - v])

    (OUT / "grey.png").write_bytes(png(wg, hg, 0, 8, rows_of(wg, hg, grey)))
    done("grey.png", wg, hg, "8-bit grey")

    def grey_alpha(x, y):
        return bytes([round(255 * x / (wg - 1)), round(255 * y / (hg - 1))])

    (OUT / "grey-alpha.png").write_bytes(png(wg, hg, 4, 8, rows_of(wg, hg, grey_alpha)))
    done(
        "grey-alpha.png", wg, hg, "8-bit grey with alpha, alpha rising down the picture"
    )

    # palette with tRNS, 4 bits per index
    colours = [
        (230, 40, 40), (40, 200, 60), (50, 80, 230), (250, 220, 40), (255, 255, 255), (0, 0, 0),
        (150, 60, 200), (20, 190, 200), (240, 140, 30), (120, 120, 120), (255, 160, 190), (90, 50, 20),
        (200, 230, 90), (30, 30, 110), (180, 180, 255), (0, 130, 90),
    ]  # fmt: skip
    alpha = [255, 255, 255, 255, 128, 64, 255, 255, 200, 255, 32, 255, 255, 255, 255, 0]
    wp, hp = 96, 64
    prow = []
    for y in range(hp):
        idx = [((x // 6) + (y // 8) * 3 + (x * y) // 700) % 16 for x in range(wp)]
        packed = bytearray()
        for i in range(0, wp, 2):
            packed.append((idx[i] << 4) | idx[i + 1])
        prow.append(bytes(packed))
    (OUT / "palette.png").write_bytes(
        png(
            wp,
            hp,
            3,
            4,
            prow,
            plte=b"".join(bytes(c) for c in colours),
            trns=bytes(alpha),
        )
    )
    done(
        "palette.png", wp, hp, "4-bit palette with tRNS (one transparent, several half)"
    )

    # alpha: a table of every colour value against alpha 1 to 32, then a soft disc
    wl, hl = 256, 96

    def low(x, y):
        if y < 32:
            a = y + 1
            return bytes([x, 255 - x, (x * 7) & 255, a])
        dx, dy = x - 128, y - 64
        d = math.hypot(dx, dy)
        a = max(0, min(255, round(255 * (1 - (d - 20) / 24))))
        return bytes([240, 120 + x // 4, 40 + (y - 32) * 3, a])

    (OUT / "low-alpha.png").write_bytes(png(wl, hl, 6, 8, rows_of(wl, hl, low)))
    done(
        "low-alpha.png",
        wl,
        hl,
        "RGBA: alpha 1 to 32 against every colour value, and a soft-edged disc",
    )

    (OUT / "manifest.json").write_text(
        json.dumps(manifest, indent=1, sort_keys=True) + "\n"
    )
    print(f"wrote {len(manifest)} pictures to {OUT}", file=sys.stderr)


if __name__ == "__main__":
    main()
