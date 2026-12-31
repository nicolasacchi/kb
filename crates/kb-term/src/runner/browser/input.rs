//! What the person does, in the words of Chromium.

use std::time::Duration;

use serde_json::{json, Value};

use super::cdp::Cdp;
use crate::wire::{
    BrowserEvent, BrowserKey, BROWSER_EVENTS_MAX, BROWSER_TEXT_MAX_BYTES, BROWSER_WHEEL_MAX,
};

/// How long one step of an event may take. A page that is busy does the event
/// later; the next one is not held up longer than this.
const STEP_WAIT: Duration = Duration::from_millis(1000);

/// Whether a batch is within the limits.
pub fn within_limits(events: &[BrowserEvent]) -> bool {
    let text: usize = events
        .iter()
        .map(|e| match e {
            BrowserEvent::Text { text } => text.0.len(),
            _ => 0,
        })
        .sum();
    let near = |n: &i32| (-BROWSER_WHEEL_MAX..=BROWSER_WHEEL_MAX).contains(n);
    (1..=BROWSER_EVENTS_MAX).contains(&events.len())
        && text <= BROWSER_TEXT_MAX_BYTES
        && events.iter().all(|e| match e {
            BrowserEvent::Wheel { dx, dy, .. } => near(dx) && near(dy),
            _ => true,
        })
}

/// A key: its name, its code, its number, the modifiers (2 is Ctrl, 8 is
/// Shift), what it types and the command it stands for.
struct Press {
    key: &'static str,
    code: &'static str,
    vk: u8,
    modifiers: u8,
    text: Option<&'static str>,
    command: Option<&'static str>,
}

/// `None` for the two that are buttons of the browser.
fn press(key: BrowserKey) -> Option<Press> {
    let (key, code, vk) = match key {
        BrowserKey::Enter => ("Enter", "Enter", 13),
        BrowserKey::Tab | BrowserKey::BackTab => {
            return Some(Press {
                key: "Tab",
                code: "Tab",
                vk: 9,
                modifiers: if key == BrowserKey::BackTab { 8 } else { 0 },
                text: None,
                command: None,
            })
        }
        BrowserKey::Backspace => ("Backspace", "Backspace", 8),
        BrowserKey::Delete => ("Delete", "Delete", 46),
        BrowserKey::Escape => ("Escape", "Escape", 27),
        BrowserKey::Left => ("ArrowLeft", "ArrowLeft", 37),
        BrowserKey::Up => ("ArrowUp", "ArrowUp", 38),
        BrowserKey::Right => ("ArrowRight", "ArrowRight", 39),
        BrowserKey::Down => ("ArrowDown", "ArrowDown", 40),
        BrowserKey::Home => ("Home", "Home", 36),
        BrowserKey::End => ("End", "End", 35),
        BrowserKey::PageUp => ("PageUp", "PageUp", 33),
        BrowserKey::PageDown => ("PageDown", "PageDown", 34),
        BrowserKey::SelectAll => {
            return Some(Press {
                key: "a",
                code: "KeyA",
                vk: 65,
                modifiers: 2,
                text: None,
                command: Some("selectAll"),
            })
        }
        BrowserKey::Back | BrowserKey::Reload => return None,
    };
    Some(Press {
        key,
        code,
        vk,
        modifiers: 0,
        text: (vk == 13).then_some("\r"),
        command: None,
    })
}

/// Do one event. One that fails is dropped: the picture shows what came of it.
pub async fn send(cdp: &Cdp, session: &str, css: (u16, u16), event: &BrowserEvent) {
    let step = |method: &'static str, params: Value| async move {
        let _ = cdp.call_within(STEP_WAIT, session, method, params).await;
    };
    let at = |x: &u16, y: &u16| {
        let side = |part: u16, whole: u16| f64::from(part) * f64::from(whole) / 65535.0;
        (side(*x, css.0), side(*y, css.1))
    };
    match event {
        BrowserEvent::Tap { x, y } => {
            let (x, y) = at(x, y);
            for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
                let button = if kind == "mouseMoved" { "none" } else { "left" };
                let clicks = u8::from(kind != "mouseMoved");
                let how = json!({
                    "type": kind, "x": x, "y": y,
                    "button": button, "buttons": buttons, "clickCount": clicks,
                });
                step("Input.dispatchMouseEvent", how).await;
            }
        }
        BrowserEvent::Wheel { x, y, dx, dy } => {
            let (x, y) = at(x, y);
            let how = json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy });
            step("Input.dispatchMouseEvent", how).await;
        }
        BrowserEvent::Text { text } => match single(&text.0) {
            // Pages that act at each key, as boxes for a code do, get a key.
            Some(c) => {
                let vk = if c.is_ascii_alphanumeric() || c == ' ' {
                    u32::from(c.to_ascii_uppercase())
                } else {
                    0
                };
                let key = c.to_string();
                let down = json!({
                    "type": "keyDown", "key": key, "text": key, "windowsVirtualKeyCode": vk,
                });
                let up = json!({ "type": "keyUp", "key": key, "windowsVirtualKeyCode": vk });
                step("Input.dispatchKeyEvent", down).await;
                step("Input.dispatchKeyEvent", up).await;
            }
            None => step("Input.insertText", json!({ "text": text.0 })).await,
        },
        BrowserEvent::Key {
            key: BrowserKey::Reload,
        } => step("Page.reload", json!({})).await,
        BrowserEvent::Key {
            key: BrowserKey::Back,
        } => {
            let history = cdp
                .call(session, "Page.getNavigationHistory", json!({}))
                .await
                .unwrap_or_default();
            let at = history["currentIndex"].as_u64().unwrap_or_default() as usize;
            if let Some(before) = at.checked_sub(1) {
                let entry = json!({ "entryId": history["entries"][before]["id"] });
                step("Page.navigateToHistoryEntry", entry).await;
            }
        }
        BrowserEvent::Key { key } => {
            let Some(press) = press(*key) else { return };
            let kind = if press.text.is_some() {
                "keyDown"
            } else {
                "rawKeyDown"
            };
            let mut how = json!({
                "type": kind, "key": press.key, "code": press.code,
                "windowsVirtualKeyCode": press.vk, "modifiers": press.modifiers,
            });
            if let Some(text) = press.text {
                how["text"] = Value::from(text);
            }
            if let Some(command) = press.command {
                how["commands"] = json!([command]);
            }
            step("Input.dispatchKeyEvent", how).await;
            let up = json!({
                "type": "keyUp", "key": press.key, "code": press.code,
                "windowsVirtualKeyCode": press.vk, "modifiers": press.modifiers,
            });
            step("Input.dispatchKeyEvent", up).await;
        }
        // Done in the page itself.
        BrowserEvent::Choose { .. } => {}
    }
}

fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    (chars.next().is_none() && (' '..='~').contains(&c)).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Hidden;

    #[test]
    fn a_batch_has_limits() {
        let text = |n: usize| BrowserEvent::Text {
            text: Hidden("x".repeat(n)),
        };
        let wheel = |dy: i32| BrowserEvent::Wheel {
            x: 0,
            y: 0,
            dx: 0,
            dy,
        };
        assert!(!within_limits(&[]));
        assert!(within_limits(&[text(BROWSER_TEXT_MAX_BYTES)]));
        assert!(!within_limits(&[text(BROWSER_TEXT_MAX_BYTES), text(1)]));
        assert!(within_limits(&vec![text(1); BROWSER_EVENTS_MAX]));
        assert!(!within_limits(&vec![text(1); BROWSER_EVENTS_MAX + 1]));
        assert!(within_limits(&[wheel(-BROWSER_WHEEL_MAX)]));
        assert!(!within_limits(&[wheel(BROWSER_WHEEL_MAX + 1)]));
        assert!(!within_limits(&[wheel(i32::MIN)]));
    }

    #[test]
    fn one_plain_letter_is_a_key_and_everything_else_is_put_in() {
        assert_eq!(single("a"), Some('a'));
        assert_eq!(single(" "), Some(' '));
        for text in ["", "ab", "\n", "\u{e8}", "\u{1f600}"] {
            assert_eq!(single(text), None, "{text:?}");
        }
    }
}
