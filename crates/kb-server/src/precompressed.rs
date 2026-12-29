//! Sends the ready-compressed copy of a built web file.
//!
//! The last step of both web builds writes a `.br` and a `.gz` copy beside
//! each script and style in `dist/assets/`. A browser that accepts one gets
//! that copy, so no proxy has to compress the same bytes for every request,
//! and a daemon without a proxy sends small files too. A `dist` without the
//! copies is served as before.
//!
//! Only for files whose name carries a hash of their content: next to such a
//! name a copy cannot be out of date. A page the daemon rewrites, or a file
//! that keeps its name when it changes, must not come through here.

use axum::{
    body::{Body, Bytes},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Content coding and file suffix, the smaller copy first.
const COPIES: [(&str, &str); 2] = [("br", ".br"), ("gzip", ".gz")];

/// One form of a file, ready to send, with the validator of its bytes.
#[derive(Debug, Clone)]
pub(crate) struct Form {
    coding: Option<&'static str>,
    bytes: Bytes,
    etag: HeaderValue,
}

impl Form {
    pub(crate) fn new(coding: Option<&'static str>, bytes: Vec<u8>) -> Self {
        // Over the bytes that are sent, and with the coding in it: the copies
        // of one file are different things to a cache.
        let hash = hex::encode(&Sha256::digest(&bytes)[..16]);
        let tag = match coding {
            Some(coding) => format!("\"{hash}-{coding}\""),
            None => format!("\"{hash}\""),
        };
        Self {
            coding,
            bytes: bytes.into(),
            etag: HeaderValue::from_str(&tag).expect("hex and a coding name"),
        }
    }

    /// `file` itself, whatever `request` accepts. `None` when it cannot be read.
    pub(crate) fn plain(file: &Path) -> Option<Self> {
        Some(Self::new(None, std::fs::read(file).ok()?))
    }

    /// The form [`respond`] would send.
    pub(crate) fn best(file: &Path, request: &HeaderMap) -> Option<Self> {
        let (coding, bytes) = choose(file, request)?;
        Some(Self::new(coding, bytes))
    }

    /// The answer, or a 304 without a body if `request` names these very bytes.
    /// `headers` are those of the full answer; what describes the body is left
    /// out of a 304.
    pub(crate) fn answer(self, request: &HeaderMap, mut headers: HeaderMap) -> Response<Body> {
        let known = names(request, &self.etag);
        headers.insert(header::ETAG, self.etag);
        if known {
            headers.remove(header::CONTENT_TYPE);
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::NOT_MODIFIED;
            *resp.headers_mut() = headers;
            return resp;
        }
        if let Some(coding) = self.coding {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
        }
        let mut resp = Response::new(Body::from(self.bytes));
        *resp.headers_mut() = headers;
        resp
    }
}

/// `If-None-Match` names `etag`. A proxy may have marked it as weak (`W/`),
/// which makes no difference for this question.
fn names(request: &HeaderMap, etag: &HeaderValue) -> bool {
    request
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .map(|tag| tag.strip_prefix("W/").unwrap_or(tag))
        .any(|tag| tag == "*" || tag.as_bytes() == etag.as_bytes())
}

/// The coding and the bytes to send for `file`.
fn choose(file: &Path, request: &HeaderMap) -> Option<(Option<&'static str>, Vec<u8>)> {
    COPIES
        .into_iter()
        .filter(|(coding, _)| accepts(request, coding))
        .find_map(|(coding, suffix)| Some((Some(coding), read_copy(&beside(file, suffix))?)))
        .or_else(|| Some((None, std::fs::read(file).ok()?)))
}

/// The answer for `file`: the best copy `request` accepts, else the file.
/// `None` when nothing can be read. The caller sets the content type, which is
/// the one of `file` whatever was sent.
pub fn respond(file: &Path, request: &HeaderMap) -> Option<Response<Body>> {
    let (coding, bytes) = choose(file, request)?;
    let mut resp = bytes.into_response();
    if let Some(coding) = coding {
        resp.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
    }
    // On the plain answer too: a shared cache must not hand it, or a copy, to
    // a client that asked for the other.
    resp.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    Some(resp)
}

/// The bytes of a copy. The callers checked that `file` itself lies inside the
/// `dist`; a link beside it could still lead out of there, and the build
/// writes none, so only a real file counts.
fn read_copy(path: &Path) -> Option<Vec<u8>> {
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    std::fs::read(path).ok()
}

fn beside(file: &Path, suffix: &str) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

/// `Accept-Encoding` names `coding` and does not refuse it with `q=0`. A bare
/// `*` does not count: the plain file is a correct answer to it.
pub(crate) fn accepts(request: &HeaderMap, coding: &str) -> bool {
    request
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|item| {
            let mut parts = item.split(';').map(str::trim);
            parts
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(coding))
                && !parts.any(is_zero_weight)
        })
}

fn is_zero_weight(param: &str) -> bool {
    param.split_once('=').is_some_and(|(key, value)| {
        key.trim().eq_ignore_ascii_case("q") && value.trim().parse::<f32>().is_ok_and(|q| q <= 0.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(file: &Path, accept: Option<&'static str>) -> Response<Body> {
        let mut request = HeaderMap::new();
        if let Some(accept) = accept {
            request.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(accept));
        }
        respond(file, &request).expect("file served")
    }

    fn coding(resp: &Response<Body>) -> Option<&str> {
        resp.headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
    }

    async fn body(resp: Response<Body>) -> Vec<u8> {
        axum::body::to_bytes(resp.into_body(), 1024)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn sends_the_smallest_copy_the_client_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main-abc.js");
        std::fs::write(&file, b"plain").unwrap();
        std::fs::write(dir.path().join("main-abc.js.br"), b"as br").unwrap();
        std::fs::write(dir.path().join("main-abc.js.gz"), b"as gz").unwrap();

        let cases: [(Option<&'static str>, Option<&str>, &[u8]); 9] = [
            (Some("gzip, deflate, br, zstd"), Some("br"), b"as br"),
            (Some("gzip;q=1.0, BR;q=0.2"), Some("br"), b"as br"),
            (Some("gzip, deflate"), Some("gzip"), b"as gz"),
            (Some("br;q=0, gzip"), Some("gzip"), b"as gz"),
            (Some("br; q=0.0, gzip;q=0"), None, b"plain"),
            (Some("identity"), None, b"plain"),
            (Some("*"), None, b"plain"),
            (Some(""), None, b"plain"),
            (None, None, b"plain"),
        ];
        for (accept, want, bytes) in cases {
            let resp = ask(&file, accept);
            assert_eq!(coding(&resp), want, "{accept:?}");
            assert_eq!(
                resp.headers().get(header::VARY).unwrap(),
                "accept-encoding",
                "{accept:?}"
            );
            assert_eq!(body(resp).await, bytes, "{accept:?}");
        }
    }

    /// Two copies with the same bytes are still two things to a cache.
    #[test]
    fn the_validator_tells_bytes_and_codings_apart() {
        let etag = |coding, bytes: &[u8]| Form::new(coding, bytes.to_vec()).etag;
        let plain = etag(None, b"one");
        assert_eq!(plain, etag(None, b"one"));
        assert_ne!(plain, etag(None, b"two"));
        assert_ne!(plain, etag(Some("br"), b"one"));
        assert_ne!(etag(Some("gzip"), b"one"), etag(Some("br"), b"one"));
    }

    #[test]
    fn a_validator_is_found_in_a_list_and_when_marked_weak() {
        let etag = HeaderValue::from_static("\"abc-br\"");
        for (sent, want) in [
            ("\"abc-br\"", true),
            ("W/\"abc-br\"", true),
            ("\"x\", W/\"abc-br\"", true),
            ("*", true),
            ("\"abc\"", false),
            ("abc-br", false),
            ("", false),
        ] {
            let mut request = HeaderMap::new();
            request.insert(header::IF_NONE_MATCH, HeaderValue::from_static(sent));
            assert_eq!(names(&request, &etag), want, "{sent}");
        }
        assert!(!names(&HeaderMap::new(), &etag));
    }

    #[tokio::test]
    async fn a_missing_copy_falls_back_to_the_next_one_then_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main-abc.js");
        std::fs::write(&file, b"plain").unwrap();
        let resp = ask(&file, Some("br, gzip"));
        assert_eq!(coding(&resp), None);
        assert_eq!(body(resp).await, b"plain");

        std::fs::write(dir.path().join("main-abc.js.gz"), b"as gz").unwrap();
        assert_eq!(coding(&ask(&file, Some("br, gzip"))), Some("gzip"));
    }

    #[tokio::test]
    async fn a_link_in_place_of_a_copy_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let dist = dir.path().join("dist");
        std::fs::create_dir(&dist).unwrap();
        let file = dist.join("main-abc.js");
        std::fs::write(&file, b"plain").unwrap();
        let outside = dir.path().join("outside");
        std::fs::write(&outside, b"not for the web").unwrap();
        std::os::unix::fs::symlink(&outside, dist.join("main-abc.js.br")).unwrap();

        let resp = ask(&file, Some("br"));
        assert_eq!(coding(&resp), None);
        assert_eq!(body(resp).await, b"plain");
    }
}
