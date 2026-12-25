//! One message to one device: encrypted, signed, and dialled under the same
//! address policy as the webhook bridge, which here also refuses this host
//! itself. A redirect is never followed.

use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE};
use reqwest::StatusCode;

use super::crypto::{encrypt, Sender};
use super::store::Device;

const TIMEOUT: Duration = Duration::from_secs(10);

/// What became of one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The push service has it. Whether the device shows it is not known.
    Accepted,
    /// The subscription is over: the device is to be forgotten.
    Gone,
    /// The push service answered something else.
    Refused(u16),
    /// It was not reached, or may not be.
    Unreachable,
}

/// How long a push service keeps a message for a device that is off, and the
/// topic under which a newer message takes the place of an undelivered one.
#[derive(Clone, Copy)]
pub(crate) struct Delivery<'a> {
    pub keep_secs: u32,
    pub topic: &'a str,
}

/// Which addresses may be dialled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    Public,
    /// The tests' own server.
    #[cfg(test)]
    ThisHost,
}

fn headers(delivery: &Delivery<'_>, authorization: &str) -> Option<HeaderMap> {
    let mut h = HeaderMap::new();
    let mut signed = HeaderValue::from_str(authorization).ok()?;
    signed.set_sensitive(true);
    h.insert(AUTHORIZATION, signed);
    h.insert(CONTENT_ENCODING, HeaderValue::from_static("aes128gcm"));
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert("ttl", HeaderValue::from(delivery.keep_secs));
    h.insert("urgency", HeaderValue::from_static("high"));
    h.insert("topic", HeaderValue::from_str(delivery.topic).ok()?);
    Some(h)
}

/// The client for one endpoint, bound to the addresses that passed the policy:
/// it cannot resolve the name again to another one.
fn client(endpoint: &str, reach: Reach) -> Option<(reqwest::Client, String)> {
    let dial = kb_core::webhook_url::prepare_webhook_dial(endpoint, false).ok()?;
    // The webhook policy lets the operator name this host; a push service is never here.
    if reach == Reach::Public && dial.addrs.iter().any(|a| a.ip().is_loopback()) {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&dial.domain, &dial.addrs)
        .build()
        .ok()?;
    Some((client, dial.url))
}

pub(super) async fn send(
    device: &Device,
    sender: &Sender,
    message: &[u8],
    delivery: Delivery<'_>,
    now_unix: i64,
    reach: Reach,
) -> Outcome {
    let sealed = device.recipient().and_then(|to| encrypt(&to, message).ok());
    let signed = device
        .service()
        .and_then(|origin| sender.authorization(&origin, now_unix).ok());
    let (Some(body), Some(signed)) = (sealed, signed) else {
        // An entry this daemon cannot use will not become usable.
        return Outcome::Gone;
    };
    let Some(headers) = headers(&delivery, &signed) else {
        return Outcome::Unreachable;
    };
    // `getaddrinfo` blocks: off the runtime.
    let endpoint = device.endpoint.clone();
    let dialled = tokio::task::spawn_blocking(move || client(&endpoint, reach)).await;
    let Ok(Some((client, url))) = dialled else {
        tracing::warn!(device = %device.id, "push: the push service cannot be dialled");
        return Outcome::Unreachable;
    };
    match client.post(url).headers(headers).body(body).send().await {
        Ok(r) if r.status().is_success() => Outcome::Accepted,
        Ok(r) if matches!(r.status(), StatusCode::NOT_FOUND | StatusCode::GONE) => Outcome::Gone,
        Ok(r) => {
            tracing::warn!(device = %device.id, status = %r.status(), "push: refused");
            Outcome::Refused(r.status().as_u16())
        }
        Err(e) => {
            // `without_url`: the address is a capability.
            tracing::warn!(device = %device.id, error = %e.without_url(), "push: not sent");
            Outcome::Unreachable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::crypto::new_sender_key;
    use super::super::store::tests::{AUTH, P256DH};
    use super::*;
    use axum::http::HeaderMap as Received;
    use std::sync::{Arc, Mutex};

    fn device(endpoint: &str) -> Device {
        Device {
            id: "d_0123456789ab".into(),
            name: "Synthetic phone".into(),
            endpoint: endpoint.into(),
            p256dh: P256DH.into(),
            auth: AUTH.into(),
            finished: false,
            created_unix: 1,
            zone: None,
            always: false,
            quiet_until: None,
            held: Vec::new(),
        }
    }

    type Seen = Arc<Mutex<Vec<(Received, Vec<u8>)>>>;

    /// A push service that answers `status` and keeps what it was sent.
    async fn service(status: u16) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let kept = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |h: Received, b: axum::body::Bytes| {
            kept.lock().unwrap().push((h, b.to_vec()));
            async move {
                (
                    axum::http::StatusCode::from_u16(status).unwrap(),
                    [("location", "/elsewhere")],
                )
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/synthetic", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, seen)
    }

    async fn send_to(endpoint: &str, reach: Reach) -> Outcome {
        let sender = Sender::from_pkcs8(&new_sender_key().unwrap()).unwrap();
        let delivery = Delivery {
            keep_secs: 60,
            topic: "t-synthetic",
        };
        send(
            &device(endpoint),
            &sender,
            b"synthetic-message",
            delivery,
            1_000,
            reach,
        )
        .await
    }

    #[tokio::test]
    async fn a_message_goes_out_sealed_and_signed() {
        let (url, seen) = service(201).await;
        assert_eq!(send_to(&url, Reach::ThisHost).await, Outcome::Accepted);
        let seen = seen.lock().unwrap();
        let (headers, body) = &seen[0];
        assert_eq!(headers["content-encoding"], "aes128gcm");
        assert_eq!(headers["ttl"], "60");
        assert_eq!(headers["urgency"], "high");
        assert_eq!(headers["topic"], "t-synthetic");
        assert!(headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("vapid t="));
        let plain = b"synthetic-message";
        assert!(!body.windows(plain.len()).any(|w| w == plain));
    }

    #[tokio::test]
    async fn the_answer_of_the_service_says_what_became_of_it() {
        for (status, want) in [
            (200, Outcome::Accepted),
            (404, Outcome::Gone),
            (410, Outcome::Gone),
            (403, Outcome::Refused(403)),
            (429, Outcome::Refused(429)),
            (302, Outcome::Refused(302)),
        ] {
            let (url, seen) = service(status).await;
            assert_eq!(send_to(&url, Reach::ThisHost).await, want, "{status}");
            assert_eq!(
                seen.lock().unwrap().len(),
                1,
                "{status}: no redirect, no second try"
            );
        }
    }

    #[tokio::test]
    async fn this_host_and_the_local_network_are_never_dialled() {
        let (url, seen) = service(201).await;
        for endpoint in [
            url.as_str(),
            "https://10.0.0.1/a",
            "https://169.254.169.254/a",
        ] {
            assert_eq!(
                send_to(endpoint, Reach::Public).await,
                Outcome::Unreachable,
                "{endpoint}"
            );
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_entry_that_cannot_be_used_is_over() {
        let sender = Sender::from_pkcs8(&new_sender_key().unwrap()).unwrap();
        let broken = Device {
            auth: "AAAA".into(),
            ..device("https://push.example.net/a")
        };
        let delivery = Delivery {
            keep_secs: 60,
            topic: "t",
        };
        let got = send(&broken, &sender, b"x", delivery, 1, Reach::Public).await;
        assert_eq!(got, Outcome::Gone);
    }
}
