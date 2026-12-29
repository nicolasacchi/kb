//! The look of a terminal: light or dark (TERMLOOK).
//!
//! The word is a user option of the terminal's own holder (`@kb_look`), like
//! every other fact the runner records, and is kept in the launch record too,
//! so a resumed terminal comes back as it was. The two colours each word
//! stands for are in one place, `ResponderCfg`.
//!
//! A program learns them in two ways, and both must say the same. It asks for
//! the background (OSC 11), which tmux answers from what a client reported for
//! the pane, or else from what its first client answered. And it is told about
//! a change (`CSI ? 997`), when it asked to be.
//!
//! The pane's own report is what makes this hold: it wins over every client,
//! the tap's control client included (which has no colours and would answer
//! black), and it stays when the tap or the anchor starts again.

use crate::responder::ResponderCfg;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{records, Runner, RunnerError};
use crate::wire::{Look, LookData};

/// The look option key (unset = started without a look, which is dark).
pub const LOOK_OPTION: &str = "@kb_look";
/// `1` when kb started the program on a theme that follows the look.
pub const FOLLOWS_OPTION: &str = "@kb_look_follows";

/// Give a running terminal another look and tell its program, once.
///
/// The order matters. A program asks for its colours the moment it is told,
/// so every answer is the new one before the message goes out. The word comes
/// last: when a step before it fails, the caller gets the error, the terminal
/// still says its old look, and the next try does all of it again. The look it
/// already has sends nothing: a second message would only make it draw twice.
pub async fn set_look<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    look: Look,
) -> Result<LookData, RunnerError> {
    let missing = || RunnerError::NotFound(format!("no session {id}"));
    let no_anchor = || RunnerError::TmuxFailed("no anchor to report the colours".to_string());
    runner.refuse_if_pausing(id)?;
    let lock = runner.id_lock(id).await;
    let _held = lock.lock().await;
    // A pause or a kill may have ended it while this call waited.
    let sock = runner.holder_socket(id);
    if !sock.exists() {
        return Err(missing());
    }
    let out = runner
        .tmux
        .run(&sock, &["show-options", "-gqv", LOOK_OPTION], None)
        .await?;
    if !out.ok {
        return Err(missing());
    }
    let before = Look::parse(out.stdout.trim()).unwrap_or_else(|| runner.cfg.default_look());
    let anchored = runner.anchor_pid(id).await.is_some();
    // A try that failed half way leaves the anchor in another look than the
    // word. The pane may have taken that report, so the old look is no repeat.
    let settled = !anchored || runner.client_colours(id).await.dark == matches!(before, Look::Dark);
    if before == look && settled {
        return Ok(LookData {
            look,
            changed: false,
        });
    }
    if !anchored {
        return Err(no_anchor());
    }
    let colours = runner.cfg.responder_for(Some(look));
    let anchor = runner
        .set_client_colours(id, &colours)
        .await
        .ok_or_else(no_anchor)?;
    try_report(runner, id, &colours).await?;
    anchor.write(colours.changed_message().to_vec()).await?;
    let out = runner
        .tmux
        .run(
            &sock,
            &["set-option", "-g", LOOK_OPTION, look.as_str()],
            None,
        )
        .await?;
    if !out.ok {
        return Err(missing());
    }
    let dir = records::session_dir(&runner.sessions_dir(), id);
    if let Some(mut rec) = records::read_launch(&dir) {
        rec.look = Some(look.as_str().to_string());
        if let Err(e) = records::write_launch(&dir, &rec) {
            tracing::warn!(id, error = %e, "could not write the look in the launch record");
        }
    }
    Ok(LookData {
        look,
        changed: true,
    })
}

/// Store `colours` as the pane's own report, through the anchor: it is there
/// before the tap and after it, and tmux takes the report from any client.
///
/// Best effort, for a launch and for a runner that starts. Without it the
/// anchor's own answers still stand, so neither fails on it.
pub(crate) async fn report_colours<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    colours: &ResponderCfg,
) {
    if let Err(e) = try_report(runner, id, colours).await {
        tracing::warn!(id, error = %e, "could not report the terminal's colours");
    }
}

async fn try_report<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    colours: &ResponderCfg,
) -> Result<(), RunnerError> {
    let failed = |what: &str| RunnerError::TmuxFailed(what.to_string());
    let anchor = runner
        .anchor_pid(id)
        .await
        .ok_or_else(|| failed("no anchor"))?
        .to_string();
    let sock = runner.holder_socket(id);
    let out = runner
        .tmux
        .run(
            &sock,
            &[
                "display-message",
                "-p",
                "-t",
                "kb",
                "#{pane_id}",
                ";",
                "list-clients",
                "-F",
                "#{client_pid} #{client_name}",
            ],
            None,
        )
        .await?;
    let mut lines = out.stdout.lines();
    let pane = lines
        .next()
        .map(str::trim)
        .filter(|p| p.starts_with('%'))
        .ok_or_else(|| failed("no pane"))?;
    let client = lines
        .filter_map(|l| l.split_once(' '))
        .find(|(pid, _)| *pid == anchor)
        .map(|(_, name)| name.trim())
        .ok_or_else(|| failed("the anchor is not attached"))?;
    let [fg, bg] = colours.reports().map(|r| format!("{pane}:{r}"));
    let out = runner
        .tmux
        .run(
            &sock,
            &[
                "refresh-client",
                "-t",
                client,
                "-r",
                &fg,
                ";",
                "refresh-client",
                "-t",
                client,
                "-r",
                &bg,
            ],
            None,
        )
        .await?;
    if !out.ok {
        return Err(failed(out.stderr.trim()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::discovery::fake_host::{FakeHost, IDS};

    const DARK: &str = "\x1b[?997;1n";
    const LIGHT: &str = "\x1b[?997;2n";

    async fn dark_anchor(host: &FakeHost, id: &str) -> u32 {
        let anchor = crate::runner::anchor::Anchor::spawn(
            &host.runner.cfg.tmux_bin,
            &host.runner.holder_socket(id),
            80,
            24,
            9,
            18,
            &host.runner.cfg.responder_for(Some(Look::Dark)),
        )
        .unwrap();
        let pid = anchor.pid();
        host.runner.store_anchor(id, anchor).await;
        host.client_attached().await;
        pid
    }

    /// Where `what` is in the calls, if it is there.
    fn call(host: &FakeHost, what: &str) -> Option<usize> {
        host.calls().iter().position(|c| c.contains(what))
    }

    fn record(host: &FakeHost, id: &str) -> std::path::PathBuf {
        let dir = records::session_dir(&host.runner.sessions_dir(), id);
        std::fs::create_dir_all(&dir).unwrap();
        let rec = records::LaunchRecord {
            schema: records::LAUNCH_SCHEMA.to_string(),
            harness: "claude".to_string(),
            cwd: "/work/proj".to_string(),
            started_unix: 1_700_000_000,
            resume_sid: None,
            renderer: None,
            look: Some("light".to_string()),
            own_theme: true,
        };
        records::write_launch(&dir, &rec).unwrap();
        dir
    }

    /// The look a terminal has already costs one question and tells nobody.
    #[tokio::test]
    async fn the_same_look_changes_and_sends_nothing() {
        for (options, look) in [
            (&[(LOOK_OPTION, "light")][..], Look::Light),
            (&[(LOOK_OPTION, "dark")][..], Look::Dark),
            // Started without a look: it is dark.
            (&[][..], Look::Dark),
        ] {
            let host = FakeHost::new(options);
            let data = set_look(&host.runner, IDS[0], look).await.unwrap();
            assert_eq!(
                data,
                LookData {
                    look,
                    changed: false
                }
            );
            let calls = host.calls();
            assert_eq!(calls.len(), 1, "{calls:?}");
            assert!(
                calls[0].ends_with("show-options -gqv @kb_look"),
                "{calls:?}"
            );
        }
    }

    /// A change is stored in both places, the anchor and every hidden client
    /// answer with the new colours, the pane gets its report, and the anchor
    /// says it once.
    #[tokio::test]
    async fn a_change_is_stored_answered_reported_and_said_once() {
        let host = FakeHost::new(&[(LOOK_OPTION, "light")]);
        let id = IDS[0];
        let dir = record(&host, id);
        let anchor = crate::runner::anchor::Anchor::spawn(
            &host.runner.cfg.tmux_bin,
            &host.runner.holder_socket(id),
            80,
            24,
            9,
            18,
            &host.runner.cfg.responder_for(Some(Look::Light)),
        )
        .unwrap();
        let pid = anchor.pid();
        host.runner.store_anchor(id, anchor).await;
        host.client_attached().await;
        host.set_clients(&format!("{pid} /dev/pts/7"));

        let data = set_look(&host.runner, id, Look::Dark).await.unwrap();
        assert!(data.changed);
        host.typed(DARK.as_bytes()).await;
        assert!(host.runner.client_colours(id).await.dark);

        let calls = host.calls();
        let stored = calls.last().unwrap();
        assert!(stored.ends_with("set-option -g @kb_look dark"), "{calls:?}");
        let want = "refresh-client -t /dev/pts/7 -r %0:\x1b]10;rgb:d4d4/d4d4/d4d4\x07 ; \
                    refresh-client -t /dev/pts/7 -r %0:\x1b]11;rgb:1e1e/1e1e/1e1e\x07";
        assert!(calls.iter().any(|c| c.ends_with(want)), "{calls:?}");

        let rec = records::read_launch(&dir).unwrap();
        assert_eq!(rec.look.as_deref(), Some("dark"));
        assert!(rec.own_theme, "the rest of the record stays");
    }

    #[tokio::test]
    async fn an_absent_or_silent_terminal_is_not_found() {
        let host = FakeHost::new(&[]);
        let absent = set_look(&host.runner, "dddd4444", Look::Light).await;
        assert_eq!(absent.unwrap_err().code(), "not-found");
        assert!(host.calls().is_empty());
        host.stop_answering();
        let silent = set_look(&host.runner, IDS[0], Look::Light).await;
        assert_eq!(silent.unwrap_err().code(), "not-found");
    }

    /// Without an anchor nobody can tell the program: that is an error, and
    /// the terminal does not say a look its program was never told.
    #[tokio::test]
    async fn a_terminal_without_an_anchor_keeps_its_old_look() {
        let host = FakeHost::new(&[]);
        let err = set_look(&host.runner, IDS[0], Look::Light).await;
        assert_eq!(err.unwrap_err().code(), "tmux-failed");
        assert_eq!(call(&host, "refresh-client"), None);
        assert_eq!(call(&host, "set-option"), None);
    }

    /// A report that failed stores no word and sends no message. The next try
    /// does it all, also when that try asks for the look the word still says.
    #[tokio::test]
    async fn a_failed_report_is_an_error_and_the_next_try_repairs_it() {
        let host = FakeHost::new(&[(LOOK_OPTION, "dark")]);
        let id = IDS[0];
        let pid = dark_anchor(&host, id).await;
        // tmux does not list the anchor.
        let failed = set_look(&host.runner, id, Look::Light).await;
        assert_eq!(failed.unwrap_err().code(), "tmux-failed");
        assert_eq!(call(&host, "refresh-client"), None);
        assert_eq!(call(&host, "set-option"), None);

        host.set_clients(&format!("{pid} /dev/pts/7"));
        assert!(
            set_look(&host.runner, id, Look::Dark)
                .await
                .unwrap()
                .changed
        );
        host.typed(DARK.as_bytes()).await;
        assert!(call(&host, "rgb:1e1e/1e1e/1e1e").is_some());
        assert!(call(&host, "set-option -g @kb_look dark").is_some());
        assert!(
            !set_look(&host.runner, id, Look::Dark)
                .await
                .unwrap()
                .changed
        );

        assert!(
            set_look(&host.runner, id, Look::Light)
                .await
                .unwrap()
                .changed
        );
        host.typed(format!("{DARK}{LIGHT}").as_bytes()).await;
        assert!(call(&host, "rgb:f3f3/f1f1/ecec") < call(&host, "set-option -g @kb_look light"));
    }
}
