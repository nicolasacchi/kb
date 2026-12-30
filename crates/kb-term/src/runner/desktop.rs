//! The desk of the machine the runner runs on: which variables a program in a
//! terminal needs to open its window there.
//!
//! `kb-termd` is a user service. It often starts before the compositor, or
//! outlives a login, so its own environment has no desk or an old one. The
//! desk is therefore looked up at EVERY launch and resume, in this order:
//!
//! 1. the environment block of the systemd user manager, where a compositor
//!    (or its config) puts its variables;
//! 2. the runner's own environment;
//! 3. for `WAYLAND_DISPLAY` alone, the one live `wayland-N` socket of the user
//!    in `XDG_RUNTIME_DIR`. With two there is no guess.
//!
//! A display counts only while something listens on its socket: a value from an
//! earlier login is passed over.
//!
//! The block can hold secrets. [`parse_block`] keeps the names in [`NAMES`]
//! and drops the rest at once, and no value is ever logged: [`Desk`] has no
//! `Debug`.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::supervisor::systemctl_env;
use super::RunnerConfig;
use crate::profiles::LaunchPlan;

const WAYLAND: &str = "WAYLAND_DISPLAY";
const X11: &str = "DISPLAY";
const X11_AUTH: &str = "XAUTHORITY";
const SESSION_TYPE: &str = "XDG_SESSION_TYPE";
const BUS: &str = "DBUS_SESSION_BUS_ADDRESS";
/// What the desk calls itself: `xdg-open` and the portals choose by it.
const DESK_NAMES: [&str; 3] = [
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
];

/// Every name that is read from a source or given to a pane. Closed.
pub const NAMES: [&str; 8] = [
    WAYLAND,
    X11,
    X11_AUTH,
    SESSION_TYPE,
    BUS,
    DESK_NAMES[0],
    DESK_NAMES[1],
    DESK_NAMES[2],
];

/// The switch in the runner's environment (`--desktop-windows`).
pub const SWITCH_ENV: &str = "KB_TERM_DESKTOP_WINDOWS";

/// Where X servers put their sockets.
const X11_SOCKETS: &str = "/tmp/.X11-unix";
/// How long the user manager may take to answer. A launch goes on without it.
const MANAGER_WAIT: Duration = Duration::from_secs(2);
/// Longest value taken over.
const VALUE_MAX_BYTES: usize = 4096;

/// The variables of one source, only names of [`NAMES`].
pub type Vars = BTreeMap<&'static str, String>;

/// Where a desk was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Manager,
    Runner,
    Socket,
}

impl Source {
    /// The source in words for people.
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Manager => "the systemd user manager",
            Source::Runner => "the runner's own environment",
            Source::Socket => "XDG_RUNTIME_DIR (its socket)",
        }
    }
}

/// A desk with a live display.
pub struct Desk {
    /// What a pane gets.
    pub vars: Vars,
    /// Where the display came from.
    pub source: Source,
}

impl Desk {
    /// The names a pane gets, for a report.
    pub fn names(&self) -> String {
        self.vars.keys().copied().collect::<Vec<_>>().join(", ")
    }
}

/// Everything [`find`] looks at.
pub struct Sources<'a> {
    /// The user manager's block; empty when it did not answer.
    pub manager: Vars,
    /// The runner's own environment.
    pub runner: Vars,
    /// The runner's `XDG_RUNTIME_DIR` (a pane has the same).
    pub runtime_dir: Option<&'a Path>,
    /// Where X servers put their sockets.
    pub x11_sockets: &'a Path,
    /// Whose `wayland-N` sockets count.
    pub uid: u32,
}

/// The desk, or `None` on a host without one.
pub fn find(from: &Sources<'_>) -> Option<Desk> {
    let known = [
        (Source::Manager, &from.manager),
        (Source::Runner, &from.runner),
    ];
    let named = known.iter().find_map(|&(source, vars)| {
        let value = vars.get(WAYLAND)?;
        let path = if value.starts_with('/') {
            PathBuf::from(value)
        } else {
            from.runtime_dir?.join(value)
        };
        listens(&path).then(|| (source, value.clone()))
    });
    let x11 = known
        .iter()
        .find(|(_, vars)| x11_works(vars, from.x11_sockets));
    // An X11 desk says so; a Wayland socket beside it belongs to something else.
    let plain_x11 = x11.is_some_and(|(_, vars)| vars.get(SESSION_TYPE).is_some_and(|t| t == "x11"));
    let wayland = named.or_else(|| {
        let name = only_socket(from.runtime_dir.filter(|_| !plain_x11)?, from.uid)?;
        Some((Source::Socket, name))
    });

    let source = match (&wayland, x11) {
        (Some((source, _)), _) | (None, Some((source, _))) => *source,
        (None, None) => return None,
    };
    let mut vars = Vars::new();
    // Not copied: the block may still say `tty`, or what an earlier login was.
    let kind = if wayland.is_some() { "wayland" } else { "x11" };
    vars.insert(SESSION_TYPE, kind.to_string());
    if let Some((_, value)) = wayland {
        vars.insert(WAYLAND, value);
    }
    if let Some((_, x11)) = x11 {
        copy(x11, &mut vars, &[X11, X11_AUTH]);
    }
    if let Some((_, bus)) = known.iter().find(|(_, vars)| bus_works(vars)) {
        copy(bus, &mut vars, &[BUS]);
    }
    // The desk's own names belong to the source of its display.
    if let Some((_, same)) = known.iter().find(|(s, _)| *s == source) {
        copy(same, &mut vars, &DESK_NAMES);
    }
    Some(Desk { vars, source })
}

fn copy(from: &Vars, to: &mut Vars, names: &[&'static str]) {
    for &name in names {
        if let Some(value) = from.get(name) {
            to.insert(name, value.clone());
        }
    }
}

/// Whether `DISPLAY` names a local X server that listens. An `XAUTHORITY` whose
/// file is gone is of another login, and so is the display beside it.
fn x11_works(vars: &Vars, sockets: &Path) -> bool {
    let number = vars
        .get(X11)
        .and_then(|d| d.strip_prefix(':'))
        .map(|d| d.split_once('.').map_or(d, |(number, _screen)| number))
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    number.is_some_and(|n| listens(&sockets.join(format!("X{n}"))))
        && vars.get(X11_AUTH).is_none_or(|p| Path::new(p).is_file())
}

/// Whether the session bus is a socket file that listens. Without the name a
/// program finds the bus in `XDG_RUNTIME_DIR` by itself.
fn bus_works(vars: &Vars) -> bool {
    vars.get(BUS)
        .and_then(|a| a.strip_prefix("unix:path="))
        .and_then(|a| a.split([',', ';']).next())
        .is_some_and(|path| listens(Path::new(path)))
}

/// The name of the one live `wayland-N` socket of `uid` in `dir`.
fn only_socket(dir: &Path, uid: u32) -> Option<String> {
    let mut live = std::fs::read_dir(dir).ok()?.flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let number = name.strip_prefix("wayland-")?;
        let ours = !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
            && entry
                .metadata()
                .is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid);
        (ours && listens(&entry.path())).then_some(name)
    });
    let first = live.next()?;
    live.next().is_none().then_some(first)
}

/// Whether something listens on the unix socket `path`. A socket file outlives
/// its server, so its being there says nothing. Never waits: a server that is
/// too busy to take one more connection counts as there.
fn listens(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: `sockaddr_un` is plain data, all zero is a valid value.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    // `<`: one zero byte stays behind the path.
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return false;
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (to, from) in addr.sun_path.iter_mut().zip(bytes) {
        *to = *from as libc::c_char;
    }
    let kind = libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
    // SAFETY: plain `socket(2)`; the result is checked below.
    let fd = unsafe { libc::socket(libc::AF_UNIX, kind, 0) };
    if fd < 0 {
        return false;
    }
    // SAFETY: `fd` was just opened and nobody else has it.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: `addr` is a filled `sockaddr_un` that lives through the call.
    let done = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            std::ptr::from_ref(&addr).cast(),
            std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
        )
    };
    done == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN)
}

/// A value as it may be passed on: text without a control character.
fn clean(value: Vec<u8>) -> Option<String> {
    String::from_utf8(value)
        .ok()
        .filter(|v| !v.is_empty() && v.len() <= VALUE_MAX_BYTES && !v.chars().any(char::is_control))
}

/// The names of [`NAMES`] in what `systemctl --user show-environment` prints:
/// one `NAME=value` a line, a value with a special character as `$'...'` with
/// backslash escapes (a newline in it is `\n`, so a line is one variable).
pub fn parse_block(raw: &[u8]) -> Vars {
    raw.split(|b| *b == b'\n')
        .filter_map(|line| {
            let at = line.iter().position(|b| *b == b'=')?;
            let name = NAMES.into_iter().find(|n| n.as_bytes() == &line[..at])?;
            Some((name, clean(unquote(&line[at + 1..])?)?))
        })
        .collect()
}

/// A printed value as it was. `None` when its quoting is broken.
fn unquote(printed: &[u8]) -> Option<Vec<u8>> {
    let Some(rest) = printed.strip_prefix(b"$'") else {
        return Some(printed.to_vec());
    };
    let mut out = Vec::with_capacity(rest.len());
    let mut at = 0;
    loop {
        let (byte, used) = match *rest.get(at)? {
            b'\'' => return (at + 1 == rest.len()).then_some(out),
            b'\\' => match *rest.get(at + 1)? {
                b'a' => (0x07, 2),
                b'b' => (0x08, 2),
                b'f' => (0x0c, 2),
                b'n' => (b'\n', 2),
                b'r' => (b'\r', 2),
                b't' => (b'\t', 2),
                b'v' => (0x0b, 2),
                b'x' => (number(rest.get(at + 2..at + 4)?, 16)?, 4),
                b'0'..=b'7' => (number(rest.get(at + 1..at + 4)?, 8)?, 4),
                // `\\`, `\'`, `\"` and whatever else a shell takes as itself.
                other => (other, 2),
            },
            plain => (plain, 1),
        };
        out.push(byte);
        at += used;
    }
}

fn number(digits: &[u8], radix: u32) -> Option<u8> {
    let text = std::str::from_utf8(digits).ok()?;
    let plain = text.bytes().all(|b| b.is_ascii_hexdigit());
    u8::from_str_radix(text, radix).ok().filter(|_| plain)
}

/// The names of [`NAMES`] in an environment.
pub fn from_env<K, V>(env: impl IntoIterator<Item = (K, V)>) -> Vars
where
    K: AsRef<OsStr>,
    V: Into<std::ffi::OsString>,
{
    env.into_iter()
        .filter_map(|(k, v)| {
            let name = NAMES.into_iter().find(|n| k.as_ref() == OsStr::new(n))?;
            Some((name, clean(v.into().into_vec())?))
        })
        .collect()
}

/// What the switch's text says, read as clap reads it for the runner.
pub fn switched_off(word: &str) -> bool {
    ["n", "no", "f", "false", "off", "0"].contains(&word.to_ascii_lowercase().as_str())
}

/// The block of the user manager; empty without one, or when it is slow.
async fn manager_block(systemctl: &Path) -> Vars {
    let run = Command::new(systemctl)
        .args(["--user", "show-environment"])
        .envs(systemctl_env())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(MANAGER_WAIT, run).await {
        Ok(Ok(out)) if out.status.success() => parse_block(&out.stdout),
        Ok(_) => Vars::new(),
        Err(_) => {
            tracing::warn!("the systemd user manager did not say what desk there is in time");
            Vars::new()
        }
    }
}

/// The desk as it is now, for a terminal that is about to start. `None` when
/// the operator switched it off.
pub async fn for_launch(cfg: &RunnerConfig) -> Option<Desk> {
    if !cfg.desktop_windows {
        return None;
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let desk = find(&Sources {
        manager: manager_block(&cfg.systemctl_bin).await,
        runner: from_env(std::env::vars_os()),
        runtime_dir: runtime_dir.as_deref(),
        x11_sockets: Path::new(X11_SOCKETS),
        // SAFETY: `geteuid(2)` cannot fail.
        uid: unsafe { libc::geteuid() },
    });
    if let Some(desk) = &desk {
        tracing::debug!(source = desk.source.as_str(), names = %desk.names(), "desk found");
    }
    desk
}

/// Give the pane the variables of `desk`.
pub fn add_to(plan: &mut LaunchPlan, desk: Option<Desk>) {
    let vars = desk.map(|d| d.vars).unwrap_or_default();
    plan.env
        .retain(|(name, _)| !vars.contains_key(name.as_str()));
    plan.env
        .extend(vars.into_iter().map(|(k, v)| (k.to_string(), v)));
    plan.env.sort_by(|a, b| a.0.cmp(&b.0));
}

/// Have the pane's wrapper drop what the plan does not give. Under systemd the
/// holder starts with the user manager's block, so a display that was found
/// dead, or switched off, could come back through the tmux server. The bus is
/// left alone: it is there without a desk too.
pub fn drop_the_rest(plan: &mut LaunchPlan) {
    let given = |name: &str| plan.env.iter().any(|(k, _)| k == name);
    let absent: Vec<String> = NAMES
        .into_iter()
        .filter(|name| *name != BUS && !given(name))
        .map(str::to_string)
        .collect();
    plan.unset_after_login.extend(absent);
    plan.unset_after_login.sort();
    plan.unset_after_login.dedup();
}

/// The desk as `kb-term doctor` sees it: `block` is what the user manager
/// printed, `runner_env` the environment of the running `kb-termd`.
pub fn for_doctor(block: Option<&str>, runner_env: &[(String, String)]) -> Option<Desk> {
    let runtime_dir = runner_env
        .iter()
        .find(|(k, _)| k == "XDG_RUNTIME_DIR")
        .map(|(_, v)| PathBuf::from(v));
    find(&Sources {
        manager: block.map(|b| parse_block(b.as_bytes())).unwrap_or_default(),
        runner: from_env(runner_env.iter().map(|(k, v)| (k, v))),
        runtime_dir: runtime_dir.as_deref(),
        x11_sockets: Path::new(X11_SOCKETS),
        // SAFETY: `geteuid(2)` cannot fail.
        uid: unsafe { libc::geteuid() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A desk of its own: every socket is a file below a temp dir.
    struct Host {
        dir: tempfile::TempDir,
        open: Vec<UnixListener>,
    }

    impl Host {
        fn new() -> Self {
            Host {
                dir: tempfile::tempdir().unwrap(),
                open: Vec::new(),
            }
        }

        fn listen(&mut self, name: &str) {
            let socket = UnixListener::bind(self.dir.path().join(name)).unwrap();
            self.open.push(socket);
        }

        /// The file a server leaves behind when it is gone.
        fn stale(&self, name: &str) {
            drop(UnixListener::bind(self.dir.path().join(name)).unwrap());
            assert!(self.dir.path().join(name).exists());
        }

        fn path(&self, name: &str) -> String {
            self.dir.path().join(name).to_string_lossy().into_owned()
        }

        fn find(&self, manager: &[(&str, &str)], runner: &[(&str, &str)]) -> Option<Desk> {
            find(&Sources {
                manager: from_env(manager.iter().copied()),
                runner: from_env(runner.iter().copied()),
                runtime_dir: Some(self.dir.path()),
                x11_sockets: self.dir.path(),
                uid: unsafe { libc::geteuid() },
            })
        }
    }

    fn vars(pairs: &[(&'static str, &str)]) -> Vars {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn the_block_is_read_with_its_quoting_and_only_the_known_names() {
        let block = br#"HOME=/home/u
API_TOKEN=synthetic-secret
WAYLAND_DISPLAY=wayland-1
WAYLAND_DISPLAY_OLD=wayland-7
XDG_CURRENT_DESKTOP=$'sway:\'a\' \"b\" \\ \xc3\xa8 \303\250'
OTHER=$'one\nDISPLAY=:66'
DESKTOP_SESSION=
XAUTHORITY=/run/user/1/auth=x
no equals sign
"#;
        assert_eq!(
            parse_block(block),
            vars(&[
                ("WAYLAND_DISPLAY", "wayland-1"),
                ("XDG_CURRENT_DESKTOP", "sway:'a' \"b\" \\ \u{e8} \u{e8}"),
                ("XAUTHORITY", "/run/user/1/auth=x"),
            ])
        );
    }

    #[test]
    fn a_value_with_a_newline_or_broken_quoting_is_no_value() {
        for value in [
            r"$'a\nb'",
            r"$'a\012b'",
            r"$'a\000b'",
            r"$'a",
            r"$'a\'",
            r"$'a'b",
            r"$'a\x4'",
            r"$'a\x+4'",
            r"$'a\777'",
            "a\tb",
            "",
        ] {
            let line = format!("WAYLAND_DISPLAY={value}\n");
            assert!(parse_block(line.as_bytes()).is_empty(), "{value:?}");
        }
        assert!(parse_block(b"WAYLAND_DISPLAY=\xff\n").is_empty());
        assert!(parse_block(b"").is_empty());
    }

    #[test]
    fn the_manager_wins_over_the_runner_and_a_dead_display_over_nobody() {
        let mut host = Host::new();
        host.listen("wayland-1");
        host.listen("wayland-2");
        host.stale("wayland-3");
        let one = [("WAYLAND_DISPLAY", "wayland-1")];
        let two = [("WAYLAND_DISPLAY", "wayland-2")];
        let old = [
            ("WAYLAND_DISPLAY", "wayland-3"),
            ("XDG_CURRENT_DESKTOP", "Old"),
        ];

        let desk = host.find(&one, &two).unwrap();
        assert_eq!(desk.source, Source::Manager);
        assert_eq!(desk.vars["WAYLAND_DISPLAY"], "wayland-1");

        let desk = host.find(&old, &two).unwrap();
        assert_eq!(desk.source, Source::Runner);
        assert_eq!(
            desk.vars,
            vars(&[
                ("WAYLAND_DISPLAY", "wayland-2"),
                ("XDG_SESSION_TYPE", "wayland"),
            ]),
            "the names of the old login stay out"
        );
        assert!(host.find(&old, &[("WAYLAND_DISPLAY", "gone")]).is_none());
    }

    #[test]
    fn a_socket_alone_is_a_desk_only_when_there_is_one() {
        let mut host = Host::new();
        assert!(host.find(&[], &[]).is_none(), "no desk");
        host.stale("wayland-0");
        std::fs::write(host.path("wayland-1.lock"), "").unwrap();
        std::fs::write(host.path("wayland-5"), "").unwrap();
        host.listen("wayland-x");
        host.listen("other-1");
        assert!(host.find(&[], &[]).is_none(), "nothing live");

        host.listen("wayland-1");
        let desk = host.find(&[], &[]).unwrap();
        assert_eq!(desk.source, Source::Socket);
        assert_eq!(
            desk.vars,
            vars(&[
                ("WAYLAND_DISPLAY", "wayland-1"),
                ("XDG_SESSION_TYPE", "wayland"),
            ])
        );
        let other = Sources {
            manager: Vars::new(),
            runner: Vars::new(),
            runtime_dir: Some(host.dir.path()),
            x11_sockets: host.dir.path(),
            uid: unsafe { libc::geteuid() } + 1,
        };
        assert!(find(&other).is_none(), "somebody else's socket");

        host.listen("wayland-2");
        assert!(host.find(&[], &[]).is_none(), "two: no guess");
    }

    #[test]
    fn a_full_path_needs_no_runtime_dir() {
        let mut host = Host::new();
        host.listen("w");
        let path = host.path("w");
        let mut from = Sources {
            manager: from_env([("WAYLAND_DISPLAY", path.as_str())]),
            runner: Vars::new(),
            runtime_dir: None,
            x11_sockets: Path::new("/nonexistent"),
            uid: 0,
        };
        assert_eq!(find(&from).unwrap().vars["WAYLAND_DISPLAY"], path);
        from.manager = from_env([("WAYLAND_DISPLAY", "w")]);
        assert!(find(&from).is_none());
    }

    #[test]
    fn display_goes_in_with_what_it_needs_or_not_at_all() {
        let mut host = Host::new();
        host.listen("X4");
        host.stale("X5");
        std::fs::write(host.path("auth"), "").unwrap();
        let (auth, gone) = (host.path("auth"), host.path("gone"));
        let (auth, gone) = (auth.as_str(), gone.as_str());

        let desk = host
            .find(
                &[
                    ("DISPLAY", ":4.0"),
                    ("XAUTHORITY", auth),
                    ("XDG_SESSION_TYPE", "tty"),
                ],
                &[],
            )
            .unwrap();
        assert_eq!(
            desk.vars,
            vars(&[
                ("DISPLAY", ":4.0"),
                ("XAUTHORITY", auth),
                ("XDG_SESSION_TYPE", "x11"),
            ])
        );
        assert!(host.find(&[("DISPLAY", ":4")], &[]).is_some());
        for dead in [
            vec![("DISPLAY", ":5")],
            vec![("DISPLAY", ":6")],
            vec![("DISPLAY", "localhost:4")],
            vec![("DISPLAY", ":")],
            vec![("DISPLAY", ":../X4")],
            vec![("DISPLAY", ":4"), ("XAUTHORITY", gone)],
            vec![("XAUTHORITY", auth)],
        ] {
            assert!(host.find(&dead, &[]).is_none(), "{dead:?}");
        }
    }

    #[test]
    fn a_whole_desk_is_handed_on_and_never_called_a_tty() {
        let mut host = Host::new();
        for name in ["wayland-1", "X0", "bus"] {
            host.listen(name);
        }
        let bus = format!("unix:path={},guid=1", host.path("bus"));
        let bus = bus.as_str();
        let manager = [
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("DISPLAY", ":0"),
            ("XDG_SESSION_TYPE", "tty"),
            ("XDG_CURRENT_DESKTOP", "sway"),
            ("XDG_SESSION_DESKTOP", "sway"),
            ("DESKTOP_SESSION", "sway"),
            ("DBUS_SESSION_BUS_ADDRESS", bus),
            ("API_TOKEN", "synthetic-secret"),
        ];
        let desk = host.find(&manager, &[]).unwrap();
        assert_eq!(
            desk.vars,
            vars(&[
                ("WAYLAND_DISPLAY", "wayland-1"),
                ("DISPLAY", ":0"),
                ("XDG_SESSION_TYPE", "wayland"),
                ("XDG_CURRENT_DESKTOP", "sway"),
                ("XDG_SESSION_DESKTOP", "sway"),
                ("DESKTOP_SESSION", "sway"),
                ("DBUS_SESSION_BUS_ADDRESS", bus),
            ])
        );
        assert!(!desk.names().contains("wayland-1"), "names, no values");

        // A bus that is gone stays out; a bus alone is no desk.
        host.open.pop();
        let desk = host.find(&manager, &[]).unwrap();
        assert!(!desk.vars.contains_key("DBUS_SESSION_BUS_ADDRESS"));
        let alone = Host::new();
        assert!(alone.find(&manager[6..], &[]).is_none());
    }

    #[test]
    fn a_wayland_socket_beside_an_x11_desk_is_left_alone() {
        let mut host = Host::new();
        host.listen("X0");
        host.listen("wayland-1");
        let x11 = [("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "x11")];
        let desk = host.find(&x11, &[]).unwrap();
        assert!(!desk.vars.contains_key("WAYLAND_DISPLAY"));
        // Without that word the socket counts: some configs import DISPLAY only.
        let desk = host.find(&x11[..1], &[]).unwrap();
        assert_eq!(desk.source, Source::Socket);
        assert_eq!(desk.vars["DISPLAY"], ":0");
        assert_eq!(desk.vars["WAYLAND_DISPLAY"], "wayland-1");
    }

    #[test]
    fn the_wrapper_drops_what_the_plan_does_not_give_but_the_bus() {
        let mut plan = crate::profiles::plan(&crate::profiles::PlanRequest {
            harness: "claude",
            term_id: "abc123",
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            cwd: "/tmp",
            job_ulid: None,
            run_dir: Path::new("/nonexistent"),
            base_env: &[],
            extra_passthrough: &[],
            rules: None,
            model: None,
            auto_theme: false,
        })
        .unwrap();
        let plain = plan.clone();
        add_to(&mut plan, None);
        assert_eq!(plan.env, plain.env, "no desk: the environment as before");
        let desk = Desk {
            vars: vars(&[("WAYLAND_DISPLAY", "w"), ("XDG_SESSION_TYPE", "wayland")]),
            source: Source::Manager,
        };
        add_to(&mut plan, Some(desk));
        drop_the_rest(&mut plan);
        assert!(plan.env.is_sorted_by(|a, b| a.0 < b.0));
        let gone = |name: &str| plan.unset_after_login.iter().any(|n| n == name);
        assert!(gone("DISPLAY") && gone("XAUTHORITY") && gone("DESKTOP_SESSION"));
        assert!(!gone("WAYLAND_DISPLAY") && !gone("XDG_SESSION_TYPE"));
        assert!(!gone("DBUS_SESSION_BUS_ADDRESS"));
        assert!(gone("KITTY_WINDOW_ID"), "the others stay");
    }

    #[tokio::test]
    async fn a_manager_that_cannot_answer_is_an_empty_block() {
        let dir = tempfile::tempdir().unwrap();
        assert!(manager_block(&dir.path().join("absent")).await.is_empty());
        for (name, body) in [
            ("fails", "echo WAYLAND_DISPLAY=wayland-1; exit 1"),
            ("hangs", "exec sleep 30"),
        ] {
            let script = dir.path().join(name);
            crate::write_script::write_script(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(manager_block(&script).await.is_empty(), "{name}");
        }
    }
}
