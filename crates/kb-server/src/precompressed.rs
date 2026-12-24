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
    body::Body,
    http::{header, HeaderMap, HeaderValue, Response},
    response::IntoResponse,
};
use std::path::{Path, PathBuf};

/// Content coding and file suffix, the smaller copy first.
const COPIES: [(&str, &str); 2] = [("br", ".br"), ("gzip", ".gz")];

/// The answer for `file`: the best copy `request` accepts, else the file.
/// `None` when nothing can be read. The caller sets the content type, which is
/// the one of `file` whatever was sent.
pub fn respond(file: &Path, request: &HeaderMap) -> Option<Response<Body>> {
    let copy = COPIES
        .into_iter()
        .filter(|(coding, _)| accepts(request, coding))
        .find_map(|(coding, suffix)| Some((coding, read_copy(&beside(file, suffix))?)));
    let mut resp = match copy {
        Some((coding, bytes)) => {
            let mut resp = bytes.into_response();
            resp.headers_mut()
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
            resp
        }
        None => std::fs::read(file).ok()?.into_response(),
    };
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
fn accepts(request: &HeaderMap, coding: &str) -> bool {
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
