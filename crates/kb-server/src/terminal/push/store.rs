//! The devices that asked for a push message: ONE daemon-owned file
//! (`kb-term-push/1`) with the key this daemon signs with and one entry per
//! browser.
//!
//! The file is a secret (0600): with it somebody could send notifications to
//! these devices, though not read anything. It is therefore not packed into a
//! backup ([`KbPaths::state_members`]): after a restore a device is asked to
//! turn its notifications on again. An endpoint is a capability too: it never
//! leaves the daemon but to be dialled, and is never logged.

use std::fmt;

use kb_core::paths::KbPaths;
use serde::{Deserialize, Serialize};

use super::super::prompts::{is_minted_id, mint_id, write_private};
use super::crypto::{self, Recipient, Sender};

/// The on-disk schema string.
pub(crate) const SCHEMA: &str = "kb-term-push/1";
/// Most devices. One that is gone for good is removed at the next message.
pub(crate) const MAX_DEVICES: usize = 20;
/// Longest device name, in characters after trimming.
const MAX_NAME_CHARS: usize = 60;
const MAX_ENDPOINT_BYTES: usize = 1024;
const ID_PREFIX: &str = "d_";

/// One browser's subscription, as stored.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Device {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    /// Also when a turn ends; a question is always sent.
    pub finished: bool,
    pub created_unix: i64,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("id", &self.id)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl Device {
    pub(crate) fn recipient(&self) -> Option<Recipient> {
        Recipient::parse(&self.p256dh, &self.auth)
    }

    /// `https://host`, what a signature names; `None` for an unreadable one.
    pub(crate) fn service(&self) -> Option<String> {
        reqwest::Url::parse(&self.endpoint)
            .ok()
            .map(|u| u.origin().ascii_serialization())
    }
}

#[derive(Serialize, Deserialize)]
struct Doc {
    schema: String,
    /// The signing key, PKCS#8 in base64url.
    key: String,
    devices: Vec<Device>,
}

/// What the file holds, ready to use.
pub(crate) struct Book {
    pub sender: Sender,
    pub devices: Vec<Device>,
}

/// Why a store operation refused. Carries nothing of the subscription.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    BadDevice(&'static str),
    Full,
    NotFound,
    Corrupt,
    Io,
}

/// What a browser sends to be registered.
pub(crate) struct NewDevice {
    pub name: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub finished: bool,
}

fn load(paths: &KbPaths) -> Result<Option<Doc>, StoreError> {
    let bytes = match std::fs::read(paths.term_push_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            tracing::warn!("term-push: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it must not become a log line.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(Some(doc)),
        _ => {
            tracing::warn!("term-push: file refused (corrupt or unknown schema), left untouched");
            Err(StoreError::Corrupt)
        }
    }
}

fn save(paths: &KbPaths, doc: &Doc) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(doc).map_err(|_| StoreError::Io)?;
    write_private(&paths.term_push_file(), &bytes).map_err(|_| {
        tracing::warn!("term-push: file write failed");
        StoreError::Io
    })
}

fn open(doc: Doc) -> Result<Book, StoreError> {
    let sender = crypto::from_b64(&doc.key)
        .and_then(|k| Sender::from_pkcs8(&k).ok())
        .ok_or(StoreError::Corrupt)?;
    Ok(Book {
        sender,
        devices: doc.devices,
    })
}

/// The devices, or `None` while no device was ever registered.
pub(crate) fn read(paths: &KbPaths) -> Result<Option<Book>, StoreError> {
    load(paths)?.map(open).transpose()
}

/// [`read`], making the signing key when there is none: a browser needs the
/// public half before it can subscribe. The CALLER holds the lock.
pub(crate) fn read_or_create(paths: &KbPaths) -> Result<Book, StoreError> {
    open(load_or_create(paths)?)
}

fn load_or_create(paths: &KbPaths) -> Result<Doc, StoreError> {
    if let Some(doc) = load(paths)? {
        return Ok(doc);
    }
    let doc = Doc {
        schema: SCHEMA.to_string(),
        key: crypto::to_b64(&crypto::new_sender_key().map_err(|_| StoreError::Io)?),
        devices: Vec::new(),
    };
    save(paths, &doc)?;
    Ok(doc)
}

fn check(new: &NewDevice) -> Result<String, StoreError> {
    let name = new.name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(StoreError::BadDevice(
            "the name must be 1 to 60 characters without control characters",
        ));
    }
    // Every push service has a name. Where it leads is judged when it is dialled (`send.rs`).
    let named = reqwest::Url::parse(&new.endpoint)
        .is_ok_and(|u| u.scheme() == "https" && u.domain().is_some_and(|d| d.contains('.')));
    if new.endpoint.len() > MAX_ENDPOINT_BYTES || !named {
        return Err(StoreError::BadDevice(
            "the endpoint must be the https address of a push service",
        ));
    }
    if Recipient::parse(&new.p256dh, &new.auth).is_none() {
        return Err(StoreError::BadDevice(
            "the subscription's keys are not valid",
        ));
    }
    Ok(name.to_string())
}

/// Register a browser and give its id. One that registers its endpoint again
/// keeps its id: only what it said changes. The CALLER holds the lock.
pub(crate) fn add(paths: &KbPaths, new: NewDevice, now_unix: i64) -> Result<String, StoreError> {
    let name = check(&new)?;
    let mut doc = load_or_create(paths)?;
    let known = doc.devices.iter().position(|d| d.endpoint == new.endpoint);
    if known.is_none() && doc.devices.len() >= MAX_DEVICES {
        return Err(StoreError::Full);
    }
    let device = Device {
        id: match known {
            Some(i) => doc.devices[i].id.clone(),
            None => mint_id(ID_PREFIX).map_err(|_| StoreError::Io)?,
        },
        name,
        endpoint: new.endpoint,
        p256dh: new.p256dh,
        auth: new.auth,
        finished: new.finished,
        created_unix: known.map_or(now_unix, |i| doc.devices[i].created_unix),
    };
    let id = device.id.clone();
    match known {
        Some(i) => doc.devices[i] = device,
        None => doc.devices.push(device),
    }
    save(paths, &doc)?;
    Ok(id)
}

/// Forget these devices; true when one of them was there. The signing key
/// stays: another device's subscription is bound to it. The CALLER holds the
/// lock.
pub(crate) fn remove(paths: &KbPaths, ids: &[String]) -> Result<bool, StoreError> {
    let Some(mut doc) = load(paths)? else {
        return Ok(false);
    };
    let before = doc.devices.len();
    doc.devices.retain(|d| !ids.contains(&d.id));
    if doc.devices.len() == before {
        return Ok(false);
    }
    save(paths, &doc)?;
    Ok(true)
}

pub(crate) fn is_device_id(id: &str) -> bool {
    is_minted_id(ID_PREFIX, id)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) const P256DH: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    pub(crate) const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

    pub(crate) fn new_device(endpoint: &str) -> NewDevice {
        NewDevice {
            name: "Synthetic phone".into(),
            endpoint: endpoint.into(),
            p256dh: P256DH.into(),
            auth: AUTH.into(),
            finished: false,
        }
    }

    fn paths() -> (tempfile::TempDir, KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        (tmp, paths)
    }

    #[test]
    fn the_key_is_made_once_and_survives_every_device() {
        let (_tmp, paths) = paths();
        assert!(read(&paths).unwrap().is_none());
        let key = read_or_create(&paths).unwrap().sender.public_key();
        let id = add(&paths, new_device("https://push.example.net/a"), 5).unwrap();
        assert!(is_device_id(&id));
        assert!(remove(&paths, std::slice::from_ref(&id)).unwrap());
        assert!(!remove(&paths, &[id]).unwrap());
        let book = read(&paths).unwrap().unwrap();
        assert!(book.devices.is_empty());
        assert_eq!(book.sender.public_key(), key);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, paths) = paths();
        read_or_create(&paths).unwrap();
        let mode = std::fs::metadata(paths.term_push_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_browser_that_registers_again_keeps_its_entry() {
        let (_tmp, paths) = paths();
        let first = add(&paths, new_device("https://push.example.net/a"), 5).unwrap();
        let again = NewDevice {
            finished: true,
            ..new_device("https://push.example.net/a")
        };
        assert_eq!(add(&paths, again, 9).unwrap(), first);
        let devices = read(&paths).unwrap().unwrap().devices;
        assert_eq!(devices.len(), 1);
        assert_eq!((devices[0].finished, devices[0].created_unix), (true, 5));
    }

    #[test]
    fn what_is_not_a_subscription_is_refused_and_writes_nothing() {
        let (_tmp, paths) = paths();
        let good = "https://push.example.net/a";
        let long = format!(
            "https://push.example.net/{}",
            "x".repeat(MAX_ENDPOINT_BYTES)
        );
        for new in [
            new_device("http://push.example.net/a"),
            new_device("https://127.0.0.1/a"),
            new_device("https://10.1.2.3/a"),
            new_device("https://[::1]/a"),
            new_device("https://localhost/a"),
            new_device("not a url"),
            new_device(&long),
            NewDevice {
                name: "  ".into(),
                ..new_device(good)
            },
            NewDevice {
                name: "a\nb".into(),
                ..new_device(good)
            },
            NewDevice {
                name: "n".repeat(61),
                ..new_device(good)
            },
            NewDevice {
                auth: "AAAA".into(),
                ..new_device(good)
            },
            NewDevice {
                p256dh: AUTH.into(),
                ..new_device(good)
            },
        ] {
            assert!(matches!(add(&paths, new, 1), Err(StoreError::BadDevice(_))));
        }
        assert!(!paths.term_push_file().exists());
    }

    #[test]
    fn the_list_of_devices_is_bounded() {
        let (_tmp, paths) = paths();
        for i in 0..MAX_DEVICES {
            add(
                &paths,
                new_device(&format!("https://push.example.net/{i}")),
                1,
            )
            .unwrap();
        }
        let one_more = new_device("https://push.example.net/more");
        assert_eq!(add(&paths, one_more, 1), Err(StoreError::Full));
        // One that is there may still change what it wants.
        assert!(add(&paths, new_device("https://push.example.net/0"), 1).is_ok());
    }

    #[test]
    fn a_damaged_file_is_left_alone() {
        let (_tmp, paths) = paths();
        let file = paths.term_push_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for text in ["{", r#"{"schema":"kb-term-push/9","key":"","devices":[]}"#] {
            std::fs::write(&file, text).unwrap();
            assert!(matches!(read_or_create(&paths), Err(StoreError::Corrupt)));
            assert_eq!(
                add(&paths, new_device("https://push.example.net/a"), 1),
                Err(StoreError::Corrupt)
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn a_device_does_not_print_its_address() {
        let (_tmp, paths) = paths();
        add(
            &paths,
            new_device("https://push.example.net/synthetic-capability"),
            1,
        )
        .unwrap();
        let shown = format!("{:?}", read(&paths).unwrap().unwrap().devices);
        assert!(
            !shown.contains("synthetic-capability") && !shown.contains(AUTH),
            "{shown}"
        );
    }
}
