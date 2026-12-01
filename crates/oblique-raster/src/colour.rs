//! CSS colour strings, the forms the app writes: the text inspector and the document files hold
//! `#rrggbb` (a colour input's value); `#rgb`, `#rgba` and `#rrggbbaa` are read too, as the
//! render crate reads a background colour. Anything else is refused, naming the string.

use crate::RasterError;

/// Straight (non-premultiplied) RGBA8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

pub fn parse_colour(s: &str) -> Result<Colour, RasterError> {
    let bad = || RasterError::Colour(s.to_string());
    let hex = s.trim().strip_prefix('#').ok_or_else(bad)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let nibble = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).map(|v| v * 17);
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16);
    let parsed = match hex.len() {
        3 => (nibble(0), nibble(1), nibble(2), Ok(255)),
        4 => (nibble(0), nibble(1), nibble(2), nibble(3)),
        6 => (byte(0), byte(2), byte(4), Ok(255)),
        8 => (byte(0), byte(2), byte(4), byte(6)),
        _ => return Err(bad()),
    };
    match parsed {
        (Ok(r), Ok(g), Ok(b), Ok(a)) => Ok(Colour { r, g, b, a }),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_hex_forms() {
        let c = |r, g, b, a| Colour { r, g, b, a };
        assert_eq!(parse_colour("#7fb7ff"), Ok(c(0x7f, 0xb7, 0xff, 255)));
        assert_eq!(parse_colour("#FFF"), Ok(c(255, 255, 255, 255)));
        assert_eq!(parse_colour("#f80a"), Ok(c(255, 136, 0, 170)));
        assert_eq!(parse_colour("#00000080"), Ok(c(0, 0, 0, 128)));
    }

    #[test]
    fn refuses_others_naming_the_string() {
        for s in ["red", "rgb(1,2,3)", "#12", "#12345", "#ggg", "", "7fb7ff"] {
            let e = parse_colour(s).unwrap_err();
            assert_eq!(e, RasterError::Colour(s.to_string()));
            assert!(e.to_string().contains(&format!("{s:?}")), "{e}");
        }
    }
}
