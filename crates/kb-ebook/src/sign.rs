//! The square icon of an app: one colour to the edge, and letters or a drawing in
//! the middle. Here because this crate has the drawing library and the fonts.

use crate::draw::{self, escape};

/// What the icon shows.
pub struct Sign<'a> {
    /// Colours as SVG writes them.
    pub ground: &'a str,
    pub ink: &'a str,
    /// One to three capitals or digits.
    pub letters: &'a str,
    /// Drawn when there are no letters: an SVG path of lines in a box of 16.
    pub drawing: &'a str,
}

impl Sign<'_> {
    /// A PNG of `size` by `size`. The sign stays within the circle that Android may
    /// cut out of it (80 % of the width), so one picture is fit for every shape.
    pub fn png(&self, size: u32) -> Option<Vec<u8>> {
        let Self {
            ground,
            ink,
            letters,
            drawing,
        } = self;
        let inner = if letters.is_empty() {
            format!(
                r#"<path transform="translate(112 112) scale(18)" d="{drawing}" fill="none" stroke="{ink}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#
            )
        } else {
            let height = match letters.chars().count() {
                1 => 290.0,
                2 => 200.0,
                _ => 132.0,
            };
            // Half the height of the capitals below the middle.
            let base = 256.0 + height * 0.365;
            format!(
                r#"<text x="256" y="{base}" font-family="sans-serif" font-weight="700" font-size="{height}" text-anchor="middle" fill="{ink}">{}</text>"#,
                escape(letters)
            )
        };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512"><rect width="512" height="512" fill="{ground}"/>{inner}</svg>"#
        );
        draw::png(&svg, Some(size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    #[test]
    fn the_sign_is_there_and_inside_the_round_mask() {
        for letters in ["WWW", "MMM", "WM", "ÉÅ", "W", "I", ""] {
            let sign = Sign {
                ground: "#7aa9ff",
                ink: "#16171a",
                letters,
                drawing: "M4.5 2.5h-2v11h2M11.5 2.5h2v11h-2M5.5 6h5M5.5 10h5",
            };
            for size in [192_u32, 512] {
                let page = Pixmap::decode_png(&sign.png(size).unwrap()).unwrap();
                assert_eq!((page.width(), page.height()), (size, size));
                let ground = page.pixel(0, 0).unwrap();
                assert_eq!((ground.red(), ground.alpha()), (0x7a, 0xff));
                let middle = size as f32 / 2.0;
                let mut drawn = 0;
                for (i, _) in page
                    .pixels()
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| **p != ground)
                {
                    let (x, y) = (i as u32 % size, i as u32 / size);
                    let far = (x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle);
                    assert!(far <= middle * 0.8, "{letters:?} at {size}: {x}, {y}");
                    drawn += 1;
                }
                assert!(drawn > size, "{letters:?} at {size} shows nothing");
            }
        }
    }
}
