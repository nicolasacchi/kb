//! Proton Pass behind [`Vault`], through its program `pass-cli` (2.8).
//!
//! - An entry is a login; the value is in its `password`.
//! - `item update` takes the value as an argument, so it is not used: another
//!   value means a new entry from a template on stdin, and the old one in the
//!   trash once the new one was read back.
//! - Reading a title also finds entries in the trash, so a title is looked up in
//!   the list first and everything after that goes by id. An id may begin with
//!   `-`, hence `--item-id=ID`.

use super::filter::Filter;
use super::vault::{call, Answer, Entry, Fail, Result, Secret, Vault, MAIN_FIELD};
use crate::commands::sessions_handoff::sh_quote;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// `[proton-pass]` in `secret.toml`. What is not set is left to the
/// environment, as for `pass-cli` itself.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The program. Default `pass-cli`, looked up on PATH.
    pub command: Option<PathBuf>,
    /// `PROTON_PASS_SESSION_DIR`.
    pub session_dir: Option<PathBuf>,
    /// `PROTON_PASS_KEY_PROVIDER`: `fs`, `keyring` or `env`.
    pub key_provider: Option<String>,
    /// A file with an access token: kb logs in with it when the login is over.
    pub token_file: Option<PathBuf>,
    /// What a person runs to log in, shown when the login is over.
    pub login: Option<String>,
}

pub struct ProtonPass {
    pub config: Config,
    pub vault: String,
    pub limit: Duration,
    /// Why, for the log that Proton keeps of an agent's calls.
    pub why: String,
}

/// The longest reason `pass-cli` takes, in characters.
const WHY_MAX: usize = 300;

/// What `pass-cli` says when there is no login that works.
const LOGGED_OUT: [&str; 3] = [
    "requires an authenticated client",
    "session has been invalidated",
    "log in again",
];

impl ProtonPass {
    fn program(&self) -> PathBuf {
        let program = self.config.command.clone();
        super::config::expand(program.unwrap_or_else(|| "pass-cli".into()))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.program());
        command
            .args(args)
            .env("PROTON_PASS_NO_UPDATE_CHECK", "1")
            .env(
                "PROTON_PASS_AGENT_REASON",
                self.why.chars().take(WHY_MAX).collect::<String>(),
            );
        if let Some(dir) = &self.config.session_dir {
            command.env(
                "PROTON_PASS_SESSION_DIR",
                super::config::expand(dir.clone()),
            );
        }
        if let Some(provider) = &self.config.key_provider {
            command.env("PROTON_PASS_KEY_PROVIDER", provider);
        }
        command
    }

    /// One call, with one new login when the old one is over. An entry or a
    /// field that is not there is for the caller to see.
    fn ask(&self, args: &[&str], input: Option<&str>) -> Result<Answer> {
        let answer = call(self.command(args), input, self.limit)?;
        if !logged_out(&answer) {
            return Ok(answer);
        }
        self.log_in()?;
        let answer = call(self.command(args), input, self.limit)?;
        match logged_out(&answer) {
            true => Err(self.login_needed()),
            false => Ok(answer),
        }
    }

    /// Like `ask`, for a call that has to work. `value` is kept out of the error.
    fn done(&self, args: &[&str], input: Option<&str>, value: Option<&Secret>) -> Result<String> {
        let answer = self.ask(args, input)?;
        if !answer.status.success() {
            return Err(self.failed(&answer, value));
        }
        String::from_utf8(answer.stdout)
            .map_err(|_| Fail::Other("the password manager did not answer in UTF-8".into()))
    }

    fn failed(&self, answer: &Answer, value: Option<&Secret>) -> Fail {
        let text = String::from_utf8_lossy(&answer.stderr);
        if text.contains("Error sending request") {
            return Fail::NoAnswer("it cannot be reached".into());
        }
        if text.contains("Could not find vault") {
            let vault = &self.vault;
            return Fail::Setup(format!("this login sees no vault \"{vault}\""));
        }
        Fail::Other(said(answer, value))
    }

    fn log_in(&self) -> Result<()> {
        let Some(file) = &self.config.token_file else {
            return Err(self.login_needed());
        };
        let file = super::config::expand(file.clone());
        // Not its name: somebody may have put the token itself there.
        let token = std::fs::read_to_string(&file).map_err(|e| {
            Fail::Setup(format!(
                "the file that `token_file` names cannot be read: {e}"
            ))
        })?;
        let log_in = || {
            let mut command = self.command(&["login"]);
            command.env("PROTON_PASS_PERSONAL_ACCESS_TOKEN", token.trim());
            call(command, None, self.limit)
        };
        let first = log_in()?;
        if first.status.success() {
            return Ok(());
        }
        if let no_answer @ Fail::NoAnswer(_) = self.failed(&first, None) {
            return Err(no_answer);
        }
        // What is left of a login that is over can be in the way of a new one.
        call(self.command(&["logout", "--force"]), None, self.limit)?;
        match log_in()?.status.success() {
            true => Ok(()),
            false => Err(self.login_needed()),
        }
    }

    fn login_needed(&self) -> Fail {
        if let Some(own) = &self.config.login {
            return Fail::LoggedOut(format!("A person has to run `{own}` on this machine."));
        }
        let mut line = String::new();
        if let Some(dir) = &self.config.session_dir {
            let dir = super::config::expand(dir.clone());
            let dir = sh_quote(&dir.to_string_lossy());
            line += &format!("PROTON_PASS_SESSION_DIR={dir} ");
        }
        if let Some(provider) = &self.config.key_provider {
            line += &format!("PROTON_PASS_KEY_PROVIDER={} ", sh_quote(provider));
        }
        line += &sh_quote(&self.program().to_string_lossy());
        Fail::LoggedOut(format!(
            "A person has to run `{line} login` on this machine, with the access token or the \
             account made for the agents and not with an own account, which would open every vault \
             to them."
        ))
    }

    fn vault_arg(&self) -> String {
        format!("--vault-name={}", self.vault)
    }

    /// One entry with everything in it, values too: for this file only.
    fn whole(&self, entry: &Entry) -> Result<Value> {
        let id = format!("--item-id={}", entry.id);
        let args = ["item", "view", &self.vault_arg(), &id, "--output=json"];
        // Not the error of the parser: it can quote what it read.
        serde_json::from_str(&self.done(&args, None, None)?).map_err(|_| unexpected())
    }

    fn add(&self, name: &str, value: &Secret) -> Result<Entry> {
        let template = json!({
            "title": name, "username": null, "email": null, "password": value.expose(),
            "totp_uri": null, "urls": [], "extra_fields": [],
        });
        let args = [
            "item",
            "create",
            "login",
            "--from-template=-",
            &self.vault_arg(),
        ];
        let id = self.done(&args, Some(&template.to_string()), Some(value))?;
        Ok(Entry {
            name: name.to_owned(),
            id: id.trim().to_owned(),
        })
    }

    /// The entries in use, and whether each is in a folder.
    fn list(&self) -> Result<Vec<(Entry, bool)>> {
        // The list for people, not `--output=json`: versions before 2.8 put every
        // value into that one.
        let args = [
            "item",
            "list",
            &self.vault_arg(),
            "--filter-state=active",
            "--output=human",
        ];
        let list = format!("\n{}", self.done(&args, None, None)?);
        // Not line by line: a title may have a line end in it.
        let items = list.split("\n- [").skip(1);
        items.map(|i| listed(i).ok_or_else(unexpected)).collect()
    }

    /// After a failure before the old entry was touched: away with the new one.
    /// It is found by its name, since its id may never have arrived.
    fn undo(&self, old: &Entry, fail: Fail) -> Fail {
        let others = self.entries().and_then(|all| {
            let new = |e: &&Entry| e.name == old.name && e.id != old.id;
            all.iter().filter(new).try_for_each(|e| self.trash(e))
        });
        match others {
            Ok(()) => fail,
            Err(_) => two_entries(fail, &old.name, "The old key was not touched"),
        }
    }

    fn trash(&self, entry: &Entry) -> Result<()> {
        let id = format!("--item-id={}", entry.id);
        self.done(&["item", "trash", &self.vault_arg(), &id], None, None)?;
        Ok(())
    }
}

impl Vault for ProtonPass {
    fn installed(&self) -> bool {
        super::config::on_path(&self.program())
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        Ok(self.list()?.into_iter().map(|(entry, _)| entry).collect())
    }

    fn fields(&self, entry: &Entry) -> Result<Vec<String>> {
        Ok(field_names(&self.whole(entry)?["item"]["content"]))
    }

    fn read(&self, entry: &Entry, field: &str) -> Result<Option<Secret>> {
        let (id, field) = (
            format!("--item-id={}", entry.id),
            format!("--field={field}"),
        );
        let answer = self.ask(&["item", "view", &self.vault_arg(), &id, &field], None)?;
        if !answer.status.success() {
            return match String::from_utf8_lossy(&answer.stderr).contains("Field does not exist") {
                true => Ok(None),
                false => Err(self.failed(&answer, None)),
            };
        }
        // It prints the value and one line end.
        let value = String::from_utf8(answer.stdout).map_err(|_| unexpected())?;
        let value = value.strip_suffix('\n').ok_or_else(unexpected)?;
        Ok(Some(Secret::new(value.to_owned())))
    }

    fn create(&self, name: &str, value: &Secret) -> Result<()> {
        self.add(name, value).map(|_| ())
    }

    fn replace(&self, entry: &Entry, value: &Secret) -> Result<()> {
        let whole = self.whole(entry)?;
        let mut more = field_names(&whole["item"]["content"]);
        more.retain(|f| f != MAIN_FIELD);
        if whole["attachments"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            more.push("attachments".into());
        }
        if self
            .list()?
            .iter()
            .any(|(e, folder)| *folder && e.id == entry.id)
        {
            more.push("its place in a folder".into());
        }
        if !more.is_empty() {
            return Err(Fail::Other(format!(
                "\"{}\" holds more than its {MAIN_FIELD} ({}), and replacing it from here would \
                 lose that. Nothing was changed; a person can change it in the password manager.",
                entry.name,
                more.join(", ")
            )));
        }
        let saved = self.add(&entry.name, value).and_then(|new| {
            match self.read(&new, MAIN_FIELD)?.as_ref() == Some(value) {
                true => Ok(()),
                false => Err(Fail::Other(format!(
                    "the new value of \"{}\" did not read back the same; the old one is still \
                     there.",
                    entry.name
                ))),
            }
        });
        saved.map_err(|fail| self.undo(entry, fail))?;
        // From here on the new one is the good one, so it stays whatever happens.
        self.trash(entry)
            .map_err(|fail| two_entries(fail, &entry.name, "The new key is saved"))
    }
}

/// A failure that may have left the old entry and the new one side by side.
fn two_entries(fail: Fail, name: &str, known: &str) -> Fail {
    Fail::Unsure(
        Box::new(fail),
        format!(
            "{known}, but there may be two entries \"{name}\" now, and then neither can be used. \
             Do not just try again: look with `kb secret ls`, and if the name is there twice, a \
             person has to remove one in the password manager."
        ),
    )
}

fn unexpected() -> Fail {
    Fail::Other("the password manager answered in a way kb does not know".into())
}

fn logged_out(answer: &Answer) -> bool {
    let text = String::from_utf8_lossy(&answer.stderr);
    !answer.status.success() && LOGGED_OUT.iter().any(|l| text.contains(l))
}

/// What it said about its failure, as one short line: from `Error:` on, without
/// its log lines, and through the filter.
fn said(answer: &Answer, value: Option<&Secret>) -> String {
    let text = String::from_utf8_lossy(&answer.stderr);
    let text = text.find("Error: ").map_or("", |at| &text[at..]);
    let text = Filter::new(value.map(Secret::expose)).text(text);
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(300).collect();
    match line.is_empty() {
        true => format!("the password manager failed ({})", answer.status),
        false => format!("the password manager said: {line}"),
    }
}

/// `ID]: TITLE[ [folder: NAME]] (state=Active[, last_used=…])`, what follows
/// `- [` in the list; and whether there is a folder.
fn listed(item: &str) -> Option<(Entry, bool)> {
    let (id, rest) = item.split_once("]: ")?;
    let (title, _) = rest.rsplit_once(" (state=")?;
    let (title, folder) = match title.rsplit_once(" [folder: ") {
        Some((title, folder)) if folder.ends_with(']') => (title, true),
        _ => (title, false),
    };
    let entry = Entry {
        name: title.to_owned(),
        id: id.to_owned(),
    };
    Some((entry, folder))
}

/// The names `--field` takes, from the JSON of an entry: what holds a text, the
/// fields a person added, and those in sections as `Section.field`.
fn field_names(content: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if content["note"].as_str().is_some_and(|n| !n.is_empty()) {
        names.push("note".to_owned());
    }
    // {"Login": {…}}: the kind of the entry, then what it holds.
    let kind = content["content"]
        .as_object()
        .and_then(|c| c.values().next());
    for (key, value) in kind.and_then(Value::as_object).into_iter().flatten() {
        match value {
            Value::String(text) if !text.is_empty() => names.push(key.clone()),
            Value::Array(list) => {
                let before = names.len();
                for part in list {
                    names.extend(part["name"].as_str().map(str::to_owned));
                    let section = part["section_name"].as_str().unwrap_or_default();
                    let fields = part["section_fields"].as_array().into_iter().flatten();
                    let fields = fields.filter_map(|f| f["name"].as_str());
                    names.extend(fields.map(|f| format!("{section}.{f}")));
                }
                if names.len() == before && !list.is_empty() {
                    names.push(key.clone());
                }
            }
            _ => {}
        }
    }
    let added = content["extra_fields"].as_array().into_iter().flatten();
    names.extend(added.filter_map(|f| f["name"].as_str().map(str::to_owned)));
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_of_the_list_gives_name_and_id() {
        for (item, name, in_folder) in [
            ("-a_b==]: shop test (state=Active)\n", "shop test", false),
            (
                "-a_b==]: a]: b (c) (state=Active, last_used=2027-01-01T10:00:00)",
                "a]: b (c)",
                false,
            ),
            ("-a_b==]: two\nlines (state=Active)", "two\nlines", false),
            ("-a_b==]: shop [folder: Work] (state=Active)", "shop", true),
        ] {
            let (entry, folder) = listed(item).unwrap();
            assert_eq!((entry.name.as_str(), entry.id.as_str()), (name, "-a_b=="));
            assert_eq!(folder, in_folder);
        }
        assert_eq!(listed("x] something else"), None);
    }

    #[test]
    fn the_line_for_a_new_login_is_the_one_of_this_configuration() {
        let of = |login: Option<&str>| {
            let proton = ProtonPass {
                config: Config {
                    command: Some("/opt/pass-cli".into()),
                    session_dir: Some("/var/for agents".into()),
                    key_provider: Some("fs".into()),
                    token_file: None,
                    login: login.map(str::to_owned),
                },
                vault: "Agents".into(),
                limit: Duration::from_secs(1),
                why: String::new(),
            };
            match proton.login_needed() {
                Fail::LoggedOut(how) => how,
                other => panic!("{other:?}"),
            }
        };
        let how = of(None);
        let line = "`PROTON_PASS_SESSION_DIR='/var/for agents' PROTON_PASS_KEY_PROVIDER=fs \
                    /opt/pass-cli login`";
        assert!(how.contains(line), "{how}");
        assert!(how.contains("not with an own account"), "{how}");
        assert!(of(Some("sh login.sh")).contains("run `sh login.sh` on"));
    }

    #[test]
    fn field_names_are_those_that_hold_something() {
        let login = json!({
            "title": "t", "note": "", "extra_fields": [{"name": "region", "content": {"Text": "x"}}],
            "content": {"Login": {"email": "", "username": "u", "password": "p",
                "urls": ["https://x"], "totp_uri": "", "passkeys": []}},
        });
        assert_eq!(
            field_names(&login),
            ["password", "region", "urls", "username"]
        );
        let custom = json!({
            "title": "t", "note": "n", "extra_fields": [],
            "content": {"Custom": {"sections": [{"section_name": "Keys",
                "section_fields": [{"name": "public"}, {"name": "secret"}]}]}},
        });
        assert_eq!(field_names(&custom), ["Keys.public", "Keys.secret", "note"]);
    }
}
