//! One view: after the ok line of `browser_view` its connection carries the
//! envelopes of `docs/kb-term.md` "The socket", both ways, to its end.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::term::{Term, ToView};
use crate::wire::{
    decode_browser_frame, encode_envelope, BrowserClientFrame, EnvelopeDecoder, BROWSER_VIEW_PX,
    ENV_BINARY, ENV_TEXT,
};

/// The longest text frame of a page.
const FRAME_MAX: usize = 256;
/// A picture may be unconfirmed for so long. The daemon ends such a view
/// earlier; this is for one that does not.
const GOT_WAIT: Duration = Duration::from_secs(45);

/// Whether a view may ask for this size.
pub fn is_size(w: u16, h: u16) -> bool {
    BROWSER_VIEW_PX.contains(&w) && BROWSER_VIEW_PX.contains(&h)
}

/// Pass frames until either side ends or says something it may not. The view
/// is over then.
pub async fn splice<R, W>(
    term: Arc<Term>,
    view: String,
    mut from_term: mpsc::UnboundedReceiver<ToView>,
    mut from_page: R,
    mut to_page: W,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let waiting = std::sync::Mutex::new(None::<(u32, Instant)>);
    let set = |to: Option<(u32, Instant)>| {
        *waiting.lock().unwrap_or_else(|p| p.into_inner()) = to;
    };
    let get = || *waiting.lock().unwrap_or_else(|p| p.into_inner());
    let out = async {
        while let Some(next) = from_term.recv().await {
            let bytes = match next {
                ToView::State(frame) => serde_json::to_vec(&frame)
                    .ok()
                    .and_then(|body| encode_envelope(ENV_TEXT, &body).ok()),
                ToView::Picture(picture) => {
                    if let Ok((head, _)) = decode_browser_frame(&picture) {
                        set(Some((head.frame, Instant::now() + GOT_WAIT)));
                    }
                    encode_envelope(ENV_BINARY, &picture).ok()
                }
            };
            let Some(bytes) = bytes else { return };
            if to_page.write_all(&bytes).await.is_err() {
                return;
            }
        }
    };
    let back = async {
        let mut decoder = EnvelopeDecoder::new();
        let mut chunk = [0u8; 1024];
        while let Ok(n @ 1..) = from_page.read(&mut chunk).await {
            let Ok(frames) = decoder.push(&chunk[..n]) else {
                return;
            };
            for frame in frames {
                if frame.kind != ENV_TEXT || frame.body.len() > FRAME_MAX {
                    return;
                }
                match serde_json::from_slice(&frame.body) {
                    Ok(BrowserClientFrame::Size { w, h }) if is_size(w, h) => {
                        term.view_size(&view, (w, h));
                    }
                    Ok(BrowserClientFrame::Got { frame }) => {
                        if get().is_some_and(|(n, _)| n == frame) {
                            set(None);
                        }
                        term.view_got(&view, frame);
                    }
                    _ => return,
                }
            }
        }
    };
    let overdue = async {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if get().is_some_and(|(_, until)| Instant::now() > until) {
                return;
            }
        }
    };
    tokio::select! {
        () = out => {}
        () = back => {}
        () = overdue => {}
    }
    term.view_left(&view);
}
