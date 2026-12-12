//! term-int integration tests for the T16 mirror (`kb-term attach`).
//!
//! These drive the real `kb-term` binary on a pty against a fake tap
//! (speaking the T1/T7 wire: `kb-term/1` frames + tap.sock envelopes)
//! and a fake runner (runner.sock JSON RPC). The fake tap's stream is
//! synthetic: S seed lines then L live lines with 3 framed rebuilds,
//! every 50th line a placeholder-row picture (shapes from
//! `fixtures/synth_omp_kitty_stream.py`). The checks port
//! `tools/mirror_standin.py`'s `verify_stream`/`analyze_dump`.
//!
//! Every pty/socket read has a hard deadline; the whole test stays
//! well under any lane timeout. With `KB_TMUX_BIN` unset the tests
//! early-return (pass) so the `workspace-test` lane stays green;
//! with `KB_REQUIRE_TMUX=1` an absent tmux FAILS (same shape as the
//! other term-int lanes — the tests gate on the term-int env, never
//! on `CI`).

use std::io::Read;
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kb_term::wire::{EnvelopeDecoder, ServerFrame, ENV_BINARY, ENV_CONTROL, ENV_TEXT};

// ------------------------------------------------------------------ gate --

fn term_int_gate() -> bool {
    let require = std::env::var("KB_REQUIRE_TMUX").is_ok_and(|v| v == "1");
    let has = std::env::var("KB_TMUX_BIN")
        .is_ok_and(|v| !v.is_empty() && std::path::Path::new(&v).exists());
    if !has {
        if require {
            panic!("KB_REQUIRE_TMUX=1 but KB_TMUX_BIN is unset or missing");
        }
        return false;
    }
    true
}

// ------------------------------------------------------------------- dirs --

static CTR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> TempDir {
        let n = CTR.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("kbt-t16-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// --------------------------------------------------------------- fixtures --

const PLACEHOLDER: [u8; 4] = [0xF4, 0x8E, 0xBB, 0xAE];
const DIACRITICS: &[u32] = &[
    773, 781, 782, 784, 786, 829, 830, 831, 838, 842, 843, 844, 848, 849, 850, 855, 859, 867, 868,
    869, 870, 871, 872, 873, 874, 875, 876, 877, 878, 879, 1155, 1156, 1157, 1158, 1159, 1426,
    1427, 1428, 1429, 1431, 1432, 1433, 1436, 1437, 1438, 1439, 1440, 1441, 1448, 1449, 1451, 1452,
    1455, 1476, 1552, 1553, 1554, 1555, 1556, 1557, 1558, 1559, 1623, 1624, 1625, 1626, 1627, 1629,
    1630, 1750, 1751, 1752, 1753, 1754, 1755, 1756, 1759, 1760, 1761, 1762, 1764, 1767, 1768, 1771,
    1772, 1840, 1842, 1843, 1845, 1846, 1850, 1853, 1855, 1856, 1857, 1859, 1861, 1863, 1865, 1866,
    2027, 2028, 2029, 2030, 2031, 2032, 2033, 2035, 2070, 2071, 2072, 2073, 2075, 2076, 2077, 2078,
    2079, 2080, 2081, 2082, 2083, 2085, 2086, 2087, 2089, 2090, 2091, 2092, 2093, 2385, 2387, 2388,
    3970, 3971, 3974, 3975, 4957, 4958, 4959, 6109, 6458, 6679, 6773, 6774, 6775, 6776, 6777, 6778,
    6779, 6780, 7019, 7021, 7022, 7023, 7024, 7025,
];

fn char_bytes(cp: u32) -> Vec<u8> {
    let mut buf = [0u8; 4];
    char::from_u32(cp)
        .unwrap_or('\u{301}')
        .encode_utf8(&mut buf)
        .as_bytes()
        .to_vec()
}

fn dummy_rgb(n: u32) -> (u8, u8, u8) {
    let pal: [(u8, u8, u8); 6] = [
        (0x66, 0xCF, 0x38),
        (0x21, 0xA0, 0xF0),
        (0xE0, 0x33, 0x10),
        (0x10, 0xC8, 0x6E),
        (0xEE, 0x22, 0x88),
        (0x11, 0x11, 0xDD),
    ];
    if n > 0 && n % 5 == 4 {
        // Adjacent same-colour picture (the rule the diacritic-0 split
        // must still see as a new picture).
        pal[((n - 1) % 6) as usize]
    } else {
        pal[(n % 6) as usize]
    }
}

fn dummy_id(n: u32) -> u32 {
    let (r, g, b) = dummy_rgb(n);
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn picture_line(n: u32, cols: usize) -> Vec<u8> {
    let (r, g, b) = dummy_rgb(n);
    let mut v = Vec::new();
    v.extend_from_slice(format!("L{n:06} ").as_bytes());
    v.extend_from_slice(format!("\x1b[38;2;{r};{g};{b}m").as_bytes());
    v.extend_from_slice(format!("\x1b[58:2::{r}:{g}:{b}m").as_bytes());
    for c in 0..cols {
        v.extend_from_slice(&PLACEHOLDER);
        v.extend_from_slice(&char_bytes(DIACRITICS[0]));
        v.extend_from_slice(&char_bytes(DIACRITICS[c % DIACRITICS.len()]));
    }
    v.extend_from_slice(b"\x1b[39;59m");
    v
}

fn stream_line(n: u32, cols: usize) -> Vec<u8> {
    if n.is_multiple_of(50) {
        picture_line(n, cols)
    } else {
        format!("L{n:06} line {n} lorem ipsum dolor sit amet").into_bytes()
    }
}

/// (seed, live) bytes for the T4 stream: S numbered seed lines (no ED3
/// inside the seed), then L live lines with 3 framed rebuilds at live
/// offsets 100/200/300.
fn build_t4(cols: usize, seed: u32, live: u32) -> (Vec<u8>, Vec<u8>) {
    let mut seed_bytes = Vec::new();
    for n in 1..=seed {
        seed_bytes.extend_from_slice(&stream_line(n, cols));
        seed_bytes.extend_from_slice(b"\r\n");
    }
    let mut live_bytes = Vec::new();
    let mut count = seed;
    for i in 1..=live {
        count += 1;
        live_bytes.extend_from_slice(&stream_line(count, cols));
        live_bytes.extend_from_slice(b"\r\n");
        if [100, 200, 300].contains(&i) {
            live_bytes.extend_from_slice(b"\x1b[?2026h\x1b[H\x1b[2J\x1b[3J");
            for k in 1..=count {
                live_bytes.extend_from_slice(&stream_line(k, cols));
                live_bytes.extend_from_slice(b"\r\n");
            }
            live_bytes.extend_from_slice(b"\x1b[?2026l");
        }
    }
    (seed_bytes, live_bytes)
}

fn hello_frame(session: &str) -> ServerFrame {
    ServerFrame::Hello {
        proto: kb_term::wire::PROTO.into(),
        session: session.to_string(),
        epoch: "00000001".into(),
        harness: kb_term::wire::Harness::Omp,
        bound_sid: None,
        viewer: None,
    }
}

fn profile_frame(cols: u16, rows: u16) -> ServerFrame {
    ServerFrame::Profile {
        xterm: "6.0.0".into(),
        serialize: "0.14.0".into(),
        width: "unicode-graphemes@0.4.0".into(),
        image: "0.9.0".into(),
        cols,
        rows,
        scrollback: 50000,
        scroll_on_erase_in_display: true,
        cell_px_w: 9,
        cell_px_h: 18,
        theme: None,
    }
}

fn image_defs() -> Vec<ServerFrame> {
    let mut out = Vec::new();
    for n in 0u32..6 {
        out.push(ServerFrame::Imagedef {
            seq: 0,
            offset: 0,
            id: dummy_id(n),
            gen: 1,
            sha256: format!("{n:064x}"),
            mime: "image/png".to_string(),
            w: 640 + n * 10,
            h: 400 + n * 5,
            cols: 120,
            rows: 40,
        });
    }
    out
}

fn text_env(viewer: &str, frame: &ServerFrame) -> Vec<u8> {
    let json = serde_json::to_string(frame).expect("frame json");
    let body = kb_term::wire::s2c_body(viewer, json.as_bytes()).expect("s2c");
    kb_term::wire::encode_envelope(ENV_TEXT, &body).expect("env")
}

fn bin_env(viewer: &str, offset: u64, payload: &[u8]) -> Vec<u8> {
    let body = kb_term::wire::s2c_body(viewer, &kb_term::wire::encode_binary(offset, payload))
        .expect("s2c");
    kb_term::wire::encode_envelope(ENV_BINARY, &body).expect("env")
}

// ------------------------------------------------------------- fake runner --

#[derive(Default, Debug)]
struct RunnerLog {
    takes: Vec<(u16, u16, String, bool)>,
    /// EVERY take_size request, refused ones included: (cols, rows, owner, force).
    take_attempts: Vec<(u16, u16, String, bool)>,
    keys: Vec<Vec<u8>>,
    launches: Vec<serde_json::Value>,
    opened_viewers: std::collections::HashSet<String>,
    /// Every viewer that EVER opened (the open-set above is live: ViewerClose
    /// removes from it, hiding the attach's one ViewerOpen from late asserts).
    ever_opened: std::collections::HashSet<String>,
    /// Every request op seen, in order (for failure diagnostics).
    ops: Vec<String>,
    /// Stateful grid owner mode: `take_size` runs the runner's REAL
    /// precedence function against `owner`, and `grid` reports it.
    stateful: bool,
    owner: Option<String>,
    /// Opt-in: hold the FIRST take_size reply until this flag is set (bounded).
    first_take_gate: Option<Arc<std::sync::atomic::AtomicBool>>,
}

struct FakeRunner {
    sock: PathBuf,
    log: Arc<Mutex<RunnerLog>>,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeRunner {
    fn start(dir: &TempDir, session_list: serde_json::Value, take_failures: usize) -> FakeRunner {
        Self::start_inner(dir, session_list, take_failures, 0, 0)
    }

    fn start_failing_viewer_open(
        dir: &TempDir,
        session_list: serde_json::Value,
        viewer_open_failures: usize,
    ) -> FakeRunner {
        Self::start_inner(dir, session_list, 0, viewer_open_failures, 0)
    }

    fn start_failing_keys(
        dir: &TempDir,
        session_list: serde_json::Value,
        keys_failures: usize,
    ) -> FakeRunner {
        Self::start_inner(dir, session_list, 0, 0, keys_failures)
    }

    fn start_inner(
        dir: &TempDir,
        session_list: serde_json::Value,
        take_failures: usize,
        viewer_open_failures: usize,
        keys_failures: usize,
    ) -> FakeRunner {
        let sock = dir.file("runner/runner.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).expect("mkdir runner dir");
        let _ = std::fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).expect("bind runner");
        listener.set_nonblocking(true).expect("nonblocking");
        let log = Arc::new(Mutex::new(RunnerLog::default()));
        let take_failures = Arc::new(Mutex::new(take_failures));
        let viewer_open_failures = Arc::new(Mutex::new(viewer_open_failures));
        let keys_failures = Arc::new(Mutex::new(keys_failures));
        let log2 = log.clone();
        let failures2 = take_failures.clone();
        let viewer2 = viewer_open_failures.clone();
        let keys2 = keys_failures.clone();
        let list = session_list.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || loop {
            if stop2.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let conn = match listener.accept() {
                Ok((c, _)) => c,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => return,
            };
            let reader = conn.try_clone().expect("clone conn");
            let log3 = log2.clone();
            let failures3 = failures2.clone();
            let viewer3 = viewer2.clone();
            let keys3 = keys2.clone();
            let list3 = list.clone();
            std::thread::spawn(move || {
                handle_runner_conn(
                    std::io::BufReader::new(reader),
                    conn,
                    &log3,
                    &failures3,
                    &viewer3,
                    &keys3,
                    list3,
                );
            });
        });
        FakeRunner {
            sock,
            log,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    /// Switch to stateful grid ownership with `owner` as the current owner.
    fn with_owner(self, owner: Option<&str>) -> FakeRunner {
        {
            let mut l = self.log.lock().unwrap();
            l.stateful = true;
            l.owner = owner.map(str::to_string);
        }
        self
    }
    /// Hold the first take_size reply until the returned flag is set.
    fn with_first_take_gate(self) -> (FakeRunner, Arc<std::sync::atomic::AtomicBool>) {
        let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.log.lock().unwrap().first_take_gate = Some(gate.clone());
        (self, gate)
    }
    /// Set the owner as the web (or its release) would.
    fn set_owner(&self, owner: Option<&str>) {
        self.log.lock().unwrap().owner = owner.map(str::to_string);
    }
    fn current_owner(&self) -> Option<String> {
        self.log.lock().unwrap().owner.clone()
    }
    fn recorded_takes(&self) -> Vec<(u16, u16, String, bool)> {
        self.log.lock().unwrap().takes.clone()
    }
    fn recorded_take_attempts(&self) -> Vec<(u16, u16, String, bool)> {
        self.log.lock().unwrap().take_attempts.clone()
    }
    fn recorded_keys(&self) -> Vec<Vec<u8>> {
        self.log.lock().unwrap().keys.clone()
    }
    fn recorded_launches(&self) -> Vec<serde_json::Value> {
        self.log.lock().unwrap().launches.clone()
    }
    fn recorded_opened(&self) -> std::collections::HashSet<String> {
        self.log.lock().unwrap().ever_opened.clone()
    }
    fn recorded_ops(&self) -> Vec<String> {
        self.log.lock().unwrap().ops.clone()
    }
}

impl Drop for FakeRunner {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = std::fs::remove_file(&self.sock);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn handle_runner_conn(
    mut reader: std::io::BufReader<std::os::unix::net::UnixStream>,
    mut stream: std::os::unix::net::UnixStream,
    log: &Arc<Mutex<RunnerLog>>,
    take_failures: &Arc<Mutex<usize>>,
    viewer_open_failures: &Arc<Mutex<usize>>,
    keys_failures: &Arc<Mutex<usize>>,
    session_list: serde_json::Value,
) {
    use std::io::BufRead as _;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let req: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                let resp =
                    r#"{"v":1,"id":null,"status":"err","code":"bad-request","message":"bad json"}"#;
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(b"\n");
                return;
            }
        };
        let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
        let op = req.get("op").and_then(|v| v.as_str()).unwrap_or("");
        log.lock().unwrap().ops.push(op.to_string());
        let mut resp = match op {
            "ping" => serde_json::json!({"status": "ok", "data": {"pong": true}}),
            "list" => serde_json::json!({"status": "ok", "data": session_list}),
            "launch" => {
                log.lock().unwrap().launches.push(req.clone());
                serde_json::json!({"status": "ok", "data": {"id": "newid1234", "pane_pid": 42, "cols": 120, "rows": 40}})
            }
            "take_size" => {
                let cols = req.get("cols").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
                let rows = req.get("rows").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
                let owner = req
                    .get("owner")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let force = req.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                log.lock()
                    .unwrap()
                    .take_attempts
                    .push((cols, rows, owner.clone(), force));
                let gate = log.lock().unwrap().first_take_gate.take();
                if let Some(gate) = gate {
                    let t0 = std::time::Instant::now();
                    while !gate.load(std::sync::atomic::Ordering::SeqCst)
                        && t0.elapsed() < Duration::from_secs(20)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                let mut f = take_failures.lock().unwrap();
                let stateful = log.lock().unwrap().stateful;
                if stateful {
                    let mut l = log.lock().unwrap();
                    match kb_term::runner::grid::decide_take(&l.owner, &owner, force) {
                        Ok(()) => {
                            l.owner = Some(owner.clone());
                            l.takes.push((cols, rows, owner.clone(), force));
                            serde_json::json!({"status": "ok", "data": {"cols": cols, "rows": rows, "owner": owner}})
                        }
                        Err(e) => {
                            serde_json::json!({"status": "err", "code": e.code(), "message": e.message()})
                        }
                    }
                } else if *f > 0 {
                    *f -= 1;
                    serde_json::json!({"status": "err", "code": "grid-owned", "message": "grid is owned by local:999"})
                } else {
                    drop(f);
                    log.lock()
                        .unwrap()
                        .takes
                        .push((cols, rows, owner.clone(), force));
                    serde_json::json!({"status": "ok", "data": {"cols": cols, "rows": rows, "owner": owner}})
                }
            }
            "grid" => {
                let l = log.lock().unwrap();
                if l.stateful {
                    serde_json::json!({"status": "ok", "data": {"cols": 201, "rows": 48, "owner": l.owner}})
                } else {
                    serde_json::json!({"status": "err", "code": "bad-request", "message": "unknown op"})
                }
            }
            "viewer_open" => {
                let viewer = req.get("viewer").and_then(|v| v.as_str()).unwrap_or("");
                let mut f = viewer_open_failures.lock().unwrap();
                if *f > 0 {
                    *f -= 1;
                    serde_json::json!({"status": "err", "code": "viewer-open-failed", "message": "viewer reaped before open"})
                } else {
                    drop(f);
                    log.lock()
                        .unwrap()
                        .opened_viewers
                        .insert(viewer.to_string());
                    log.lock().unwrap().ever_opened.insert(viewer.to_string());
                    serde_json::json!({"status": "ok", "data": {"viewer": viewer}})
                }
            }
            "viewer_close" => {
                let viewer = req.get("viewer").and_then(|v| v.as_str()).unwrap_or("");
                log.lock().unwrap().opened_viewers.remove(viewer);
                serde_json::json!({"status": "ok", "data": {"viewer": viewer}})
            }
            "keys" => {
                use base64::Engine as _;
                // The real runner rejects keys for a viewer that never
                // opened; the fake enforces the same `no-viewer` gate.
                let viewer = req.get("viewer").and_then(|v| v.as_str()).unwrap_or("");
                let mut kf = keys_failures.lock().unwrap();
                if *kf > 0 {
                    *kf -= 1;
                    serde_json::json!({"status": "err", "code": "no-viewer", "message": "viewer reaped during keys"})
                } else if !log.lock().unwrap().opened_viewers.contains(viewer) {
                    serde_json::json!({"status": "err", "code": "no-viewer", "message": "viewer not open"})
                } else {
                    // Key bytes live at req["input"]["bytes_b64"] (the
                    // kind-tagged KeyInput payload).
                    let b64 = req
                        .get("input")
                        .and_then(|i| i.get("bytes_b64"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(b64.as_bytes())
                        .unwrap_or_default();
                    log.lock().unwrap().keys.push(bytes);
                    serde_json::json!({"status": "ok", "data": {}})
                }
            }
            _ => {
                serde_json::json!({"status": "err", "code": "bad-request", "message": "unknown op"})
            }
        };
        resp["id"] = id;
        resp["v"] = serde_json::json!(1);
        let mut s = resp.to_string();
        s.push('\n');
        if stream.write_all(s.as_bytes()).is_err() {
            return;
        }
    }
}

// ----------------------------------------------------------------- fake tap --
/// A re-join's profile size and resize marker (after_ms, cols, rows).
type RejoinScript = ((u16, u16), (u64, u16, u16));

#[derive(Clone)]
struct TapScript {
    cols: u16,
    rows: u16,
    session: String,
    /// Seed/live line counts (default 3000/300).
    seed_lines: u32,
    live_lines: u32,
    /// Per-connection drop points in stream bytes (total seed+live).
    drops: Vec<u64>,
    /// Insert a Clipboard frame mid-live.
    clipboard: bool,
    /// Send image defs.
    defs: bool,
    /// The fake sends the live chunking size.
    chunk: usize,
    /// Delay before the Exit frame (ms), for key/tap races.
    exit_delay_ms: u64,
    /// Append a trigger-bearing line with no trailing LF before Exit
    /// (the held-tail flush pin).
    tail_trigger_no_lf: bool,
    /// During the Exit hold, send one `resize` marker (cols, rows) this
    /// many ms after the hold starts (the tap following a grid change).
    resize_marker: Option<(u64, u16, u16)>,
    /// From the second connection on (a re-join): the profile size the tap
    /// reports and the resize marker it sends, replacing `cols`/`rows` and
    /// `resize_marker` (the tap after a grid change).
    rejoin: Option<RejoinScript>,
}

struct FakeTap {
    sock: PathBuf,
    opens: Arc<Mutex<Vec<serde_json::Value>>>,
    controls: Arc<Mutex<Vec<serde_json::Value>>>,
    /// Per-connection event log (`c<N> +<ms> <what>`), for failure messages.
    events: Arc<Mutex<Vec<String>>>,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl FakeTap {
    fn start(dir: &TempDir, script: TapScript) -> FakeTap {
        let sock = dir.file(&format!("s/{}/tap.sock", script.session));
        std::fs::create_dir_all(sock.parent().unwrap()).expect("mkdir tap dir");
        let _ = std::fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).expect("bind tap");
        listener.set_nonblocking(true).expect("nonblocking");
        let opens = Arc::new(Mutex::new(Vec::new()));
        let controls = Arc::new(Mutex::new(Vec::new()));
        let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let events2 = events.clone();
        let born = Instant::now();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let opens2 = opens.clone();
        let controls2 = controls.clone();
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut conn_index = 0usize;
            let script = script.clone();
            loop {
                if stop2.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let conn = match listener.accept() {
                    Ok((c, _)) => c,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => return,
                };
                let budget = script.drops.get(conn_index).copied().unwrap_or(u64::MAX);
                let opens3 = opens2.clone();
                let controls3 = controls2.clone();
                let ev = TapEvents {
                    log: events2.clone(),
                    conn: conn_index,
                    born,
                };
                ev.note("accepted");
                let mut s = script.clone();
                if conn_index >= 1 {
                    if let Some(((c, r), m)) = s.rejoin {
                        s.cols = c;
                        s.rows = r;
                        s.resize_marker = Some(m);
                    }
                }
                std::thread::spawn(move || {
                    handle_tap_conn(conn, &s, budget, &opens3, &controls3, &ev);
                });
                conn_index += 1;
            }
        });
        FakeTap {
            sock,
            opens,
            controls,
            events,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn recorded_events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
    fn recorded_opens(&self) -> Vec<serde_json::Value> {
        self.opens.lock().unwrap().clone()
    }
    fn wait_control(&self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self
                .controls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.get("t").and_then(|v| v.as_str()) == Some(needle))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for FakeTap {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = std::fs::remove_file(&self.sock);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// One fake-tap connection's handle on the shared event log.
struct TapEvents {
    log: Arc<Mutex<Vec<String>>>,
    conn: usize,
    born: Instant,
}
impl TapEvents {
    fn note(&self, what: &str) {
        let ms = self.born.elapsed().as_millis();
        self.log
            .lock()
            .unwrap()
            .push(format!("c{} +{ms}ms {what}", self.conn));
    }
}

/// The lines of the attach's pty output that contain `needle` (the attach's
/// own `kb-term: tap: <why>; reconnecting` diagnostics name the failed join).
fn lines_containing(out: &[u8], needle: &str) -> Vec<String> {
    String::from_utf8_lossy(out)
        .split(['\n', '\r'])
        .filter(|l| l.contains(needle))
        .map(|l| l.trim().to_string())
        .collect()
}

#[test]
fn lines_containing_extracts_the_attach_diagnostics() {
    let out = [
        "x\x1b[2Jkb-term: tap: tap closed; reconnecting\r\n",
        "plain\n",
        "kb-term: tap: tap gap; reconnecting\n",
    ]
    .concat();
    let out = out.as_bytes();
    assert_eq!(
        lines_containing(out, "kb-term: tap:"),
        vec![
            "x\x1b[2Jkb-term: tap: tap closed; reconnecting".to_string(),
            "kb-term: tap: tap gap; reconnecting".to_string()
        ]
    );
    assert!(lines_containing(b"nothing here", "kb-term: tap:").is_empty());
}

fn handle_tap_conn(
    mut stream: std::os::unix::net::UnixStream,
    script: &TapScript,
    drop_after: u64,
    opens: &Arc<Mutex<Vec<serde_json::Value>>>,
    controls: &Arc<Mutex<Vec<serde_json::Value>>>,
    ev: &TapEvents,
) {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    // 1) The viewer-open control envelope.
    let mut decoder = EnvelopeDecoder::new();
    let mut buf = [0u8; 8192];
    let mut viewer: Option<String> = None;
    let mut resume: Option<serde_json::Value> = None;
    while viewer.is_none() {
        let n = match stream.read(&mut buf) {
            Ok(0) => {
                ev.note("closed by the client before viewer-open");
                return;
            }
            Ok(n) => n,
            Err(e) => {
                ev.note(&format!("read error before viewer-open: {e}"));
                return;
            }
        };
        for env in decoder.push(&buf[..n]).unwrap_or_default() {
            if env.kind == ENV_CONTROL {
                let text = String::from_utf8_lossy(&env.body).into_owned();
                let v: serde_json::Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if v.get("t").and_then(|x| x.as_str()) == Some("viewer-open") {
                    viewer = v.get("viewer").and_then(|x| x.as_str()).map(str::to_string);
                    resume = v.get("resume").cloned();
                    ev.note(&format!("viewer-open resume={resume:?}"));
                    opens.lock().unwrap().push(v);
                }
            }
        }
    }
    let viewer = viewer.unwrap();
    let (seed_bytes, live_bytes) =
        build_t4(script.cols as usize, script.seed_lines, script.live_lines);
    let total = (seed_bytes.len() + live_bytes.len()) as u64;
    let is_resume = resume.as_ref().is_some_and(|r| r.as_object().is_some());
    let resume_offset: u64 = resume
        .as_ref()
        .and_then(|r| r.get("offset"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let mut sent: u64 = 0; // stream bytes sent on THIS connection
    let write = |envs: &[Vec<u8>], stream: &mut std::os::unix::net::UnixStream| -> bool {
        for e in envs {
            if stream.write_all(e).is_err() {
                return false;
            }
        }
        true
    };
    // hello always.
    if !write(
        &[text_env(&viewer, &hello_frame(&script.session))],
        &mut stream,
    ) {
        return;
    }
    if is_resume {
        // Same-epoch resume: binary replay of the live bytes from the
        // resume offset onward (no seed, no ED3 — the client already
        // has its scrollback).
        let mut offset: u64 = 0;
        for chunk in live_bytes.chunks(script.chunk) {
            let clen = chunk.len() as u64;
            if offset + clen <= resume_offset {
                offset += clen;
                continue;
            }
            let skip = resume_offset.saturating_sub(offset) as usize;
            let piece = &chunk[skip..];
            if !write(
                &[bin_env(&viewer, offset + skip as u64, piece)],
                &mut stream,
            ) {
                return;
            }
            sent += piece.len() as u64;
            offset += clen;
            if sent >= drop_after {
                drop_and_close(&mut stream);
                return;
            }
        }
        if resume_offset > live_bytes.len() as u64 {
            return;
        }
    } else {
        // Full join: profile, defs, seed, seed binaries (all header 0).
        let mut burst = vec![text_env(&viewer, &profile_frame(script.cols, script.rows))];
        if script.defs {
            for d in image_defs() {
                burst.push(text_env(&viewer, &d));
            }
        }
        burst.push(text_env(
            &viewer,
            &ServerFrame::Seed {
                offset: 0,
                len: seed_bytes.len() as u64,
            },
        ));
        if !write(&burst, &mut stream) {
            return;
        }
        for chunk in seed_bytes.chunks(65_536) {
            if !write(&[bin_env(&viewer, 0, chunk)], &mut stream) {
                return;
            }
            sent += chunk.len() as u64;
            if sent >= drop_after {
                drop_and_close(&mut stream);
                return;
            }
        }
        // Live bytes continue at offset 0 (applied == seed_x == 0).
        let mut offset: u64 = 0;
        for chunk in live_bytes.chunks(script.chunk) {
            if !write(&[bin_env(&viewer, offset, chunk)], &mut stream) {
                return;
            }
            sent += chunk.len() as u64;
            offset += chunk.len() as u64;
            if sent >= drop_after {
                drop_and_close(&mut stream);
                return;
            }
            if script.clipboard && offset >= 2_000 && offset - (chunk.len() as u64) < 2_000 {
                let _ = write(
                    &[text_env(
                        &viewer,
                        &ServerFrame::Clipboard {
                            offset,
                            data_b64: "aGVsbG8=".into(),
                        },
                    )],
                    &mut stream,
                );
            }
        }
    }
    let _ = total;
    if script.tail_trigger_no_lf {
        // A trigger-bearing line with no LF: the rewriter holds it and
        // it must be flushed raw on exit (the held-tail pin).
        let mut tail = Vec::new();
        tail.extend_from_slice(b"TAIL \x1b[38;2;17;34;51m\x1b[58:2::17:34:51m");
        tail.extend_from_slice(&PLACEHOLDER);
        tail.extend_from_slice(&char_bytes(DIACRITICS[0]));
        tail.extend_from_slice(&char_bytes(DIACRITICS[1]));
        tail.extend_from_slice(b"\x1b[39;59m");
        let _ = write(
            &[bin_env(&viewer, live_bytes.len() as u64, &tail)],
            &mut stream,
        );
    }
    // Optional hold before the Exit (typed/clipboard tests write a
    // key while the stream is still flowing): keep reading any
    // control envelopes (the typed notification) during the hold.
    if script.exit_delay_ms > 0 {
        let hold_start = Instant::now();
        let deadline = hold_start + Duration::from_millis(script.exit_delay_ms);
        let mut marker_sent = false;
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .ok();
        while Instant::now() < deadline {
            if let Some((after_ms, cols, rows)) = script.resize_marker {
                if !marker_sent && hold_start.elapsed() >= Duration::from_millis(after_ms) {
                    marker_sent = true;
                    let _ = write(
                        &[text_env(
                            &viewer,
                            &ServerFrame::Resize {
                                seq: 7,
                                offset: live_bytes.len() as u64,
                                cols,
                                rows,
                            },
                        )],
                        &mut stream,
                    );
                }
            }
            let n = match stream.read(&mut buf) {
                Ok(0) => {
                    ev.note("exit hold ended: the client closed the socket");
                    break;
                }
                Ok(n) => n,
                Err(_) => continue,
            };
            for env in decoder.push(&buf[..n]).unwrap_or_default() {
                if env.kind == ENV_CONTROL {
                    let text = String::from_utf8_lossy(&env.body).into_owned();
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                        controls.lock().unwrap().push(v);
                    }
                }
            }
        }
    }
    let exit_ok = write(
        &[text_env(
            &viewer,
            &ServerFrame::Exit {
                seq: 9_999,
                code: Some(0),
                offset: 0,
            },
        )],
        &mut stream,
    );
    ev.note(&format!("exit written ok={exit_ok}"));
    // Drain any trailing typed sent alongside the exit, then close.
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .ok();
    let n = stream.read(&mut buf);
    if let Ok(n) = n {
        for env in decoder.push(&buf[..n]).unwrap_or_default() {
            if env.kind == ENV_CONTROL {
                let text = String::from_utf8_lossy(&env.body).into_owned();
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    controls.lock().unwrap().push(v);
                }
            }
        }
    }
}

fn drop_and_close(stream: &mut std::os::unix::net::UnixStream) {
    // Let the client buffer drain so the drop lands at a
    // deterministic stream position, then cut the socket.
    std::thread::sleep(Duration::from_millis(80));
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn t4_seed_lines() -> u32 {
    3000
}
fn t4_live_lines() -> u32 {
    300
}

// --------------------------------------------------------------- pty bits --

struct PtyProc {
    master: std::fs::File,
    child: Child,
    reader_rx: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    /// Everything the reader thread has collected so far, readable while the
    /// child still runs (`reader_rx` only delivers at exit).
    seen: Arc<Mutex<Vec<u8>>>,
}

fn bin_path() -> String {
    std::env::var("CARGO_BIN_EXE_kb-term").expect("CARGO_BIN_EXE_kb-term")
}

fn spawn_bin(args: &[&str], cols: u16, rows: u16) -> (PtyProc, std::fs::File) {
    let (master, slave) =
        kb_term::pty::open_pty(cols, rows, cols * 9, rows * 18).expect("open pty");
    let child = Command::new(bin_path())
        .args(args)
        .stdin(Stdio::from(std::fs::File::from(
            slave.try_clone().expect("dup slave"),
        )))
        .stdout(Stdio::from(std::fs::File::from(
            slave.try_clone().expect("dup slave"),
        )))
        .stderr(Stdio::from(std::fs::File::from(
            slave.try_clone().expect("dup slave"),
        )))
        .spawn()
        .expect("spawn kb-term");
    drop(slave);
    let master_read = master.try_clone().expect("dup master");
    let (tx, rx) = std::sync::mpsc::channel();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_w = seen.clone();
    std::thread::spawn(move || {
        let mut m = std::fs::File::from(master_read);
        let mut out = Vec::new();
        let mut buf = [0u8; 65536];
        loop {
            match m.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    out.extend_from_slice(&buf[..n]);
                    seen_w.lock().unwrap().extend_from_slice(&buf[..n]);
                }
                // `open_pty` sets the master O_NONBLOCK: a momentarily
                // empty read is EAGAIN, not EOF — retry, or the child
                // blocks forever once the pty buffer fills (it can
                // never exit a test).
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(out);
    });
    let master_write = std::fs::File::from(master);
    let stdin_end = master_write.try_clone().expect("clone master");
    (
        PtyProc {
            master: master_write,
            child,
            reader_rx: Some(rx),
            seen,
        },
        stdin_end,
    )
}

impl PtyProc {
    /// A copy of the bytes the child has written to the pty so far.
    fn peek(&self) -> Vec<u8> {
        self.seen.lock().unwrap().clone()
    }

    fn peek_contains(&self, needle: &str) -> bool {
        count_of(&self.seen.lock().unwrap(), needle) > 0
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> (Option<i32>, Vec<u8>) {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    std::thread::sleep(Duration::from_millis(50));
                    let out = self
                        .reader_rx
                        .take()
                        .and_then(|rx| rx.recv_timeout(Duration::from_secs(2)).ok())
                        .unwrap_or_default();
                    return (status.code(), out);
                }
                Ok(None) => {
                    if Instant::now() > deadline {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        let out = self
                            .reader_rx
                            .take()
                            .and_then(|rx| rx.recv_timeout(Duration::from_secs(2)).ok())
                            .unwrap_or_default();
                        let text = String::from_utf8_lossy(&out).into_owned();
                        let tail = &text[text.len().saturating_sub(2000)..];
                        panic!(
                            "child did not exit within {timeout:?}; captured {} bytes \
                             (session-ended: {}, reconnecting: {}, ed3: {}), tail: {tail:?}",
                            out.len(),
                            text.contains("[session ended"),
                            text.contains("reconnecting"),
                            text.matches("\x1b[3J").count()
                        );
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    let _ = self.child.kill();
                    return (None, Vec::new());
                }
            }
        }
    }
}

// ------------------------------------------------------- condition waits --

/// Generous ceiling for every observable-state wait: a hung attach fails with
/// a dump instead of burning the lane timeout, a slow runner just waits.
const STATE_WAIT: Duration = Duration::from_secs(30);

/// Poll `cond` every 20 ms until it holds. At `deadline` panic naming `what`
/// plus `dump()` (a bounded poll on an observable condition, never a retry).
fn wait_until(
    what: &str,
    deadline: Duration,
    mut cond: impl FnMut() -> bool,
    dump: impl Fn() -> String,
) {
    let end = Instant::now() + deadline;
    loop {
        if cond() {
            return;
        }
        if Instant::now() >= end {
            panic!(
                "timed out after {deadline:?} waiting for {what}\n{}",
                dump()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// One-log diagnosis of a rig + attach: every runner request, the take
/// attempts and takes, the keys, and the tail of the pty output (which
/// carries the attach's own `reconnecting` diagnostics).
fn rig_dump(rig: &Rig, proc: &PtyProc) -> String {
    let seen = proc.peek();
    let text = String::from_utf8_lossy(&seen).into_owned();
    let mut start = text.len().saturating_sub(1_500);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!(
        "take_attempts: {:?}\ntakes: {:?}\nkeys: {:?}\nops: {:?}\ntap opens: {}\n\
         fake tap events: {:?}\nattach diagnostics: {:?}\n\
         pty bytes so far: {} (reconnecting: {}, session ended: {})\npty tail: {:?}",
        rig.runner.recorded_take_attempts(),
        rig.runner.recorded_takes(),
        rig.runner.recorded_keys(),
        rig.runner.recorded_ops(),
        rig.tap.recorded_opens().len(),
        rig.tap.recorded_events(),
        lines_containing(&seen, "kb-term:"),
        seen.len(),
        text.contains("reconnecting"),
        text.contains("[session ended"),
        &text[start..],
    )
}

/// Wait until the attach is connected and has painted stream output: its
/// first take-size request reached the runner (owning attaches) and bytes
/// reached the pty. Replaces the fixed sleep before a key. The attach writes
/// nothing to the pty before its pump loop, and the loop starts only after the
/// take-size round trip and the SIGINT/SIGTERM/SIGWINCH handlers are
/// installed, so this is also the readiness gate before sending a signal.
fn wait_attach_up(rig: &Rig, proc: &PtyProc) {
    wait_until(
        "the attach to take (or be refused) the grid and paint stream output",
        STATE_WAIT,
        || !rig.runner.recorded_take_attempts().is_empty() && !proc.peek().is_empty(),
        || rig_dump(rig, proc),
    );
}

/// Same for a `--watch` attach, which never sends take-size: the viewer
/// opened and bytes reached the pty.
fn wait_watch_up(rig: &Rig, proc: &PtyProc) {
    wait_until(
        "the watch attach to open its viewer and paint stream output",
        STATE_WAIT,
        || !rig.runner.recorded_opened().is_empty() && !proc.peek().is_empty(),
        || rig_dump(rig, proc),
    );
}

/// Wait for `needle` to appear in the pty output.
fn wait_painted(rig: &Rig, proc: &PtyProc, needle: &str) {
    wait_until(
        &format!("{needle:?} on the pty"),
        STATE_WAIT,
        || proc.peek_contains(needle),
        || rig_dump(rig, proc),
    );
}

#[test]
fn wait_until_returns_on_the_condition_and_panics_with_the_dump_at_its_deadline() {
    let mut polls = 0;
    wait_until(
        "third poll",
        Duration::from_secs(5),
        || {
            polls += 1;
            polls >= 3
        },
        || unreachable!("the dump is only built on timeout"),
    );
    assert_eq!(polls, 3, "returns as soon as the condition holds");
    let err = std::panic::catch_unwind(|| {
        wait_until(
            "never",
            Duration::from_millis(80),
            || false,
            || "THE-DUMP".to_string(),
        )
    })
    .expect_err("a condition that never holds must panic at the deadline");
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("waiting for never"), "names the wait: {msg}");
    assert!(msg.contains("THE-DUMP"), "carries the dump: {msg}");
}

// ------------------------------------------------------------- dump logic --

fn strip_csis(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < line.len() {
        if line[i] == 0x1B && i + 1 < line.len() && line[i + 1] == b'[' {
            let mut j = i + 2;
            while j < line.len() && !(0x40..=0x7E).contains(&line[j]) {
                j += 1;
            }
            i = j.saturating_add(1);
            continue;
        }
        out.push(line[i]);
        i += 1;
    }
    out
}

/// Port of the spike `NUM_RE`: `^(?:\x1b\[[0-9;?]*[A-Za-z])*L(\d{6})\b`.
fn num_of(line: &[u8]) -> Option<u32> {
    let stripped = strip_csis(line);
    if stripped.len() < 7 || stripped[0] != b'L' {
        return None;
    }
    let digits = &stripped[1..7];
    if !digits.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if stripped.len() > 7 {
        let after = stripped[7];
        if after.is_ascii_alphanumeric() || after == b'_' {
            return None;
        }
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

#[derive(Debug)]
struct ModelReport {
    ed3_count: usize,
    sync_ok: bool,
    segment_ok: bool,
    last_is_1_to_n: bool,
    highest: u32,
    final_lines: Vec<String>,
    /// Widest visible (escape-stripped) line in the last segment.
    max_visible_width: usize,
}

fn visible_width(line: &str) -> usize {
    let stripped = strip_csis(line.as_bytes());
    let text = String::from_utf8_lossy(&stripped).into_owned();
    kb_term::attach::width::str_width(&text)
}

fn model(capture: &[u8], expect_total: u32) -> ModelReport {
    let text = String::from_utf8_lossy(capture).into_owned();
    let ed3_count = text.matches("\x1b[3J").count();
    // The terminal's exit restore also emits `ESC[?2026l`: one extra
    // close without a matching open.
    let sync_ok = text.matches("\x1b[?2026h").count() + 1 == text.matches("\x1b[?2026l").count();
    let parts: Vec<&str> = text.split("\x1b[3J").collect();
    let mut segment_ok = true;
    let mut last_numbers: Vec<u32> = Vec::new();
    let mut final_lines: Vec<String> = Vec::new();
    let mut max_visible_width = 0usize;
    for (idx, seg) in parts.iter().enumerate().skip(1) {
        let mut nums: Vec<u32> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        for raw in seg.split("\r\n") {
            if let Some(n) = num_of(raw.as_bytes()) {
                nums.push(n);
                lines.push(raw.to_string());
            }
        }
        if nums != (1..=nums.len() as u32).collect::<Vec<_>>() {
            segment_ok = false;
        }
        if idx == parts.len() - 1 {
            last_numbers = nums;
            max_visible_width = final_lines_max_width(&lines, seg);
            final_lines = lines;
        }
    }
    let highest = *last_numbers.iter().max().unwrap_or(&0);
    let last_is_1_to_n = last_numbers == (1..=expect_total).collect::<Vec<_>>();
    ModelReport {
        ed3_count,
        sync_ok,
        segment_ok,
        last_is_1_to_n,
        highest,
        final_lines,
        max_visible_width,
    }
}

fn final_lines_max_width(lines: &[String], _seg: &str) -> usize {
    lines.iter().map(|l| visible_width(l)).max().unwrap_or(0)
}

fn count_occurrences(out: &[u8], needle: &[u8]) -> usize {
    out.windows(needle.len()).filter(|w| *w == needle).count()
}

fn run_python_checkdump(lines: &[String], expect_total: u32) {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let script = manifest.join("tools/mirror_standin.py");
    let dump_dir = TempDir::new();
    let dump = dump_dir.file("dump.txt");
    let mut content = String::new();
    for l in lines {
        content.push_str(l);
        content.push('\n');
    }
    std::fs::write(&dump, content).expect("write dump");
    match Command::new("python3")
        .args([
            "-I",
            &script.to_string_lossy(),
            "--check-dump",
            &dump.to_string_lossy(),
            "--expect-total",
            &expect_total.to_string(),
        ])
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "python check-dump must pass: {text}");
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("python3 not found; skipping T0 check-dump ({e})");
        }
        Err(e) => panic!("python3 spawn: {e}"),
    }
}

// ------------------------------------------------------------------- setup --

fn session_list() -> serde_json::Value {
    serde_json::json!([{
        "id": "abcd1234", "harness": "omp", "cwd": "/tmp", "started_unix": 1,
        "resume_sid": "deadbeef", "pane_pid": 123, "pane_dead": false,
        "exit_code": null, "cols": 201, "rows": 48,
        "bracket_paste_flag": false, "grid_owner": null,
        "conf_version": 2, "anchor_pid": 7, "stale": false
    }])
}

struct Rig {
    _dir: TempDir,
    runner: FakeRunner,
    tap: FakeTap,
    sock_str: String,
}

fn setup_rig(take_failures: usize, script: TapScript) -> Rig {
    let dir = TempDir::new();
    assert_eq!(script.session, "abcd1234");
    std::fs::create_dir_all(dir.file("s/abcd1234")).expect("mkdir session dir");
    let runner = FakeRunner::start(&dir, session_list(), take_failures);
    let tap = FakeTap::start(&dir, script);
    let sock_str = runner.sock.to_string_lossy().into_owned();
    Rig {
        _dir: dir,
        runner,
        tap,
        sock_str,
    }
}

fn setup_rig_owned(owner: Option<&str>, script: TapScript) -> Rig {
    let dir = TempDir::new();
    assert_eq!(script.session, "abcd1234");
    std::fs::create_dir_all(dir.file("s/abcd1234")).expect("mkdir session dir");
    let runner = FakeRunner::start(&dir, session_list(), 0).with_owner(owner);
    let tap = FakeTap::start(&dir, script);
    let sock_str = runner.sock.to_string_lossy().into_owned();
    Rig {
        _dir: dir,
        runner,
        tap,
        sock_str,
    }
}

fn setup_rig_gated(script: TapScript) -> (Rig, Arc<std::sync::atomic::AtomicBool>) {
    let dir = TempDir::new();
    assert_eq!(script.session, "abcd1234");
    std::fs::create_dir_all(dir.file("s/abcd1234")).expect("mkdir session dir");
    let (runner, gate) = FakeRunner::start(&dir, session_list(), 0).with_first_take_gate();
    let tap = FakeTap::start(&dir, script);
    let sock_str = runner.sock.to_string_lossy().into_owned();
    (
        Rig {
            _dir: dir,
            runner,
            tap,
            sock_str,
        },
        gate,
    )
}

fn count_of(out: &[u8], needle: &str) -> usize {
    String::from_utf8_lossy(out).matches(needle).count()
}

fn t4_script() -> TapScript {
    TapScript {
        cols: 201,
        rows: 48,
        session: "abcd1234".into(),
        seed_lines: t4_seed_lines(),
        live_lines: t4_live_lines(),
        drops: vec![],
        clipboard: false,
        defs: true,
        chunk: 65_536,
        exit_delay_ms: 0,
        tail_trigger_no_lf: false,
        resize_marker: None,
        rejoin: None,
    }
}

// ------------------------------------------------------------------- tests --

#[test]
fn attach_t4_seed_then_3_rebuilds_last_segment_1_to_n_once() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    // Hold the Exit so a keystroke can be written while the attach is
    // live; the keys assertion then exercises a real forward.
    script.exit_delay_ms = 3_000;
    let rig = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_attach_up(&rig, &proc.0);
    proc.1.write_all(b"T").expect("write key");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(25));
    let report = model(&out, 3300);
    assert_eq!(code, Some(0), "normal exit");
    assert_eq!(report.ed3_count, 4, "mirror's ED3 + 3 rebuilds");
    assert!(report.sync_ok, "balanced ?2026");
    assert!(report.segment_ok, "every segment is 1..len consecutive");
    assert!(report.last_is_1_to_n, "last segment is 1..3300");
    assert!(
        report.max_visible_width <= 200,
        "every visible line <= 200 cells at cols=201, got {}",
        report.max_visible_width
    );
    assert!(
        out.windows(PLACEHOLDER.len()).all(|w| w != PLACEHOLDER),
        "zero U+10EEEE"
    );
    let labels = count_occurrences(&out, b"on web]");
    assert!(labels >= 66, "a label per 50th line, got {labels}");
    assert!(
        out.windows(b"[session ended: code 0]".len())
            .any(|w| w == b"[session ended: code 0]"),
        "exit prints the code"
    );
    assert!(
        out.windows(b"\x1b[?2026l".len())
            .any(|w| w == b"\x1b[?2026l"),
        "restore sequence"
    );
    assert!(
        !rig.runner.recorded_takes().is_empty(),
        "attach took the grid"
    );
    assert_eq!(rig.runner.recorded_takes().len(), 1);
    assert!(
        rig.runner
            .recorded_opened()
            .iter()
            .any(|v| v.starts_with("local:")),
        "the client opened a local:<pid> viewer (hidden-client keys need it); opened: {:?}",
        rig.runner.recorded_opened()
    );
    assert_eq!(
        rig.runner.recorded_keys(),
        vec![b"T".to_vec()],
        "the written key was forwarded to the hidden client"
    );
    run_python_checkdump(&report.final_lines, 3300);
}
#[test]
fn attach_t4_truncated_capture_is_flagged() {
    if !term_int_gate() {
        return;
    }
    // The truncation check runs on the ACTUAL capture of a real attach
    // (a small stream for speed), cut at 90%: the model MUST flag it.
    let mut script = t4_script();
    script.seed_lines = 300;
    script.live_lines = 30;
    let rig = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(15));
    assert_eq!(code, Some(0));
    assert!(model(&out, 330).last_is_1_to_n, "full capture is 1..330");
    let cut = (out.len() as f64 * 0.9) as usize;
    let report = model(&out[..cut], 330);
    assert!(
        report.highest < 330,
        "truncated capture flagged (highest {} < 330)",
        report.highest
    );
    assert!(!report.last_is_1_to_n);
}

#[test]
fn attach_four_forced_drops_equals_undropped() {
    if !term_int_gate() {
        return;
    }
    // Undropped run.
    let rig_u = setup_rig(0, t4_script());
    std::thread::sleep(Duration::from_millis(100));
    let mut proc_u = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig_u.sock_str],
        201,
        48,
    );
    let (code_u, out_u) = proc_u.0.wait_for_exit(Duration::from_secs(20));
    assert_eq!(code_u, Some(0));
    let report_u = model(&out_u, 3300);
    assert!(report_u.last_is_1_to_n);
    // Dropped run: 4 mid-stream drops, ALL past the seed (budgets are
    // stream bytes per connection, and the seed alone exceeds the old
    // budget). A drop mid-seed would force a full rejoin with a fresh
    // ED3, so the offsets are kept well past the seed's end.
    let mut script = t4_script();
    script.drops = vec![400_000, 30_000, 30_000, 30_000];
    let rig_d = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc_d = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig_d.sock_str],
        201,
        48,
    );
    let (code_d, out_d) = proc_d.0.wait_for_exit(Duration::from_secs(30));
    assert_eq!(
        code_d,
        Some(0),
        "dropped run exits 0; ops: {:?}; tail: {:?}",
        rig_d.runner.recorded_ops(),
        String::from_utf8_lossy(&out_d[out_d.len().saturating_sub(1500)..])
    );
    let report_d = model(&out_d, 3300);
    assert!(report_d.last_is_1_to_n);
    // Reconnects interleave stderr progress lines on the pty, so byte
    // equality cannot hold; the MODEL must match exactly.
    assert_eq!(report_d.ed3_count, report_u.ed3_count, "same ED3 count");
    assert_eq!(
        report_d.final_lines, report_u.final_lines,
        "model content equals the undropped run"
    );
    // The reconnects exercised ResumeFrom (at least one resume open).
    assert!(
        rig_d
            .tap
            .recorded_opens()
            .iter()
            .any(|o| o.get("resume").is_some_and(|r| !r.is_null())),
        "resume was requested after drops"
    );
}

#[test]
fn attach_watch_sends_no_takesize_and_reads_no_stdin() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.exit_delay_ms = 2_000;
    let rig = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &[
            "attach",
            "abcd1234",
            "--watch",
            "--runner-sock",
            &rig.sock_str,
        ],
        201,
        48,
    );
    // stdin bytes ARE written mid-run; a watch must still never read
    // them (no keys, no take-size), and the stream still completes.
    wait_watch_up(&rig, &proc.0);
    proc.1.write_all(b"w").expect("write stdin in watch");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(20));
    assert_eq!(code, Some(0));
    assert!(
        rig.runner.recorded_takes().is_empty(),
        "watch sends no take-size"
    );
    assert!(rig.runner.recorded_keys().is_empty(), "watch sends no keys");
    let report = model(&out, 3300);
    assert!(report.last_is_1_to_n);
}

#[test]
fn attach_under_a_web_owner_never_takes_the_grid_until_the_web_releases() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.exit_delay_ms = 7_000;
    let rig = setup_rig_owned(Some("kb-term"), script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_attach_up(&rig, &proc.0);
    // Two keys inside the 10 s window: both refused, ONE notice.
    proc.1.write_all(b"k").expect("first key");
    std::thread::sleep(Duration::from_millis(300));
    proc.1.write_all(b"k").expect("second key");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        rig.runner.recorded_takes().is_empty(),
        "a key under a web owner takes nothing: {:?}",
        rig.runner.recorded_takes()
    );
    assert!(
        rig.runner.recorded_keys().is_empty(),
        "a key under a web owner forwards nothing"
    );
    assert_eq!(
        rig.runner.current_owner().as_deref(),
        Some("kb-term"),
        "the web still owns the grid"
    );
    // The web releases: the next key takes the grid and the attach types.
    rig.runner.set_owner(None);
    proc.1.write_all(b"k").expect("take key");
    wait_until(
        "the key after the release to take the grid",
        STATE_WAIT,
        || !rig.runner.recorded_takes().is_empty(),
        || rig_dump(&rig, &proc.0),
    );
    let takes = rig.runner.recorded_takes();
    assert!(!takes.is_empty(), "the key after release takes the grid");
    assert!(takes[0].2.starts_with("local:"), "taken by the attach");
    assert!(takes[0].3, "the fallback take key is a forced take");
    proc.1.write_all(b"T").expect("typed key");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(30));
    assert_eq!(code, Some(0));
    assert!(
        count_of(&out, "web panel owns the grid") >= 1,
        "the web-owner status line is painted"
    );
    assert_eq!(
        count_of(&out, "web panel owns the grid"),
        count_of(&out, "\x1b[0;7mweb panel owns the grid"),
        "every paint of the notice is the status-line paint (reverse video on the last row)"
    );
    assert_eq!(
        count_of(&out, "release it there"),
        0,
        "no notice line is written at the mirror's cursor any more"
    );
    assert!(
        !rig.runner.recorded_keys().is_empty(),
        "after the take the attach forwards keys again"
    );
    assert_eq!(
        rig.runner
            .recorded_keys()
            .iter()
            .filter(|k| k.as_slice() == b"k")
            .count(),
        0,
        "the refused and the take keys were never forwarded"
    );
}

#[test]
fn an_owning_attach_that_loses_the_grid_watches_and_never_retakes() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.exit_delay_ms = 6_000;
    script.resize_marker = Some((1_500, 120, 40));
    let rig = setup_rig_owned(None, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_until(
        "the attach to take the grid",
        STATE_WAIT,
        || !rig.runner.recorded_takes().is_empty(),
        || rig_dump(&rig, &proc.0),
    );
    assert_eq!(
        rig.runner.recorded_takes().len(),
        1,
        "the attach took the grid"
    );
    // The web takes the grid (no force); the tap then streams the marker.
    rig.runner.set_owner(Some("kb-term"));
    wait_painted(&rig, &proc.0, "web panel owns the grid");
    proc.1.write_all(b"k").expect("key after the loss");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        rig.runner.recorded_takes().len(),
        1,
        "the attach never retakes the grid on its own or on a key"
    );
    assert!(
        rig.runner.recorded_keys().is_empty(),
        "no key reaches the session while the web owns the grid"
    );
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(30));
    assert_eq!(code, Some(0), "the session is never killed or detached");
    assert!(
        count_of(&out, "web panel owns the grid") >= 1,
        "losing the grid shows the web status line"
    );
    assert_eq!(
        count_of(&out, "web panel owns the grid"),
        count_of(&out, "\x1b[0;7mweb panel owns the grid"),
        "the notice only ever goes through the status-line paint"
    );
}

#[test]
fn a_grid_marker_while_the_attach_still_owns_the_grid_changes_nothing() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.exit_delay_ms = 4_000;
    script.resize_marker = Some((800, 120, 40));
    let rig = setup_rig_owned(None, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    std::thread::sleep(Duration::from_millis(2_500));
    proc.1.write_all(b"T").expect("typed key");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(30));
    assert_eq!(code, Some(0));
    assert_eq!(count_of(&out, "owns the grid"), 0, "no status line");
    assert!(
        !rig.runner.recorded_keys().is_empty(),
        "the attach still forwards keys"
    );
    assert_eq!(
        rig.runner.recorded_takes().len(),
        1,
        "one take, no winch loop"
    );
}

#[test]
fn attach_grid_owned_prints_banner_and_watches_until_key() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    // Both joins hold their Exit; the headroom keeps a starved host from
    // delivering the Exit before the key has been handled.
    script.exit_delay_ms = 8_000;
    let rig = setup_rig(1, script);
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    // The refused first take (take_failures = 1), the painted banner and the
    // whole first stream (its 4 ED3: mirror leading + 3 rebuilds, the count
    // the post-run assertion relies on) are the observable "attach is up and
    // watching" state; only then the key.
    wait_until(
        "the first take refused, the banner painted and the first stream pumped (4 ED3)",
        STATE_WAIT,
        || {
            !rig.runner.recorded_take_attempts().is_empty()
                && proc.0.peek_contains("another kb-term attach owns the grid")
                && count_of(&proc.0.peek(), "\x1b[3J") >= 4
        },
        || rig_dump(&rig, &proc.0),
    );
    proc.1.write_all(b"k").expect("take key");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(40));
    assert_eq!(code, Some(0));
    assert!(
        out.windows(b"another kb-term attach owns the grid".len())
            .any(|w| w == b"another kb-term attach owns the grid"),
        "fallback status line (painted on the last row)"
    );
    let takes = rig.runner.recorded_takes();
    // Two takes: the forced take the key triggers, and the normal
    // take the restart join does (spec §6: on success the attach
    // restarts at steps 3-5, whose take-size succeeds).
    assert_eq!(
        takes.len(),
        2,
        "forced take + restart take\ntake_attempts: {:?}\ntakes: {takes:?}\nops: {:?}\n\
         tap opens: {:?}\nfake tap events: {:#?}\nattach tap diagnostics: {:#?}\n\
         reconnecting on the pty: {}",
        rig.runner.recorded_take_attempts(),
        rig.runner.recorded_ops(),
        rig.tap.recorded_opens(),
        rig.tap.recorded_events(),
        lines_containing(&out, "kb-term:"),
        String::from_utf8_lossy(&out).contains("reconnecting"),
    );
    assert!(takes[0].3, "the first take was forced (any key)");
    assert!(!takes[1].3, "the restart take is a normal take-size");
    assert!(
        rig.runner.recorded_keys().is_empty(),
        "the take key was NOT forwarded as keys"
    );
    // The fallback watched: stream output reached the terminal before
    // the key was pressed (spec §6 keeps pumping in watch mode). The
    // exact total is distinguishable only if the first join pumped:
    // 4 pre-key ED3 (mirror leading + 3 rebuilds, since the fake streams
    // immediately and holds Exit 3000ms) plus 4 post-restart = 8. A
    // suspend-until-key impl would show 4 (returning GridOwned before
    // the first seed).
    assert!(
        out.windows(b"on web]".len()).any(|w| w == b"on web]"),
        "picture labels shown during the fallback watch"
    );
    let report = model(&out, 3300);
    assert_eq!(
        report.ed3_count, 8,
        "pumped 4 pre-key + 4 post-restart ED3 (suspend would be 4)"
    );
    assert!(report.last_is_1_to_n, "restart segment is 1..3300");
}

#[test]
fn attach_clipboard_and_typed_notified() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.clipboard = true;
    script.exit_delay_ms = 3_000;
    let rig = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_attach_up(&rig, &proc.0);
    proc.1.write_all(b"x").expect("key");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(20));
    assert_eq!(code, Some(0));
    assert_eq!(rig.runner.recorded_keys(), vec![b"x".to_vec()]);
    assert!(
        rig.tap.wait_control("typed", Duration::from_secs(3)),
        "typed notification sent after keys"
    );
    assert!(
        out.windows(b"\x1b]52;c;aGVsbG8=".len())
            .any(|w| w == b"\x1b]52;c;aGVsbG8="),
        "the Clipboard frame is forwarded as local OSC 52"
    );
}

#[test]
fn attach_exit_flushes_trigger_tail_without_lf() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.exit_delay_ms = 0;
    script.tail_trigger_no_lf = true;
    let rig = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(20));
    assert_eq!(code, Some(0));
    assert!(
        out.windows(PLACEHOLDER.len()).any(|w| w == PLACEHOLDER),
        "held trigger tail flushed raw on exit"
    );
    assert!(
        out.windows(b"TAIL ".len()).any(|w| w == b"TAIL "),
        "tail visible text flushed"
    );
}

#[test]
fn attach_viewer_open_failure_exits_nonzero() {
    if !term_int_gate() {
        return;
    }
    let dir = TempDir::new();
    std::fs::create_dir_all(dir.file("s/abcd1234")).expect("mkdir session dir");
    let runner = FakeRunner::start_failing_viewer_open(&dir, session_list(), 1);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&["attach", "abcd1234", "--runner-sock", &sock]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "viewer_open failure exits 1, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("viewer_open") && err.contains("viewer-open-failed"),
        "runner error surfaced: {err}"
    );
    assert!(
        runner.recorded_ops().iter().any(|o| o == "viewer_open"),
        "the failing open was attempted"
    );
}

#[test]
fn attach_keys_failure_exits_nonzero() {
    if !term_int_gate() {
        return;
    }
    let mut script = t4_script();
    script.exit_delay_ms = 3_000;
    let dir = TempDir::new();
    std::fs::create_dir_all(dir.file("s/abcd1234")).expect("mkdir session dir");
    let runner = FakeRunner::start_failing_keys(&dir, session_list(), 1);
    let tap = FakeTap::start(&dir, script);
    let sock_str = runner.sock.to_string_lossy().into_owned();
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(&["attach", "abcd1234", "--runner-sock", &sock_str], 201, 48);
    wait_until(
        "the attach to take the grid and paint stream output",
        STATE_WAIT,
        || !runner.recorded_take_attempts().is_empty() && !proc.0.peek().is_empty(),
        || format!("ops: {:?}", runner.recorded_ops()),
    );
    proc.1.write_all(b"x").expect("key");
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(20));
    assert_eq!(
        code,
        Some(1),
        "keys failure exits 1 instead of running inputless"
    );
    assert!(
        out.windows(b"keys:".len()).any(|w| w == b"keys:"),
        "keys diagnostic surfaced on stderr"
    );
    let _ = tap;
    let _ = runner;
}

// ------------------------------------------------------------ CLI smoke tests

/// Spawn and wait for the binary with a hard deadline (no unbounded
/// `Command::output()` in this file: a hang must fail the test, not
/// burn the lane timeout).
fn wait_output(args: &[&str]) -> std::process::Output {
    let mut child = Command::new(bin_path())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bin");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("bin {args:?} did not exit within 15s");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("bin {args:?} wait: {e}"),
        }
    }
    child.wait_with_output().expect("wait_with_output")
}

#[test]
fn exit_code_3_when_runner_unreachable() {
    if !term_int_gate() {
        return;
    }
    let out = wait_output(&[
        "ls",
        "--runner-sock",
        "/tmp/kbt-nope-xyz/runner/runner.sock",
    ]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("kb-termd user unit may not be running"),
        "{err}"
    );
}

#[test]
fn exit_code_4_when_session_missing() {
    if !term_int_gate() {
        return;
    }
    // Session not found -> exit 4.
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, serde_json::json!([]), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&["attach", "abcd1234", "--runner-sock", &sock]);
    assert_eq!(out.status.code(), Some(4));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("session abcd1234 not found"), "{err}");
}

#[test]
fn ls_json_roundtrips_runner_rows() {
    if !term_int_gate() {
        return;
    }
    let list = serde_json::json!([
        {
            "id": "abcd1234", "harness": "omp", "cols": 201, "rows": 48,
            "pane_dead": false, "stale": false, "grid_owner": "local:55",
            "resume_sid": "deadbeef", "exit_code": null
        },
        {
            "id": "efgh5678", "harness": "claude", "cols": 80, "rows": 24,
            "pane_dead": true, "stale": false, "grid_owner": null,
            "resume_sid": null, "exit_code": 2
        },
        {
            "id": "ijkl9012", "harness": null, "cols": null, "rows": null,
            "pane_dead": false, "stale": true, "grid_owner": null,
            "resume_sid": null, "exit_code": null
        }
    ]);
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, list.clone(), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&["ls", "--runner-sock", &sock]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    // The grid owner `local:55` is a DIFFERENT local attach (the child
    // pid): it renders `other`, never `self`.
    assert!(
        text.contains("abcd1234 omp 201x48 running other deadbeef"),
        "{text}"
    );
    assert!(
        text.contains("efgh5678 claude 80x24 exited 2 none -"),
        "{text}"
    );
    assert!(text.contains("ijkl9012"), "{text}");
    // --json prints the raw runner rows: parse them back and compare.
    let out = wait_output(&["ls", "--json", "--runner-sock", &sock]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&text).expect("ls --json must be valid JSON");
    assert_eq!(parsed, list, "ls --json roundtrips the runner rows");
}

#[test]
fn new_rejects_unknown_harness() {
    if !term_int_gate() {
        return;
    }
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, serde_json::json!([]), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&["new", "badharness", "--no-attach", "--runner-sock", &sock]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "unknown harness is a usage error"
    );
    assert!(
        runner.recorded_launches().is_empty(),
        "no launch must reach the runner"
    );
}

#[test]
fn new_launches_omp_and_prints_id() {
    if !term_int_gate() {
        return;
    }
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, serde_json::json!([]), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&["new", "omp", "--no-attach", "--runner-sock", &sock]);
    assert_eq!(out.status.code(), Some(0), "new must complete");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("newid1234"), "new prints the id: {text}");
    let launches = runner.recorded_launches();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0]["harness"], "omp");
    assert_eq!(launches[0]["argv"][0], "/usr/local/bin/omp");
}

#[test]
fn new_passes_resume_cwd_and_size() {
    if !term_int_gate() {
        return;
    }
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, serde_json::json!([]), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let workdir = dir.file("work");
    std::fs::create_dir_all(&workdir).expect("mkdir work");
    let out = wait_output(&[
        "new",
        "omp",
        "--resume",
        "deadbeef",
        "--cwd",
        &workdir.to_string_lossy(),
        "--cols",
        "120",
        "--rows",
        "40",
        "--no-attach",
        "--runner-sock",
        &sock,
    ]);
    assert_eq!(out.status.code(), Some(0));
    let launches = runner.recorded_launches();
    assert_eq!(launches.len(), 1);
    let l = &launches[0];
    assert_eq!(l["harness"], "omp");
    assert_eq!(l["resume_sid"], "deadbeef", "resume passthrough");
    assert_eq!(
        l["cwd"],
        workdir.to_string_lossy().into_owned(),
        "cwd passthrough"
    );
    assert_eq!(l["cols"], 120, "cols passthrough");
    assert_eq!(l["rows"], 40, "rows passthrough");
}

#[test]
fn new_bad_cwd_exits_2() {
    if !term_int_gate() {
        return;
    }
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, serde_json::json!([]), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&[
        "new",
        "omp",
        "--cwd",
        "/nonexistent-kbt-dir",
        "--no-attach",
        "--runner-sock",
        &sock,
    ]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "a bad cwd is a usage failure (exit 2), not an internal error (1)"
    );
    assert!(
        runner.recorded_launches().is_empty(),
        "no launch must reach the runner"
    );
}

#[test]
fn new_cols_bounds_exit_2() {
    if !term_int_gate() {
        return;
    }
    let dir = TempDir::new();
    let runner = FakeRunner::start(&dir, serde_json::json!([]), 0);
    let sock = runner.sock.to_string_lossy().into_owned();
    let out = wait_output(&[
        "new",
        "omp",
        "--cols",
        "600",
        "--no-attach",
        "--runner-sock",
        &sock,
    ]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "cols outside 20..=500 is a usage failure"
    );
    assert!(runner.recorded_launches().is_empty());
}

#[test]
fn no_subcommand_exits_2_with_usage() {
    if !term_int_gate() {
        return;
    }
    let out = wait_output(&[]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("missing subcommand"),
        "usage wording (no scaffold jargon): {err}"
    );
}

#[test]
fn attach_size_mismatch_prints_banner() {
    if !term_int_gate() {
        return;
    }
    // The tap profile is 201x48; a 120x40 pane must print the one-line
    // stderr banner before the seed.
    let rig = setup_rig(0, t4_script());
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        120,
        40,
    );
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(25));
    assert_eq!(code, Some(0));
    let text = String::from_utf8_lossy(&out);
    assert!(
        text.contains("kb-term: grid size mismatch: session 201x48, local pane is 120x40"),
        "mismatch banner (stderr merged onto the pty): {text}"
    );
}

#[test]
fn attach_sigwinch_retakes_once_debounced() {
    if !term_int_gate() {
        return;
    }
    // Two quick SIGWINCHs must produce exactly ONE extra take-size
    // (100 ms debounce): the initial take plus one debounced take.
    let mut script = t4_script();
    script.seed_lines = 300;
    script.live_lines = 30;
    script.exit_delay_ms = 3_000;
    let rig = setup_rig(0, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_attach_up(&rig, &proc.0);
    let pid = proc.0.child.id();
    // Resize the pty so the new size differs from the last take.
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        ws.ws_col = 100;
        ws.ws_row = 24;
        libc::ioctl(proc.0.master.as_raw_fd(), libc::TIOCSWINSZ, &ws);
    }
    kill_pid(pid, 28); // SIGWINCH
    std::thread::sleep(Duration::from_millis(30));
    kill_pid(pid, 28);
    let (code, _out) = proc.0.wait_for_exit(Duration::from_secs(25));
    assert_eq!(code, Some(0));
    let takes = rig.runner.recorded_takes();
    assert_eq!(
        takes.len(),
        2,
        "initial take + one debounced SIGWINCH take: {takes:?}"
    );
}
fn resize_pty(proc: &PtyProc, cols: u16, rows: u16) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        ws.ws_col = cols;
        ws.ws_row = rows;
        libc::ioctl(proc.master.as_raw_fd(), libc::TIOCSWINSZ, &ws);
    }
}

#[test]
fn a_refused_window_size_take_keeps_watching_and_takes_nothing_more() {
    if !term_int_gate() {
        return;
    }
    // The attach owns the grid, then the web takes it. A SIGWINCH to a new
    // outer size must not fight for it: the runner refuses the local take,
    // the attach keeps watching behind the status line, no further take.
    let mut script = t4_script();
    script.seed_lines = 300;
    script.live_lines = 30;
    script.exit_delay_ms = 5_000;
    let rig = setup_rig_owned(None, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    // Not just "the runner saw the take": the attach installs its SIGWINCH
    // handler only after the take-size round trip, and a SIGWINCH before that
    // hits the default (ignore) disposition and is lost. Stream output on the
    // pty is written only from inside the signal-armed loop.
    wait_attach_up(&rig, &proc.0);
    assert_eq!(
        rig.runner.recorded_takes().len(),
        1,
        "the attach took the grid"
    );
    // The SIGWINCH take must really be attempted (and refused): below we wait
    // for the runner to see the second request, so the owner poll cannot have
    // swallowed the SIGWINCH arm.
    rig.runner.set_owner(Some("kb-term"));
    resize_pty(&proc.0, 100, 24);
    kill_pid(proc.0.child.id(), 28);
    wait_until(
        "the SIGWINCH take to reach the runner",
        STATE_WAIT,
        || rig.runner.recorded_take_attempts().len() >= 2,
        || rig_dump(&rig, &proc.0),
    );
    let attempts = rig.runner.recorded_take_attempts();
    assert_eq!(
        attempts.len(),
        2,
        "the SIGWINCH take was attempted once (and refused): {attempts:?}"
    );
    // A second resize well inside the 2 s owner poll: the refusal itself must
    // have switched the attach to watching (the poll has not run yet), so the
    // SIGWINCH arm is disabled and no third take is attempted.
    resize_pty(&proc.0, 90, 20);
    kill_pid(proc.0.child.id(), 28);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        rig.runner.recorded_take_attempts().len(),
        2,
        "a refusal makes the attach watch at once: {:?}",
        rig.runner.recorded_take_attempts()
    );
    std::thread::sleep(Duration::from_millis(1_000));
    assert_eq!((attempts[1].0, attempts[1].1), (100, 24));
    assert!(!attempts[1].3, "the window-size take is never forced");
    assert_eq!(
        rig.runner.recorded_takes().len(),
        1,
        "a refused window-size take takes nothing more: {:?}",
        rig.runner.recorded_takes()
    );
    assert_eq!(
        rig.runner.current_owner().as_deref(),
        Some("kb-term"),
        "the web still owns the grid"
    );
    assert!(
        rig.runner.recorded_keys().is_empty(),
        "nothing is typed into the session"
    );
    let (code, out) = proc.0.wait_for_exit(Duration::from_secs(25));
    assert_eq!(code, Some(0), "the attach keeps watching to the end");
    assert!(
        count_of(&out, "web panel owns the grid") >= 1,
        "the watch status line is printed"
    );
    assert_eq!(
        rig.runner.recorded_takes().len(),
        1,
        "still one take at exit"
    );
    assert_eq!(
        rig.runner.recorded_take_attempts().len(),
        2,
        "no further attempt after the refusal"
    );
}

#[test]
fn a_resize_during_the_initial_take_is_applied_after_it() {
    if !term_int_gate() {
        return;
    }
    // The first take_size reply is held, so the attach is provably inside the
    // initial take round trip. A resize delivered now used to hit the default
    // SIGWINCH disposition (the handler did not exist yet) and was lost: the
    // grid kept the stale size. With the handler installed first, the queued
    // signal produces one debounced take at the new size.
    let mut script = t4_script();
    script.exit_delay_ms = 3_000;
    let (rig, gate) = setup_rig_gated(script);
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_until(
        "the initial take to reach the runner (reply held)",
        STATE_WAIT,
        || rig.runner.recorded_take_attempts().len() == 1,
        || rig_dump(&rig, &proc.0),
    );
    resize_pty(&proc.0, 100, 24);
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    wait_until(
        "the resize to be applied with a second take",
        STATE_WAIT,
        || rig.runner.recorded_takes().len() >= 2,
        || rig_dump(&rig, &proc.0),
    );
    let takes = rig.runner.recorded_takes();
    assert_eq!((takes[0].0, takes[0].1), (201, 48));
    assert_eq!((takes[1].0, takes[1].1), (100, 24));
    assert!(!takes[1].3, "the window-size take is never forced");
    let (code, _out) = proc.0.wait_for_exit(Duration::from_secs(25));
    assert_eq!(code, Some(0));
    assert_eq!(
        rig.runner.recorded_take_attempts().len(),
        2,
        "the queued signal and the post-take re-check collapse into one take"
    );
}

#[test]
fn an_owning_rejoin_after_a_sigwinch_starts_from_the_new_outer_size() {
    if !term_int_gate() {
        return;
    }
    // The SIGWINCH take moves local_size, and every re-join starts its
    // `last_taken` from it. Join 1 gets a marker equal to the new outer size
    // (100x24, painted 201x48): an owning attach that took it re-joins
    // (Preset::Own), without a take. Join 2 reports a 100x24 profile and then
    // a 201x48 marker (the OLD outer size): relative to the new `last_taken`
    // that is a foreign size, so the attach asks the runner who owns the grid
    // (itself) and stays. With a stale local_size of 201x48 the same marker
    // would equal `last_taken` against a 100x24 painted grid and force a
    // third join.
    let mut script = t4_script();
    script.seed_lines = 300;
    script.live_lines = 30;
    script.exit_delay_ms = 6_000;
    script.resize_marker = Some((3_500, 100, 24));
    script.rejoin = Some(((100, 24), (1_500, 201, 48)));
    let rig = setup_rig_owned(None, script);
    std::thread::sleep(Duration::from_millis(100));
    let mut proc = spawn_bin(
        &["attach", "abcd1234", "--runner-sock", &rig.sock_str],
        201,
        48,
    );
    wait_attach_up(&rig, &proc.0);
    resize_pty(&proc.0, 100, 24);
    kill_pid(proc.0.child.id(), 28); // SIGWINCH
    let (code, _out) = proc.0.wait_for_exit(Duration::from_secs(40));
    assert_eq!(code, Some(0));
    let takes = rig.runner.recorded_takes();
    assert_eq!(
        takes.iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(),
        vec![(201, 48), (100, 24)],
        "the initial take, then the SIGWINCH take; the Own re-join adds none: {takes:?}"
    );
    assert_eq!(
        rig.tap.recorded_opens().len(),
        2,
        "exactly one re-join: the new outer size is the re-join's last_taken"
    );
}

fn kill_pid(pid: u32, sig: i32) {
    unsafe {
        libc::kill(pid as i32, sig);
    }
}
