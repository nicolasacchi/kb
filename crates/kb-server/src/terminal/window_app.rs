//! A window about one project or one named group as an app of its own on a phone:
//! its web app manifest and its icon.
//!
//! Such an app lives under `/w/g/<group id>/` or `/w/p/<project>/`, the last slash
//! included: that path is its `id` and its `scope`, so two of them never share
//! addresses. Without the slash the address is only a way in and belongs to kb
//! itself (`routes::spa`).
//!
//! The name of a group is data of the terminal tier, so the one route here has
//! [`gate_browser_read`] as its first statement. Nothing else of a terminal is in
//! an answer, and the runner is not asked.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use super::gate::{disabled, gate_browser_read};
use super::groups;
use super::prompts::no_store;
use crate::middleware::Identity;
use crate::routes::spa::percent_encode_path_segment;
use crate::state::KbHandles;

/// The ink of the signs, and what is behind the app while it starts.
const DARK: &str = "#16171a";
/// The colours of the projects in the left column (`--prov-hue-0` to `-7` of the
/// theme `kb-classic-dark`), in the order `projectIcons.ts` counts them.
const HUES: [&str; 8] = [
    "#d77a6a", "#7aa9ff", "#7eb98f", "#e0a0b8", "#d8a04b", "#7ac9d8", "#c79ae0", "#aaa2ff",
];
/// Signs for a name without a letter our font has: those of the page's headings
/// (`Group` and `Folder` of `ui/src/icons.tsx`), in a box of 16.
const GROUP_SIGN: &str = "M4.5 2.5h-2v11h2M11.5 2.5h2v11h-2M5.5 6h5M5.5 10h5";
const PROJECT_SIGN: &str =
    "M2 4.5a1 1 0 0 1 1-1h3l1.4 1.6H13a1 1 0 0 1 1 1V11a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z";
/// As in the page (`scopeHere.ts`).
const MAX_PROJECT_CHARS: usize = 256;

/// What a window is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Window {
    Group(String),
    Project(String),
}

impl Window {
    /// `kind` and `key` as they stand in the address, decoded.
    fn new(kind: &str, key: &str) -> Option<Self> {
        match kind {
            "g" if groups::is_group_id(key) => Some(Self::Group(key.to_owned())),
            // The name of a folder; `.` and `..` would be steps of a path.
            "p" if !matches!(key, "" | "." | "..")
                && key.chars().count() <= MAX_PROJECT_CHARS
                && !key.chars().any(|c| c == '/' || c.is_control()) =>
            {
                Some(Self::Project(key.to_owned()))
            }
            _ => None,
        }
    }

    fn key(&self) -> &str {
        match self {
            Self::Group(key) | Self::Project(key) => key,
        }
    }

    /// `g/<id>` or `p/<name>`, safe in an address and in an attribute.
    fn path(&self) -> String {
        let kind = if matches!(self, Self::Group(_)) {
            "g"
        } else {
            "p"
        };
        format!("{kind}/{}", percent_encode_path_segment(self.key()))
    }
}

/// The manifest a page at `path` (no slash in front) links to; `None` for every
/// page that is no such app. It comes from the address alone: whether the group
/// exists is for the caller of the route to learn, not for who asks for a page.
pub(crate) fn manifest_href(path: &str) -> Option<String> {
    let mut parts = path.strip_prefix("w/")?.splitn(3, '/');
    let (kind, key) = (parts.next()?, parts.next()?);
    parts.next()?;
    let window = Window::new(kind, &kb_core::reader_html::percent_decode(key))?;
    Some(format!(
        "/api/windows/{}/manifest.webmanifest",
        window.path()
    ))
}

#[derive(Serialize)]
struct Manifest<'a> {
    id: &'a str,
    start_url: String,
    scope: &'a str,
    name: &'a str,
    short_name: &'a str,
    description: &'static str,
    display: &'static str,
    background_color: &'static str,
    theme_color: &'static str,
    icons: Vec<ManifestIcon>,
}

#[derive(Serialize)]
struct ManifestIcon {
    src: String,
    sizes: String,
    r#type: &'static str,
    purpose: &'static str,
}

/// The name on the phone. A project or group named as the app itself would put two
/// icons with the same word side by side.
fn shown_name(name: &str) -> &str {
    if name.trim().eq_ignore_ascii_case("kb") {
        "kb terminals"
    } else {
        name
    }
}

fn manifest(window: &Window, name: &str) -> String {
    let path = window.path();
    let home = format!("/w/{path}/");
    let sign = Sign::of(window, name);
    let icon = |(size, purpose): (u32, &'static str)| ManifestIcon {
        // The sign is in the address: a browser sees by it that the icon changed.
        src: format!("/api/windows/{path}/icon-{size}.png?v={}", sign.version()),
        sizes: format!("{size}x{size}"),
        r#type: "image/png",
        purpose,
    };
    let manifest = Manifest {
        id: &home,
        start_url: format!("{home}terminals"),
        scope: &home,
        name,
        short_name: name,
        description: match window {
            Window::Group(_) => "The terminals of one group",
            Window::Project(_) => "The terminals of one project",
        },
        display: "standalone",
        background_color: DARK,
        theme_color: DARK,
        icons: [
            (192, "any"),
            (512, "any"),
            (192, "maskable"),
            (512, "maskable"),
        ]
        .map(icon)
        .into(),
    };
    serde_json::to_string(&manifest).unwrap_or_default()
}

/// What the icon shows: a colour, and letters or a drawing.
#[derive(Debug, PartialEq, Eq)]
struct Sign {
    hue: usize,
    letters: String,
    drawing: &'static str,
}

impl Sign {
    fn of(window: &Window, name: &str) -> Self {
        Self {
            hue: hue(window.key()),
            letters: letters(name),
            drawing: match window {
                Window::Group(_) => GROUP_SIGN,
                Window::Project(_) => PROJECT_SIGN,
            },
        }
    }

    fn version(&self) -> String {
        format!("{}{}", self.hue, hex::encode(&self.letters))
    }

    fn png(&self, size: u32) -> Option<Vec<u8>> {
        let sign = kb_ebook::Sign {
            ground: HUES[self.hue],
            ink: DARK,
            letters: &self.letters,
            drawing: self.drawing,
        };
        sign.png(size)
    }
}

/// `fnv1a(key) % 8` of `web/src/lib/derive.ts`, so that a project has its colour of
/// the left column.
fn hue(key: &str) -> usize {
    let hash = key.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    hash as usize % HUES.len()
}

/// One to three capitals or digits: the first ones of the first words, or the two
/// first of a single word. Empty when the font has none of them, as for a name in
/// Chinese or of emoji only.
fn letters(name: &str) -> String {
    let name: String = name.nfc().filter(|c| !matches!(c, '\'' | '’')).collect();
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .map(|word| word.chars().filter_map(capital).take(2).collect())
        .filter(|word: &String| !word.is_empty())
        .collect();
    match words.as_slice() {
        [one] => one.clone(),
        several => several
            .iter()
            .take(3)
            .filter_map(|word| word.chars().next())
            .collect(),
    }
}

/// `c` as a capital our font has, without its accents when it only has it so.
fn capital(c: char) -> Option<char> {
    let has = |c: &char| {
        c.is_ascii_alphanumeric()
            || (c.is_alphabetic() && matches!(c, '\u{c0}'..='\u{17f}' | '\u{386}'..='\u{3ce}'))
    };
    let upper = |c: char| c.to_uppercase().next().filter(has);
    upper(c).or_else(|| upper(c.nfd().next()?))
}

/// The one route: `manifest.webmanifest`, `icon-192.png` or `icon-512.png` of a
/// window. A group that is closed still has its name; one that is gone is a 404.
///
/// An icon may be kept by the browser. Chrome reads it again without cookies when
/// it makes the Android app, which behind a login only its own copy can answer.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Path((kind, key, file)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(refused) = gate_browser_read(&state, &headers, &identity).await {
        return refused;
    }
    let Some(window) = Window::new(&kind, &key) else {
        return disabled();
    };
    let name = match &window {
        Window::Project(name) => name.clone(),
        Window::Group(id) => match groups::name_of(&state, id).await {
            Ok(Some(name)) => name,
            Ok(None) => return disabled(),
            Err(refused) => return refused,
        },
    };
    let size = match file.as_str() {
        "manifest.webmanifest" => {
            let kind = [(header::CONTENT_TYPE, "application/manifest+json")];
            return no_store((kind, manifest(&window, shown_name(&name))).into_response());
        }
        "icon-192.png" => 192,
        "icon-512.png" => 512,
        _ => return disabled(),
    };
    let draw = move || Sign::of(&window, shown_name(&name)).png(size);
    match tokio::task::spawn_blocking(draw).await {
        Ok(Some(png)) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            png,
        )
            .into_response(),
        _ => no_store(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "g_0123456789ab";

    fn group() -> Window {
        Window::new("g", G).unwrap()
    }

    #[test]
    fn a_page_of_such_an_app_links_to_its_own_manifest_and_no_other_page_does() {
        let href = |path: &str| manifest_href(path);
        let own = format!("/api/windows/g/{G}/manifest.webmanifest");
        for path in ["", "terminals", "terminals/t1", "a/kb/notes/x.html"] {
            assert_eq!(href(&format!("w/g/{G}/{path}")), Some(own.clone()));
        }
        assert_eq!(
            href("w/p/my%20site.it/terminals").unwrap(),
            "/api/windows/p/my%20site.it/manifest.webmanifest"
        );
        // Nothing of the address reaches the page as it came.
        assert_eq!(
            href("w/p/a\"><script>/x").unwrap(),
            "/api/windows/p/a%22%3E%3Cscript%3E/manifest.webmanifest"
        );
        for path in [
            // The way in, which goes on at /terminals.
            format!("w/g/{G}"),
            "w/p/kb".into(),
            "w/g/nothing/terminals".into(),
            "w/p//terminals".into(),
            "w/p/%2E%2E/terminals".into(),
            "w/p/a%2Fb/terminals".into(),
            "w/x/kb/terminals".into(),
            "terminals".into(),
            String::new(),
        ] {
            assert_eq!(href(&path), None, "{path}");
        }
    }

    #[test]
    fn the_manifest_is_that_windows_own() {
        let name = "Web \"shop\" </script>";
        let v: serde_json::Value = serde_json::from_str(&manifest(&group(), name)).unwrap();
        let home = format!("/w/g/{G}/");
        assert_eq!((&v["id"], &v["scope"]), (&v["scope"], &home.clone().into()));
        assert_eq!(v["start_url"], format!("{home}terminals"));
        assert_eq!((&v["name"], &v["short_name"]), (&name.into(), &name.into()));
        assert_eq!(v["display"], "standalone");
        let icons = v["icons"].as_array().unwrap();
        for purpose in ["any", "maskable"] {
            for size in ["192x192", "512x512"] {
                let has = |i: &&serde_json::Value| i["purpose"] == purpose && i["sizes"] == size;
                let icon = icons.iter().find(has).unwrap();
                let src = icon["src"].as_str().unwrap();
                assert!(
                    src.starts_with(&format!("/api/windows/g/{G}/icon-")),
                    "{src}"
                );
            }
        }
        // Another name is another icon to the browser, the same name is not.
        assert_eq!(manifest(&group(), name), manifest(&group(), name));
        let other: serde_json::Value = serde_json::from_str(&manifest(&group(), "Fonts")).unwrap();
        assert_ne!(other["icons"][0]["src"], v["icons"][0]["src"]);
        assert_eq!(other["id"], v["id"]);
    }

    #[test]
    fn letters_of_all_kinds_of_names() {
        for (name, says) in [
            ("Fonts", "FO"),
            ("kb", "KB"),
            ("x", "X"),
            ("Web shop", "WS"),
            ("my-site.it", "MSI"),
            ("one two three four", "OTT"),
            ("2027 plan", "2P"),
            ("42", "42"),
            ("Électricité", "ÉL"),
            ("e\u{301}te\u{301}", "ÉT"),
            // The font has this one only without its accents.
            ("\u{1ebf}", "E"),
            ("don't stop", "DS"),
            ("straße", "ST"),
            ("ßa", "SA"),
            ("Ελλάδα", "ΕΛ"),
            ("日本 Tokyo", "TO"),
            ("🚀 launch", "LA"),
            // No letter of these is in the font: the drawing instead.
            ("日本語", ""),
            ("Проект", ""),
            ("مشروع", ""),
            ("🚀🚀", ""),
            ("-- & --", ""),
            ("", ""),
        ] {
            assert_eq!(letters(name), says, "{name}");
        }
    }

    #[test]
    fn a_project_named_as_the_app_is_told_apart() {
        assert_eq!(shown_name("kb"), "kb terminals");
        assert_eq!(shown_name("KB"), "kb terminals");
        assert_eq!(shown_name("kb research"), "kb research");
        assert_eq!(letters(shown_name("kb")), "KT");
    }

    #[test]
    fn a_colour_is_the_one_of_the_left_column() {
        // `fnv1a(s) % 8` of web/src/lib/derive.ts.
        assert_eq!(hue(""), 0x811c_9dc5_usize % 8);
        assert_eq!(hue("a"), 0xe40c_292c_usize % 8);
        assert_eq!(hue("foobar"), 0xbf9c_f968_usize % 8);
    }

    #[test]
    fn every_name_gives_an_icon_of_the_size_that_was_asked() {
        for (kind, key, name) in [("g", G, "Fonts"), ("g", G, "日本語"), ("p", "🚀", "🚀")] {
            let sign = Sign::of(&Window::new(kind, key).unwrap(), name);
            for size in [192_u32, 512] {
                let png = sign.png(size).unwrap();
                let wide = [size.to_be_bytes(), size.to_be_bytes()].concat();
                assert_eq!(png[16..24], wide);
            }
        }
    }
}
