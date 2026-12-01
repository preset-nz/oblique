//! The closest-font matcher and the substitution built on it (Epic 20, font-catalogue and
//! missing-fonts). A port of `resolveFont` (`src/fonts/resolveFont.ts`) and of `effectiveFont`'s
//! `substituteFor` (`src/fonts/effectiveFont.ts`), so a headless render shapes a text layer whose
//! font isn't installed with the face the window would pick. Pure and deterministic.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::fonts::FontFace;

/// What a text node stores for its font (`FontRef`, `src/fonts/types.ts`): `weight`, `italic`
/// and `category` are captured at pick time so a missing font can still be matched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontRef {
    pub family: String,
    pub style: String,
    pub postscript_name: String,
    pub weight: u16,
    pub italic: bool,
    /// "serif" | "sans" | "mono" | "script" | "display" | "symbol" | "unknown". Anything else
    /// is matched as the sans list.
    pub category: String,
}

impl FontRef {
    /// `fontRefOf`: the fields a node stores, none of a face's other flags.
    pub fn of(face: &FontFace) -> FontRef {
        FontRef {
            family: face.family.clone(),
            style: face.style.clone(),
            postscript_name: face.postscript_name.clone(),
            weight: face.weight,
            italic: face.italic,
            category: face.category.clone(),
        }
    }
}

/// A face picked for a wanted font, and whether it is that very font.
#[derive(Debug, PartialEq)]
pub struct Resolved<'a> {
    pub face: &'a FontFace,
    pub exact: bool,
}

const SANS_PREFERRED: &[&str] = &["Helvetica Neue", "Helvetica"];

fn preferred_families(category: &str) -> &'static [&'static str] {
    match category {
        "serif" => &["Times New Roman", "Times"],
        "mono" => &["Menlo", "Courier New"],
        "script" => &["Snell Roundhand"],
        // sans, display, symbol, unknown, and anything the scene might carry that isn't one
        _ => SANS_PREFERRED,
    }
}

/// Lower is better.
fn score(face: &FontFace, wanted: &FontRef) -> i64 {
    (i64::from(face.weight) - i64::from(wanted.weight)).abs()
        + if face.italic != wanted.italic {
            1000
        } else {
            0
        }
}

/// `String.prototype.localeCompare`, as far as the names that decide a tie need it: letters
/// compare without regard to case, and where only case differs the lower-case one comes first
/// (the ICU default). Not a full collation: accents and punctuation compare by code point.
fn locale_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| {
        for (x, y) in a.chars().zip(b.chars()) {
            if x != y {
                return if x.is_lowercase() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
        }
        a.chars().count().cmp(&b.chars().count())
    })
}

/// Best-scoring face; ties go to the lower family (when `tie_by_family`), then PostScript name.
fn best<'a>(
    faces: impl IntoIterator<Item = &'a FontFace>,
    wanted: &FontRef,
    tie_by_family: bool,
) -> Option<&'a FontFace> {
    let mut winner: Option<(&FontFace, i64)> = None;
    for face in faces {
        let s = score(face, wanted);
        let better = match winner {
            None => true,
            Some((_, winner_score)) if s < winner_score => true,
            Some((w, winner_score)) if s == winner_score => {
                let by_family = if tie_by_family {
                    locale_cmp(&face.family, &w.family)
                } else {
                    Ordering::Equal
                };
                by_family == Ordering::Less
                    || (by_family == Ordering::Equal
                        && locale_cmp(&face.postscript_name, &w.postscript_name) == Ordering::Less)
            }
            Some(_) => false,
        };
        if better {
            winner = Some((face, s));
        }
    }
    winner.map(|(face, _)| face)
}

fn in_family<'a>(faces: &'a [FontFace], family: &str) -> impl Iterator<Item = &'a FontFace> {
    let key = family.to_lowercase();
    faces.iter().filter(move |f| f.family.to_lowercase() == key)
}

/// The closest installed face to `wanted`: the exact PostScript name, then the same family, then
/// the category's preferred families, then the best face of the category, then the sans list,
/// then anything. `None` only when `faces` is empty.
pub fn resolve_font<'a>(wanted: &FontRef, faces: &'a [FontFace]) -> Option<Resolved<'a>> {
    if faces.is_empty() {
        return None;
    }
    if let Some(face) = faces
        .iter()
        .find(|f| f.postscript_name == wanted.postscript_name)
    {
        return Some(Resolved { face, exact: true });
    }
    let found = |face: &'a FontFace| Some(Resolved { face, exact: false });

    if let Some(face) = best(in_family(faces, &wanted.family), wanted, false) {
        return found(face);
    }
    for family in preferred_families(&wanted.category) {
        if let Some(face) = best(in_family(faces, family), wanted, false) {
            return found(face);
        }
    }
    if let Some(face) = best(
        faces.iter().filter(|f| f.category == wanted.category),
        wanted,
        true,
    ) {
        return found(face);
    }
    let sans = faces.iter().filter(|f| {
        SANS_PREFERRED
            .iter()
            .any(|family| family.to_lowercase() == f.family.to_lowercase())
    });
    found(best(sans, wanted, false).unwrap_or(&faces[0]))
}

/// The installed face standing in for `wanted`, or `None` when `wanted` is installed (or when
/// there are no faces to judge by). `substituteFor`.
pub fn substitute_for(wanted: &FontRef, faces: &[FontFace]) -> Option<FontRef> {
    if faces
        .iter()
        .any(|f| f.postscript_name == wanted.postscript_name)
    {
        return None;
    }
    resolve_font(wanted, faces).map(|hit| FontRef::of(hit.face))
}

/// The font `wanted` is shaped with, given the installed faces: itself when installed, else
/// the closest installed face. `effectiveFont`.
pub fn effective_font(wanted: &FontRef, faces: &[FontFace]) -> FontRef {
    substitute_for(wanted, faces).unwrap_or_else(|| wanted.clone())
}

/// The font the text tool places with when nothing else says (`defaultFontRef`).
pub fn default_font_ref(faces: &[FontFace]) -> FontRef {
    let wanted = FontRef {
        family: "Helvetica Neue".into(),
        style: "Regular".into(),
        postscript_name: "HelveticaNeue".into(),
        weight: 400,
        italic: false,
        category: "sans".into(),
    };
    match resolve_font(&wanted, faces) {
        Some(hit) => FontRef::of(hit.face),
        None => wanted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(family: &str, ps: &str, weight: u16, italic: bool, category: &str) -> FontFace {
        FontFace {
            family: family.into(),
            style: "x".into(),
            postscript_name: ps.into(),
            weight,
            italic,
            category: category.into(),
            latin: true,
        }
    }

    fn sans(family: &str, ps: &str, weight: u16, italic: bool) -> FontFace {
        face(family, ps, weight, italic, "sans")
    }

    fn helv() -> Vec<FontFace> {
        vec![
            sans("Helvetica Neue", "HelveticaNeue-Light", 300, false),
            sans("Helvetica Neue", "HelveticaNeue", 400, false),
            sans("Helvetica Neue", "HelveticaNeue-Italic", 400, true),
            sans("Helvetica Neue", "HelveticaNeue-Bold", 700, false),
        ]
    }

    fn ps<'a>(r: Option<Resolved<'a>>) -> &'a str {
        &r.expect("a face").face.postscript_name
    }

    #[test]
    fn returns_an_exact_postscript_hit() {
        let faces = helv();
        let r = resolve_font(&FontRef::of(&faces[3]), &faces).unwrap();
        assert!(r.exact);
        assert_eq!(r.face.postscript_name, "HelveticaNeue-Bold");
    }

    #[test]
    fn picks_the_nearest_weight_in_the_same_family_case_insensitively_matching_italic() {
        let faces = helv();
        let wanted = FontRef::of(&sans("HELVETICA NEUE", "Gone-Semibold", 600, false));
        let r = resolve_font(&wanted, &faces).unwrap();
        assert_eq!(
            r,
            Resolved {
                face: &faces[3],
                exact: false
            }
        );
    }

    #[test]
    fn an_italic_mismatch_loses_to_a_farther_weight_that_matches_italic() {
        let faces = vec![
            sans("Fam", "Fam-Regular", 400, false),
            sans("Fam", "Fam-BoldItalic", 700, true),
        ];
        let wanted = FontRef::of(&sans("Fam", "Fam-Italic", 400, true));
        assert_eq!(ps(resolve_font(&wanted, &faces)), "Fam-BoldItalic");
    }

    #[test]
    fn falls_back_to_the_category_preferred_family_when_the_family_is_missing() {
        let mut faces = helv();
        faces.extend([
            face("Zapfino", "Zapfino", 400, false, "script"),
            face("Times", "Times-Roman", 400, false, "serif"),
            face("Times New Roman", "TimesNewRomanPSMT", 400, false, "serif"),
            face(
                "Times New Roman",
                "TimesNewRomanPS-BoldMT",
                700,
                false,
                "serif",
            ),
        ]);
        let wanted = FontRef::of(&face("Garamond", "Garamond-Bold", 700, false, "serif"));
        assert_eq!(
            resolve_font(&wanted, &faces),
            Some(Resolved {
                face: &faces[7],
                exact: false
            })
        );
    }

    #[test]
    fn uses_the_second_preferred_family_when_the_first_is_not_installed() {
        let mut faces = helv();
        faces.push(face("Times", "Times-Roman", 400, false, "serif"));
        let wanted = FontRef::of(&face("Garamond", "Garamond", 400, false, "serif"));
        assert_eq!(ps(resolve_font(&wanted, &faces)), "Times-Roman");
    }

    #[test]
    fn display_symbol_and_unknown_go_to_the_sans_list() {
        let faces = helv();
        for category in ["display", "symbol", "unknown", "something-new"] {
            let wanted = FontRef::of(&face("Nope", "Nope", 400, false, category));
            assert_eq!(
                ps(resolve_font(&wanted, &faces)),
                "HelveticaNeue",
                "{category}"
            );
        }
    }

    #[test]
    fn takes_the_best_face_of_the_category_ties_by_family_name_when_no_preferred_family_is_installed(
    ) {
        let faces = vec![
            face("Zeta Serif", "Zeta-Regular", 400, false, "serif"),
            face("Alpha Serif", "Alpha-Regular", 400, false, "serif"),
            face("Beta Sans", "Beta-Regular", 400, false, "sans"),
        ];
        let wanted = FontRef::of(&face("Missing", "Missing", 400, false, "serif"));
        assert_eq!(ps(resolve_font(&wanted, &faces)), "Alpha-Regular");
    }

    #[test]
    fn falls_to_the_sans_list_then_the_first_face_when_the_category_has_no_faces() {
        let wanted = FontRef::of(&face("Missing", "Missing", 400, false, "script"));
        assert_eq!(ps(resolve_font(&wanted, &helv())), "HelveticaNeue");
        let odd = vec![
            face("Odd B", "OddB", 400, false, "mono"),
            face("Odd A", "OddA", 400, false, "mono"),
        ];
        assert_eq!(ps(resolve_font(&wanted, &odd)), "OddB");
    }

    #[test]
    fn returns_none_for_an_empty_list() {
        let faces = helv();
        assert_eq!(resolve_font(&FontRef::of(&faces[0]), &[]), None);
    }

    #[test]
    fn is_deterministic() {
        let faces = helv();
        let wanted = FontRef::of(&face("Missing", "Missing", 550, true, "serif"));
        let a = resolve_font(&wanted, &faces);
        assert_eq!(resolve_font(&wanted, &faces), a);
        let reversed: Vec<_> = faces.iter().rev().cloned().collect();
        assert_eq!(
            resolve_font(&wanted, &reversed).map(|r| (r.face.clone(), r.exact)),
            a.map(|r| (r.face.clone(), r.exact))
        );
    }

    #[test]
    fn ties_compare_names_the_way_localecompare_does() {
        // ICU puts "alpha" before "Beta"; a byte compare would not.
        assert_eq!(locale_cmp("alpha", "Beta"), Ordering::Less);
        assert_eq!(locale_cmp("a", "A"), Ordering::Less);
        assert_eq!(locale_cmp("Fam", "Fam"), Ordering::Equal);
        let faces = vec![
            face("Beta Serif", "B-Regular", 400, false, "serif"),
            face("alpha Serif", "a-Regular", 400, false, "serif"),
        ];
        let wanted = FontRef::of(&face("Missing", "Missing", 400, false, "serif"));
        assert_eq!(ps(resolve_font(&wanted, &faces)), "a-Regular");
    }

    #[test]
    fn default_font_ref_resolves_helvetica_neue_regular_when_installed() {
        assert_eq!(default_font_ref(&helv()).postscript_name, "HelveticaNeue");
    }

    #[test]
    fn default_font_ref_is_the_synthetic_ref_when_no_faces_are_available() {
        assert_eq!(
            default_font_ref(&[]),
            FontRef {
                family: "Helvetica Neue".into(),
                style: "Regular".into(),
                postscript_name: "HelveticaNeue".into(),
                weight: 400,
                italic: false,
                category: "sans".into(),
            }
        );
    }

    #[test]
    fn an_installed_font_is_not_substituted_and_a_missing_one_gets_the_closest_face() {
        let faces = helv();
        let installed = FontRef::of(&faces[1]);
        assert_eq!(substitute_for(&installed, &faces), None);
        assert_eq!(effective_font(&installed, &faces), installed);

        let missing = FontRef::of(&face("Garamond", "Garamond-Bold", 700, false, "serif"));
        let sub = substitute_for(&missing, &faces).expect("a substitute");
        assert_eq!(sub.postscript_name, "HelveticaNeue-Bold");
        assert_eq!(effective_font(&missing, &faces), sub);

        // With no faces to judge by the wanted font stands, as in the window before the scan.
        assert_eq!(substitute_for(&missing, &[]), None);
        assert_eq!(effective_font(&missing, &[]), missing);
    }
}
