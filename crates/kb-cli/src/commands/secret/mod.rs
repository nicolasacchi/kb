//! `kb secret`: an agent says the name of a key, and the value reaches one
//! program without passing through the conversation.
//!
//! It protects from accidents. It is no wall against an agent that was talked
//! into sending a key away (docs/secrets.md). On this machine only: no daemon,
//! no route, no event, no log. Nothing here prints a value, and no flag does.
//!
//! Only the file of a provider knows its password manager; see [`vault`].

mod config;
mod exec;
mod filter;
mod proton_pass;
#[cfg(test)]
mod tests;
mod vault;

use config::Config;
use filter::Filter;
use std::io::{IsTerminal, Read};
use unicode_normalization::UnicodeNormalization;
use vault::{Entry, Fail, Result, Secret, Vault, MAIN_FIELD};

#[derive(Debug, clap::Subcommand)]
pub enum SecretCmd {
    /// Run a program with keys in its environment. Only that program gets them;
    /// what it prints is filtered, and its exit code is the one you see.
    Run {
        /// ENV=NAME or ENV=NAME/FIELD: the variable, and the entry it comes from.
        #[arg(required = true, value_name = "ENV=NAME[/FIELD]")]
        keys: Vec<String>,
        /// The program and its arguments, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Make a strong random key and save it. Prints only that it is saved.
    New {
        name: String,
        /// Put it in the place of the key that is there.
        #[arg(long)]
        replace: bool,
    },
    /// Save a key that comes on stdin. Prints only that it is saved.
    Save {
        name: String,
        /// Put it in the place of the key that is there.
        #[arg(long)]
        replace: bool,
    },
    /// The names of the entries and of their fields. No values.
    Ls {
        /// One line for an agent at the start of a session; nothing when there
        /// is no password manager here.
        #[arg(long, hide = true)]
        hint: bool,
    },
}

/// The longest key that is saved; one variable of an environment holds 128 KiB.
const MAX_BYTES: u64 = 100 * 1024;

pub fn run(cmd: SecretCmd) -> anyhow::Result<()> {
    exec::no_traces();
    let done = match cmd {
        SecretCmd::Run { keys, command } => run_with(&keys, &command),
        SecretCmd::New { name, replace } => random().and_then(|v| save(&name, v, replace)),
        SecretCmd::Save { name, replace } => from_stdin().and_then(|v| save(&name, v, replace)),
        SecretCmd::Ls { hint: true } => {
            hint();
            Ok(())
        }
        SecretCmd::Ls { hint: false } => ls(),
    };
    if let Err(fail) = done {
        let (code, text) = explain(&fail);
        eprintln!("kb secret: {}", one_line(&text));
        std::process::exit(code);
    }
    Ok(())
}

/// The exit code and the sentence. None of the codes is one that programs or
/// shells give a meaning to, except 125: "the wrapper failed", as in `env`.
fn explain(fail: &Fail) -> (i32, String) {
    const NOT_IN_CHAT: &str = "Do not ask for the key in the chat.";
    match fail {
        Fail::Setup(why) => (
            115,
            format!("the password manager is not set up here: {why}. {NOT_IN_CHAT}"),
        ),
        Fail::LoggedOut(how) => (
            116,
            format!("the login to the password manager is over. {how} Then try again. {NOT_IN_CHAT}"),
        ),
        Fail::NoAnswer(why) => (
            117,
            format!("the password manager does not answer: {why}. Try again later. {NOT_IN_CHAT}"),
        ),
        Fail::NotFound(what) => (118, format!("{what} {NOT_IN_CHAT}")),
        Fail::Exists(name) => (
            119,
            format!("\"{name}\" is there already and was not changed; --replace puts the new key in its place."),
        ),
        Fail::Unsure(cause, now) => match &**cause {
            // Not "try again later": that is for when nothing was changed.
            Fail::NoAnswer(why) => (
                117,
                format!("the password manager stopped answering: {why}. {now} {NOT_IN_CHAT}"),
            ),
            Fail::LoggedOut(how) => (
                116,
                format!("the login to the password manager is over. {now} {how} {NOT_IN_CHAT}"),
            ),
            other => {
                let (code, why) = explain(other);
                (code, format!("{}. {now}", why.trim_end_matches('.')))
            }
        },
        Fail::Other(why) => (125, why.clone()),
    }
}

/// Names and messages come from outside: no control characters in a terminal.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `ENV=NAME[/FIELD]`, taken apart.
#[derive(Debug, PartialEq, Eq)]
struct Key<'a> {
    env: &'a str,
    name: &'a str,
    field: &'a str,
}

fn key(text: &str) -> Option<Key<'_>> {
    let (env, rest) = text.split_once('=')?;
    let (name, field) = rest.rsplit_once('/').unwrap_or((rest, MAIN_FIELD));
    let starts = env.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    let goes_on = env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (starts && goes_on && !name.is_empty() && !field.is_empty()).then_some(Key { env, name, field })
}

fn run_with(keys: &[String], command: &[String]) -> Result<()> {
    let keys = keys
        .iter()
        // The text is not repeated: somebody may have put the key itself there.
        .map(|k| key(k).ok_or("a key is given as ENV=NAME or ENV=NAME/FIELD"))
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap_or_else(|why| {
            eprintln!("kb secret: {why}");
            std::process::exit(2)
        });
    let (config, _) = Config::load()?;
    let program = command[0].rsplit('/').next().unwrap_or_default();
    let names: Vec<&str> = keys.iter().map(|k| k.name).collect();
    let why = format!(
        "kb secret run: {} for the program {program}",
        names.join(", ")
    );
    let env = values(&*config.open(why)?, &config.vault, &keys)?;
    let filter = Filter::new(env.iter().map(|(_, value)| value.expose()));
    match exec::run(command, &env, &filter) {
        Ok(status) => exec::end_like(status),
        Err(e) => {
            eprintln!("kb secret: {program}: {e}");
            let found = e.kind() != std::io::ErrorKind::NotFound;
            std::process::exit(if found { 126 } else { 127 })
        }
    }
}

fn values(vault: &dyn Vault, vault_name: &str, keys: &[Key]) -> Result<Vec<(String, Secret)>> {
    let entries = vault.entries()?;
    let mut values = Vec::new();
    for Key { env, name, field } in keys {
        let entry = find(&entries, name)?.ok_or_else(|| {
            Fail::NotFound(format!(
                "there is no entry \"{name}\" in the vault \"{vault_name}\". Ask the person to \
                 create it there with exactly this name and the key as its {MAIN_FIELD}, and to say \
                 when it is done."
            ))
        })?;
        let value = vault.read(entry, field)?;
        let Some(value) = value.filter(|v| !v.expose().is_empty()) else {
            let fields = vault.fields(entry)?.join(", ");
            return Err(Fail::NotFound(format!(
                "\"{name}\" has nothing in a field \"{field}\"; it has: {fields}."
            )));
        };
        if value.expose().contains('\0') {
            return Err(Fail::Other(format!(
                "\"{name}\" holds a zero byte, which no environment can carry."
            )));
        }
        values.push((env.to_string(), value));
    }
    Ok(values)
}

/// The one entry with this name. An accent can be stored in two ways that look
/// the same; they are the same name here.
fn find<'a>(entries: &'a [Entry], name: &str) -> Result<Option<&'a Entry>> {
    let mut found = entries.iter().filter(|e| e.name.nfc().eq(name.nfc()));
    match (found.next(), found.next()) {
        (_, Some(_)) => Err(Fail::NotFound(format!(
            "there is more than one entry \"{name}\", and kb does not guess; a person has to \
             rename or remove one."
        ))),
        (one, None) => Ok(one),
    }
}

/// 40 letters and digits: 238 bits, and nothing a shell, a URL or a form of a
/// web site would stumble over.
fn random() -> Result<Secret> {
    const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut value = String::new();
    while value.len() < 40 {
        let mut bytes = [0u8; 64];
        getrandom::fill(&mut bytes)
            .map_err(|e| Fail::Other(format!("no random numbers from the system: {e}")))?;
        // 248 = 4 * 62: every character is as likely as the others.
        let fair = bytes.iter().filter(|b| **b < 248);
        value.extend(fair.map(|b| char::from(ALPHABET[usize::from(*b) % 62])));
    }
    value.truncate(40);
    Ok(Secret::new(value))
}

fn from_stdin() -> Result<Secret> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(Fail::Other(
            "the key comes on stdin, from a file or another program; typed here it would be seen."
                .into(),
        ));
    }
    let mut value = String::new();
    let read = stdin.lock().take(MAX_BYTES + 1).read_to_string(&mut value);
    if read.is_err() || value.contains('\0') {
        return Err(Fail::Other("what came on stdin is not a text.".into()));
    }
    if value.len() as u64 > MAX_BYTES {
        return Err(Fail::Other(
            "what came on stdin is longer than 100 KiB.".into(),
        ));
    }
    // The line end of `echo` is not part of a key; the last one of a file with
    // several lines is.
    let end = value.trim_end_matches(['\r', '\n']).len();
    if !value[..end].contains('\n') {
        value.truncate(end);
    }
    match value.trim().is_empty() {
        true => Err(Fail::Other(
            "nothing came on stdin; nothing was saved.".into(),
        )),
        false => Ok(Secret::new(value)),
    }
}

fn save(name: &str, value: Secret, replace: bool) -> Result<()> {
    let (config, _) = Config::load()?;
    let vault = config.open(format!("kb secret: save \"{name}\""))?;
    if replace {
        // Half of it would leave two entries; each call has its time limit.
        exec::finish_what_is_begun();
    }
    store(&*vault, name, &value, replace)?;
    println!("Saved: {}", one_line(name));
    Ok(())
}

fn store(vault: &dyn Vault, name: &str, value: &Secret, replace: bool) -> Result<()> {
    let bad = name.trim() != name || name.is_empty() || name.contains('/');
    if bad || name.chars().any(char::is_control) {
        return Err(Fail::Other(
            "a name is one line without a slash, and without a space at its ends.".into(),
        ));
    }
    match find(&vault.entries()?, name)? {
        Some(_) if !replace => return Err(Fail::Exists(name.to_owned())),
        Some(entry) => vault.replace(entry, value)?,
        None => vault.create(name, value).map_err(|e| unsure(e, name))?,
    }
    let read_back = || match find(&vault.entries()?, name)? {
        Some(entry) => vault.read(entry, MAIN_FIELD),
        None => Ok(None),
    };
    let back = read_back().map_err(|e| unsure(e, name))?;
    match back.as_ref() == Some(value) {
        true => Ok(()),
        false => Err(Fail::Other(format!(
            "\"{name}\" was saved and did not read back the same. Do not use it; a person has to \
             look at it in the password manager."
        ))),
    }
}

/// For a failure after the value was sent: it may be there all the same.
fn unsure(fail: Fail, name: &str) -> Fail {
    match fail {
        Fail::NoAnswer(_) | Fail::LoggedOut(_) => Fail::Unsure(
            Box::new(fail),
            format!(
                "The key \"{name}\" may have been saved, but this was not checked. Once it works \
                 again, look with `kb secret ls`: if the name is there, save the key again with \
                 --replace."
            ),
        ),
        other => other,
    }
}

fn ls() -> Result<()> {
    let (config, _) = Config::load()?;
    let vault = config.open("kb secret ls: the names of the fields".into())?;
    let lines = listing(&*vault)?;
    if lines.is_empty() {
        println!("The vault \"{}\" is empty.", one_line(&config.vault));
    }
    for line in lines {
        println!("{}", one_line(&line));
    }
    Ok(())
}

/// `NAME: FIELD, FIELD`, by name.
fn listing(vault: &dyn Vault) -> Result<Vec<String>> {
    let mut entries = vault.entries()?;
    entries.sort_by_key(|e| e.name.to_lowercase());
    let mut lines = Vec::new();
    // Each entry is a call over the network; four at a time.
    for some in entries.chunks(4) {
        let fields: Vec<Result<Vec<String>>> = std::thread::scope(|scope| {
            let calls: Vec<_> = some
                .iter()
                .map(|e| scope.spawn(move || vault.fields(e)))
                .collect();
            let joined = calls
                .into_iter()
                .map(|c| c.join().expect("no panic in a call"));
            joined.collect()
        });
        for (entry, fields) in some.iter().zip(fields) {
            lines.push(format!("{}: {}", entry.name, fields?.join(", ")));
        }
    }
    Ok(lines)
}

/// The line for the start of a session (`kb-wake.sh`). Silent when nothing is
/// configured and the password manager is not there.
fn hint() {
    let found = Config::load().and_then(|(config, configured)| {
        let installed = config.open(String::new())?.installed();
        Ok((config, configured || installed))
    });
    let Ok((config, there)) = found else {
        println!(
            "Keys and passwords: `kb secret` is set up with a mistake. `kb secret ls` says where; \
             tell the person."
        );
        return;
    };
    if there {
        println!("{}", one_line(&hint_text(&config.vault)));
    }
}

fn hint_text(vault: &str) -> String {
    format!(
        "Keys and passwords: `kb secret run ENV=NAME -- COMMAND` gives one to that program, and \
         you never see it; `kb secret ls` lists the names, `kb secret new NAME` makes one. If a \
         key is missing, ask the person to create an entry with this name in the vault \
         \"{vault}\" and to say when it is done, never to paste it here."
    )
}
