//! Compression of large terminal frames, for a browser that asked for it
//! (`?deflate=1` on the upgrade).
//!
//! The first screen of a terminal carries its whole history, up to a few
//! MB of text and escape sequences, and neither the WebSocket library nor
//! a reverse proxy compresses it. The tap sends it in 64 KiB steps; each
//! step is compressed on its own here, so the browser still shows the
//! screen as it arrives.
//!
//! A compressed frame is
//! `[8-byte BE offset, top bit set][u32 BE payload length][raw deflate of
//! the payload]`. Offsets stay below 2^53, so a plain frame never has that
//! bit. Everything else (small frames, text frames, every frame of a
//! browser that did not ask) passes untouched, and the order never changes.

use std::future::Future;
use std::io::Write;
use std::pin::Pin;

use flate2::{write::DeflateEncoder, Compression};
use tokio::task::JoinHandle;

use super::runner_client::{StreamError, StreamItem};
use super::ws::Upstream;

/// Frames below this stay plain. The echo of a key and the redraw of one
/// screen are smaller, so typing never waits for a compression.
const DEFLATE_MIN: usize = 16 * 1024;
/// Length of the offset header of a binary frame.
const OFFSET_LEN: usize = 8;
/// Set in the first header byte of a compressed frame.
const DEFLATED: u8 = 0x80;

/// An [`Upstream`] that compresses the large binary frames of another one.
///
/// `recv` is cancel-safe as the relay needs it: a frame taken from the
/// inner stream goes straight into `job`, and a dropped `recv` leaves the
/// job there for the next call. Input from the browser therefore goes on
/// while a frame is compressed.
pub(crate) struct Deflating<U: Upstream> {
    inner: U,
    on: bool,
    /// The frame being compressed on the blocking pool. Nothing more is
    /// read until it is handed out, so this adds one frame at a time to
    /// what the relay holds.
    job: Option<JoinHandle<Vec<u8>>>,
}

impl<U: Upstream> Deflating<U> {
    pub(crate) fn new(inner: U, on: bool) -> Self {
        Self {
            inner,
            on,
            job: None,
        }
    }
}

impl<U: Upstream> Upstream for Deflating<U> {
    fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
        Box::pin(async move {
            if self.job.is_none() {
                match self.inner.recv().await {
                    Some(StreamItem::Binary(frame)) if self.on && frame.len() >= DEFLATE_MIN => {
                        self.job = Some(tokio::task::spawn_blocking(move || deflate_frame(frame)));
                    }
                    other => return other,
                }
            }
            let done = self.job.as_mut()?.await;
            self.job = None;
            // A lost job is a lost frame: end the stream, the browser
            // rejoins.
            done.ok().map(StreamItem::Binary)
        })
    }

    fn send<'a>(
        &'a mut self,
        item: StreamItem,
    ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
        Box::pin(async move {
            let sent = self.inner.send(item).await;
            // The relay stops reading at a failed write, but the frame in
            // `job` was read before it, and an `exit` may stand behind it.
            // Both still go out: a dead stream then ends `recv`, or fails
            // the next write.
            if self.job.is_some() {
                return Ok(());
            }
            sent
        })
    }
}

/// Compress one binary frame of at least [`DEFLATE_MIN`] bytes. The frame
/// comes back as it was if that does not make it smaller.
fn deflate_frame(frame: Vec<u8>) -> Vec<u8> {
    let (offset, payload) = frame.split_at(OFFSET_LEN);
    let Ok(size) = u32::try_from(payload.len()) else {
        return frame;
    };
    let mut out = Vec::with_capacity(frame.len() / 4);
    out.extend_from_slice(offset);
    out[0] |= DEFLATED;
    out.extend_from_slice(&size.to_be_bytes());
    let mut encoder = DeflateEncoder::new(out, Compression::fast());
    match encoder.write_all(payload).and_then(|()| encoder.finish()) {
        Ok(packed) if packed.len() < frame.len() => packed,
        _ => frame,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::Read;
    use std::task::Poll;

    struct Queue(VecDeque<StreamItem>);

    impl Upstream for Queue {
        fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
            Box::pin(async move { self.0.pop_front() })
        }
        fn send<'a>(
            &'a mut self,
            _item: StreamItem,
        ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn frame(offset: u64, payload: &[u8]) -> Vec<u8> {
        let mut out = offset.to_be_bytes().to_vec();
        out.extend_from_slice(payload);
        out
    }

    fn history(len: usize) -> Vec<u8> {
        b"\x1b[32mok\x1b[0m test one passed\r\n"
            .iter()
            .copied()
            .cycle()
            .take(len)
            .collect()
    }

    /// Bytes no compressor makes smaller (xorshift).
    fn noise(len: usize) -> Vec<u8> {
        let mut x: u32 = 0x9e37_79b9;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect()
    }

    /// The plain frame a browser makes of a compressed one.
    fn inflate(packed: &[u8]) -> Vec<u8> {
        assert_eq!(packed[0] & DEFLATED, DEFLATED, "marked as compressed");
        let size = u32::from_be_bytes(packed[8..12].try_into().unwrap()) as usize;
        let mut out = packed[..OFFSET_LEN].to_vec();
        out[0] &= !DEFLATED;
        flate2::read::DeflateDecoder::new(&packed[12..])
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out.len(), OFFSET_LEN + size, "the declared length is exact");
        out
    }

    async fn drain(mut up: impl Upstream) -> VecDeque<StreamItem> {
        let mut out = VecDeque::new();
        while let Some(item) = up.recv().await {
            out.push_back(item);
        }
        out
    }

    #[tokio::test]
    async fn only_large_frames_that_shrink_are_compressed_and_the_order_stays() {
        let seed = frame(4096, &history(64 * 1024));
        let small = frame(4096, &history(DEFLATE_MIN - OFFSET_LEN - 1));
        let picture = frame(20_000, &noise(DEFLATE_MIN));
        let exit = r#"{"t":"exit","seq":1,"code":0,"offset":1}"#;
        let items = VecDeque::from([
            StreamItem::Binary(seed.clone()),
            StreamItem::Binary(small),
            StreamItem::Binary(picture),
            StreamItem::Text(exit.to_string()),
        ]);

        let mut out = drain(Deflating::new(Queue(items.clone()), true)).await;
        let Some(StreamItem::Binary(packed)) = out.pop_front() else {
            panic!("the seed comes first");
        };
        assert!(packed.len() < seed.len() / 4, "{} bytes", packed.len());
        assert_eq!(inflate(&packed), seed);
        assert!(out.iter().eq(items.iter().skip(1)), "the rest is untouched");

        let plain = drain(Deflating::new(Queue(items.clone()), false)).await;
        assert!(plain == items, "nobody asked: not a byte differs");
    }

    /// A runner that is gone: what it sent can still be read, and every
    /// write fails.
    struct Gone(Queue);

    impl Upstream for Gone {
        fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
            self.0.recv()
        }
        fn send<'a>(
            &'a mut self,
            _item: StreamItem,
        ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
            Box::pin(async { Err(StreamError::Unavailable) })
        }
    }

    #[tokio::test]
    async fn a_failed_write_loses_neither_the_frame_in_hand_nor_the_exit_behind_it() {
        let last = frame(0, &history(64 * 1024));
        let exit = StreamItem::Text(r#"{"t":"exit","seq":1,"code":0,"offset":1}"#.to_string());
        let key = StreamItem::Text(r#"{"t":"input","data":"x"}"#.to_string());
        let mut up = Deflating::new(Gone(Queue(VecDeque::from([exit.clone()]))), true);
        let in_hand = last.clone();
        up.job = Some(tokio::task::spawn_blocking(move || deflate_frame(in_hand)));

        assert!(up.send(key.clone()).await.is_ok(), "the frame goes first");
        let Some(StreamItem::Binary(packed)) = up.recv().await else {
            panic!("the frame in hand");
        };
        assert_eq!(inflate(&packed), last);
        assert!(up.recv().await == Some(exit));
        assert!(up.send(key).await.is_err(), "nothing in hand: it ends");
    }

    #[tokio::test]
    async fn a_recv_dropped_while_a_frame_is_compressed_loses_nothing() {
        let first = frame(0, &history(64 * 1024));
        let second = StreamItem::Binary(frame(65_536, b"x"));
        let items = VecDeque::from([StreamItem::Binary(first.clone()), second.clone()]);
        let mut up = Deflating::new(Queue(items), true);
        // One poll takes the frame and starts the job. The future is dropped
        // then, as the relay does when the browser sends something.
        let mut recv = up.recv();
        let polled = futures::poll!(recv.as_mut());
        drop(recv);
        let item = match polled {
            Poll::Ready(item) => item,
            Poll::Pending => up.recv().await,
        };
        let Some(StreamItem::Binary(packed)) = item else {
            panic!("the first frame");
        };
        assert_eq!(inflate(&packed), first);
        assert!(up.recv().await == Some(second));
        assert!(up.recv().await.is_none());
    }
}
