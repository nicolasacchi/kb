//! The one table of invisible characters, shared by the guest tier and the
//! reader-link comment surface so a hidden-text fix lands in both.

/// Characters that render as nothing (or reorder text) and so can hide or
/// disguise content: Unicode general category Cf PLUS the
/// `Default_Ignorable_Code_Point` property (variation selectors, the tag
/// block, Hangul and Braille-style fillers), as inclusive `(first, last)`
/// code point ranges. The workspace has no Unicode table, so the set is
/// written out; the guest module's unit test names every range.
pub const FORMAT_RANGES: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),   // soft hyphen
    (0x034F, 0x034F),   // combining grapheme joiner
    (0x0600, 0x0605),   // Arabic number signs
    (0x061C, 0x061C),   // Arabic letter mark
    (0x06DD, 0x06DD),   // Arabic end of ayah
    (0x070F, 0x070F),   // Syriac abbreviation mark
    (0x0890, 0x0891),   // Arabic pound / piastre mark above
    (0x08E2, 0x08E2),   // Arabic disputed end of ayah
    (0x115F, 0x1160),   // Hangul choseong / jungseong fillers
    (0x17B4, 0x17B5),   // Khmer inherent vowels
    (0x180B, 0x180F),   // Mongolian free variation selectors, vowel separator
    (0x200B, 0x200F),   // zero width space .. right-to-left mark
    (0x2028, 0x2029),   // line and paragraph separators
    (0x202A, 0x202E),   // bidi embeddings and overrides
    (0x2060, 0x206F),   // word joiner .. deprecated format controls (U+2065 included)
    (0x2800, 0x2800),   // braille pattern blank
    (0x3164, 0x3164),   // Hangul filler
    (0xFE00, 0xFE0F),   // variation selectors 1-16
    (0xFEFF, 0xFEFF),   // byte order mark / zero width no-break space
    (0xFFA0, 0xFFA0),   // halfwidth Hangul filler
    (0xFFF0, 0xFFFB),   // reserved default-ignorables, interlinear annotation
    (0x110BD, 0x110BD), // Kaithi number sign
    (0x110CD, 0x110CD), // Kaithi number sign above
    (0x13430, 0x1343F), // Egyptian hieroglyph format controls
    (0x1BCA0, 0x1BCA3), // shorthand format controls
    (0x1D173, 0x1D17A), // musical symbol format controls
    (0xE0000, 0xE0FFF), // tag block and variation selectors supplement
];

/// Is `c` an invisible character of the table above?
pub fn is_format_char(c: char) -> bool {
    let u = c as u32;
    FORMAT_RANGES.iter().any(|&(lo, hi)| u >= lo && u <= hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_covers_each_hiding_family() {
        for c in [
            '\u{00AD}',
            '\u{200B}',
            '\u{2061}',
            '\u{206A}',
            '\u{FE0F}',
            '\u{3164}',
            '\u{2800}',
            '\u{E0041}',
        ] {
            assert!(is_format_char(c), "{c:?}");
        }
        for c in ['a', ' ', '\n', '\u{200A}'] {
            assert!(!is_format_char(c), "{c:?}");
        }
    }
}
