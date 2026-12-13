/// TOUCHFIX — `kb sessions show` must survive a touches lane that is still
/// computing, failing, or hanging past the client timeout.
mod touches_pending {
    use crate::common;
    use assert_cmd::Command;

    /// Stub daemon: identity + a session detail + empty sub-resources, with
    /// `/touches` behaving per `mode` (`pending` | `error` | `hang`).
    fn stub(mode: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = req.lines().next().unwrap_or("").to_string();
                    let (status, body) = if line.contains("/api/identity") {
                        ("200 OK", "{}".to_string())
                    } else if line.contains("/touches") {
                        match mode {
                            "pending" => (
                                "200 OK",
                                r#"{"artifact_ids":[],"confidence":"exact","artifacts":[],"pending":true}"#
                                    .to_string(),
                            ),
                            "error" => ("500 Internal Server Error", "{}".to_string()),
                            _ => {
                                std::thread::sleep(std::time::Duration::from_secs(6));
                                return;
                            }
                        }
                    } else if line.contains("/api/sessions/") {
                        (
                            "200 OK",
                            r#"{"message_count":7,"first_user_prompt":"synthetic prompt"}"#
                                .to_string(),
                        )
                    } else {
                        ("404 Not Found", "{}".to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                });
            }
        });
        format!("http://{addr}")
    }

    fn run(mode: &'static str, extra: &[&str]) -> (String, String) {
        let url = stub(mode);
        let tmp = tempfile::tempdir().unwrap();
        let mut cmd = Command::cargo_bin("kb").unwrap();
        let secs = if mode == "hang" {
            "1".to_string()
        } else {
            common::http_timeout_secs()
        };
        cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", secs)
            .env("XDG_CACHE_HOME", tmp.path())
            .args(["sessions", "show", "stub-sid-1", "--daemon", &url])
            .args(extra);
        let out = cmd.assert().success().get_output().clone();
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    const LINE: &str = "touched artifacts: still being computed (run again shortly)";

    #[test]
    fn pending_lane_prints_the_rest_and_one_line() {
        let (out, _) = run("pending", &[]);
        assert!(out.contains(LINE), "{out}");
        assert!(
            out.contains("synthetic prompt"),
            "the rest is printed: {out}"
        );
        assert_eq!(out.matches("still being computed").count(), 1);
    }

    #[test]
    fn failing_lane_is_not_a_failed_command() {
        let (out, _) = run("error", &[]);
        assert!(out.contains(LINE), "{out}");
        assert!(out.contains("synthetic prompt"), "{out}");
    }

    #[test]
    fn hanging_lane_times_out_into_the_same_line() {
        let (out, _) = run("hang", &[]);
        assert!(out.contains(LINE), "{out}");
        assert!(out.contains("synthetic prompt"), "{out}");
    }

    #[test]
    fn json_carries_the_wire_pending_flag() {
        let (out, _) = run("pending", &["--json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["touches"]["pending"], serde_json::json!(true));
        let (out, _) = run("error", &["--json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["touches"], serde_json::json!({"pending": true}));
    }
}
