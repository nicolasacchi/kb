//! The same tests against two providers: one in memory, and Proton Pass with a
//! fake `pass-cli`. What passes for both does not know which one it is.

use super::proton_pass::{self, ProtonPass};
use super::vault::*;
use super::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

type Fields = Vec<(String, Secret)>;

/// A provider that is nothing but a list: name, fields, values.
#[derive(Default)]
struct Memory(Mutex<Vec<(String, Fields)>>);

impl Memory {
    fn with<T>(&self, entry: &Entry, f: impl FnOnce(&mut Fields) -> T) -> T {
        f(&mut self.0.lock().unwrap()[entry.id.parse::<usize>().unwrap()].1)
    }
}

impl Vault for Memory {
    fn installed(&self) -> bool {
        true
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        let all = self.0.lock().unwrap();
        let entry = |(id, (name, _)): (usize, &(String, _))| Entry {
            name: name.clone(),
            id: id.to_string(),
        };
        Ok(all.iter().enumerate().map(entry).collect())
    }
    fn fields(&self, entry: &Entry) -> Result<Vec<String>> {
        Ok(self.with(entry, |f| f.iter().map(|(name, _)| name.clone()).collect()))
    }
    fn read(&self, entry: &Entry, field: &str) -> Result<Option<Secret>> {
        let of = |f: &mut Fields| {
            let found = f.iter().find(|(name, _)| name == field);
            found.map(|(_, value)| value.clone())
        };
        Ok(self.with(entry, of))
    }
    fn create(&self, name: &str, value: &Secret) -> Result<()> {
        let fields = vec![(MAIN_FIELD.to_owned(), value.clone())];
        self.0.lock().unwrap().push((name.to_owned(), fields));
        Ok(())
    }
    fn replace(&self, entry: &Entry, value: &Secret) -> Result<()> {
        self.with(entry, |f| f[0].1 = value.clone());
        Ok(())
    }
}

fn fake_proton(store: &Path) -> ProtonPass {
    let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/secret/pass-cli");
    ProtonPass {
        config: proton_pass::Config {
            command: Some(fake),
            session_dir: Some(store.to_owned()),
            ..Default::default()
        },
        vault: "Agents".into(),
        limit: Duration::from_secs(60),
        why: "a test".into(),
    }
}

fn on_each_provider(test: impl Fn(&dyn Vault)) {
    test(&Memory::default());
    let store = tempfile::tempdir().unwrap();
    test(&fake_proton(store.path()));
}

fn secret(text: &str) -> Secret {
    Secret::new(text.to_owned())
}

/// What `kb secret run` would put in the variable.
fn value_of(vault: &dyn Vault, text: &str) -> Result<Secret> {
    let mut got = values(vault, "Agents", &[key(text).unwrap()])?;
    assert_eq!(got.len(), 1);
    Ok(got.remove(0).1)
}

#[test]
fn a_saved_value_comes_back_to_the_byte() {
    on_each_provider(|vault| {
        assert!(vault.installed());
        for (name, value) in [
            ("shop test", "fake \"quoted\" \\ è $HOME 'x'"),
            (
                "a key: of (several) lines",
                "-----BEGIN FAKE-----\nAAAA\n-----END FAKE-----\n",
            ),
        ] {
            store(vault, name, &secret(value), false).unwrap();
            assert_eq!(value_of(vault, &format!("K={name}")), Ok(secret(value)));
            assert_eq!(
                value_of(vault, &format!("K={name}/password")),
                Ok(secret(value))
            );
        }
        let want = ["a key: of (several) lines: password", "shop test: password"];
        assert_eq!(listing(vault).unwrap(), want);
    });
}

#[test]
fn a_key_is_replaced_only_when_asked_and_stays_one_entry() {
    on_each_provider(|vault| {
        store(vault, "db", &secret("fake-old"), false).unwrap();
        let refused = store(vault, "db", &secret("fake-new"), false);
        assert_eq!(refused, Err(Fail::Exists("db".into())));
        assert_eq!(value_of(vault, "K=db"), Ok(secret("fake-old")));
        store(vault, "db", &secret("fake-new"), true).unwrap();
        assert_eq!(value_of(vault, "K=db"), Ok(secret("fake-new")));
        assert_eq!(vault.entries().unwrap().len(), 1);
        store(vault, "other", &secret("fake-one"), true).unwrap();
        assert_eq!(vault.entries().unwrap().len(), 2);
    });
}

#[test]
fn what_is_missing_or_double_is_said_by_name() {
    on_each_provider(|vault| {
        let told = |text: &str| match value_of(vault, text) {
            Err(Fail::NotFound(text)) => text,
            other => panic!("{other:?}"),
        };
        assert!(told("K=nope").contains("no entry \"nope\" in the vault \"Agents\""));
        vault.create("db", &secret("fake-1")).unwrap();
        assert!(told("K=db/user").contains("it has: password"));
        vault.create("db", &secret("fake-2")).unwrap();
        assert!(told("K=db").contains("more than one"));
        let double = store(vault, "db", &secret("fake-3"), true);
        assert!(matches!(double, Err(Fail::NotFound(_))));
    });
}

/// "è" as one character, and as "e" with an accent after it.
#[test]
fn a_name_is_found_however_its_accent_is_stored() {
    on_each_provider(|vault| {
        store(vault, "caffe\u{300}", &secret("fake-1"), false).unwrap();
        assert_eq!(value_of(vault, "K=caff\u{e8}"), Ok(secret("fake-1")));
        let again = store(vault, "caff\u{e8}", &secret("fake-2"), false);
        assert!(matches!(again, Err(Fail::Exists(_))));
    });
}

#[test]
fn names_that_could_not_be_asked_for_are_refused() {
    on_each_provider(|vault| {
        for name in ["", " db", "db ", "a/b", "a\nb"] {
            assert!(
                store(vault, name, &secret("fake-1"), false).is_err(),
                "{name:?}"
            );
        }
        assert!(vault.entries().unwrap().is_empty());
    });
}

#[test]
fn a_key_is_env_name_and_field() {
    let of = |text| key(text).map(|k| (k.env, k.name, k.field));
    assert_eq!(of("A=shop test"), Some(("A", "shop test", "password")));
    assert_eq!(of("_a1=db/user"), Some(("_a1", "db", "user")));
    assert_eq!(of("A=x=y/b/c"), Some(("A", "x=y/b", "c")));
    for wrong in ["A", "=db", "1A=db", "A-B=db", "A=", "A=/x", "A=db/"] {
        assert_eq!(of(wrong), None, "{wrong}");
    }
}

#[test]
fn a_random_key_is_long_and_never_the_same() {
    let (a, b) = (random().unwrap(), random().unwrap());
    assert_eq!(a.expose().len(), 40);
    assert!(a.expose().bytes().all(|c| c.is_ascii_alphanumeric()));
    assert!(a != b);
    assert_eq!(format!("{a:?}"), "Secret");
}

/// Everything but the provider's own file, the line that takes it in and the
/// configuration is free of its name: another password manager changes nothing
/// else.
#[test]
fn only_its_own_file_knows_the_provider() {
    for (file, text) in [
        ("exec.rs", include_str!("exec.rs")),
        ("filter.rs", include_str!("filter.rs")),
        ("vault.rs", include_str!("vault.rs")),
        (
            "mod.rs",
            include_str!("mod.rs")
                .replace("mod proton_pass;", "")
                .as_str(),
        ),
    ] {
        for word in ["proton", "pass-cli", "pass_cli"] {
            assert!(!text.to_lowercase().contains(word), "{file} names {word}");
        }
    }
    for text in [hint_text("Agents"), explain(&Fail::NoAnswer("x".into())).1] {
        assert!(!text.to_lowercase().contains("proton"), "{text}");
    }
    let codes: std::collections::BTreeSet<i32> = [
        Fail::Setup(String::new()),
        Fail::LoggedOut(String::new()),
        Fail::NoAnswer(String::new()),
        Fail::NotFound(String::new()),
        Fail::Exists(String::new()),
        Fail::Other(String::new()),
    ]
    .iter()
    .map(|f| explain(f).0)
    .collect();
    assert_eq!(codes.len(), 6, "each failure has its own exit code");
}
