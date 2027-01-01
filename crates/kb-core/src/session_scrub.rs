//! `kb-core::session_scrub` — deterministic, LLM-free redaction of a session
//! transcript before it leaves the account (Session Portability, SP2).
//!
//! A raw session transcript is the whole conversation: tool-output dumps,
//! pasted keys, env vars, absolute `$HOME` paths. Exporting one to ANOTHER
//! account is deliberate data egress, so `kb sessions export --scrub` runs this
//! pass first. It is **configurable + composable** ([`ScrubOptions`]): three
//! independent layers you opt into per export —
//!
//!   - `secrets` — high-precision known token shapes (`sk-…`, `ghp_…`, AWS,
//!     Slack, Google, GitLab, npm, Stripe, …, JWT, PEM private keys,
//!     `Bearer …`), labeled key/value secrets (`"api_key": "…"`,
//!     `password=…`, `aws_secret_access_key = …`, a quoted password with
//!     punctuation in it), `Basic` and `Cookie` headers, `.netrc` logins, the
//!     password of a `scheme://user:password@host` URL, and secret-named env
//!     vars. The safe floor — near-zero false positives. A kb daemon token is
//!     64 bare hex characters, the shape of any SHA-256, so it is only
//!     redacted behind a label, a `Bearer` or an env name.
//!     Passwords as people write them (LEAKS): `la password è …`,
//!     `the password is …`, a short or punctuated `password: …`, `chiave: …`,
//!     `--password …`, `curl -u user:…` and `?key=…` in a URL. A word after
//!     `is` or `:` is mostly no password, so only a value that looks like one
//!     is taken: a digit among letters, a symbol inside, or six digits. A
//!     password that is a plain word (`the password is swordfish`) is a known,
//!     accepted miss, and so is one with letters outside ASCII or a bracket.
//!     Escaped-whitespace coverage (v0.48 SCR): in a JSONL capture a newline
//!     inside a string is the two characters backslash + `n`, so the labeled /
//!     bearer / env rules treat `\n`, `\r`, `\t` (and the double-escaped form
//!     of JSON-in-JSON) as whitespace between label, separator and value
//!     (`password:\n  hunter2-x`, `Bearer\n<token>`, `export TOKEN=\<nl> value`),
//!     and a label may be wrapped in escaped quotes (`\"client_secret\":`).
//!     The newline-tolerant labeled/bearer forms only redact a value that
//!     looks like a credential (contains a digit, `+` or `=`), so code such as
//!     `password:\n  SecretString` is left alone; a purely alphabetic
//!     passphrase on the line after its label is a known, accepted miss.
//!     PEM private keys with REAL newlines (non-JSON text lanes: commit
//!     bodies, slate posts, the `first_secret_token_kind` lint) are redacted
//!     up to an ASCII body bound of [`PEM_BODY_MAX`] bytes. Captures written
//!     before this coverage existed can be re-scrubbed with
//!     `kb sessions rescrub` (dry run) then `--apply`.
//!   - `paths` — anonymise `/home/<user>` and `/Users/<user>` usernames
//!     (rewrites historical paths; `claude -r` uses the *current* cwd, so this
//!     is cosmetic for resume).
//!   - `entropy` — a Shannon-entropy sweep for long unlabeled random-looking
//!     blobs. Catches more, but can over-redact real base64/hashes; opt-in.
//!
//! Everything is regex/entropy only (no model, no RNG) so the same input always
//! yields the same output + [`ScrubReport`]. It rewrites secret SUBSTRINGS in
//! place (the redaction markers are ASCII + never contain `"`), so the JSONL
//! line structure stays valid and `claude -r` still parses each record.

use regex::{Captures, Regex};
use std::collections::BTreeMap;
use std::sync::{LazyLock, OnceLock};

/// Which redaction layers to apply. All-off is a no-op.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScrubOptions {
    /// Known token shapes + labeled secrets + secret-named env vars.
    pub secrets: bool,
    /// `/home/<user>` and `/Users/<user>` username anonymisation.
    pub paths: bool,
    /// High-entropy sweep for long unlabeled blobs.
    pub entropy: bool,
}

impl ScrubOptions {
    /// The safe floor: secrets only.
    pub fn secrets_only() -> Self {
        Self {
            secrets: true,
            paths: false,
            entropy: false,
        }
    }
    /// True when at least one layer is on (i.e. scrubbing was requested).
    pub fn any(&self) -> bool {
        self.secrets || self.paths || self.entropy
    }
}

/// What a scrub pass removed — a total plus per-kind counts, for the preview +
/// the manifest's `redactions_applied`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScrubReport {
    pub total: u32,
    pub by_kind: BTreeMap<String, u32>,
}

impl ScrubReport {
    fn bump(&mut self, kind: &str, n: u32) {
        if n == 0 {
            return;
        }
        self.total += n;
        *self.by_kind.entry(kind.to_string()).or_default() += n;
    }
}

/// Entropy (bits/char) above which the opt-in `entropy` layer redacts a long
/// candidate run. Chosen so pure-hex (≤4.0 — git SHAs, md5/sha hex) is spared
/// but high-alphabet random base64/secret material (~5–6) is caught.
const ENTROPY_THRESHOLD: f64 = 4.2;
/// Minimum length for an entropy candidate (short strings can't be confidently
/// classified + are rarely secrets on their own).
const ENTROPY_MIN_LEN: usize = 32;

/// Redact a raw JSONL transcript per `opts`. Returns the redacted text + a
/// report. Deterministic; a no-op (clone + empty report) when no layer is on.
pub fn scrub_transcript(jsonl: &str, opts: &ScrubOptions) -> (String, ScrubReport) {
    let mut report = ScrubReport::default();
    // Secrets-only fast path: the layers are applied SEQUENTIALLY, so when no
    // rule matches the ORIGINAL text, rule 1 is a no-op, rule 2 sees the same
    // text, and so on — the output is the input, byte for byte. One
    // multi-pattern scan then replaces ~12 per-rule scans + copies on the
    // (overwhelmingly common) clean chunk.
    if opts.secrets && !opts.paths && !opts.entropy && !secrets_prefilter().is_match(jsonl) {
        return (jsonl.to_string(), report);
    }
    let mut text = jsonl.to_string();
    if opts.secrets {
        apply_token_rules(&mut text, &mut report);
        apply_group_rules(&mut text, labeled_rules(), &mut report);
    }
    if opts.paths {
        apply_group_rules(&mut text, path_rules(), &mut report);
    }
    if opts.entropy {
        apply_entropy(&mut text, &mut report);
    }
    (text, report)
}

// --- rules -------------------------------------------------------------------

/// A rule whose ENTIRE match is a secret → replaced with `[redacted:kind]`.
struct TokenRule {
    kind: &'static str,
    re: Regex,
}

/// A rule with two groups `(keep)(secret)` — group 2 is swapped for `mask`
/// and everything around it is preserved (so the label/prefix stays legible),
/// including text the pattern needs AFTER the secret, such as a closing quote.
struct GroupRule {
    kind: &'static str,
    re: Regex,
    mask: &'static str,
    /// Optional veto on the secret group (group 2): `false` leaves the match
    /// untouched and uncounted. The newline-tolerant rules use it to keep
    /// false positives low.
    accept: Option<fn(&str) -> bool>,
}

/// Longest ASCII body (bytes) a multi-line PEM private key may have between
/// its BEGIN and END markers. Bounds the match and the stream's hold window;
/// an RSA-8192 key is ~6.5 KB.
pub const PEM_BODY_MAX: usize = 8192;
/// Stream hold window: body bound + two bounded markers + slack.
const PEM_HOLD_WINDOW: usize = PEM_BODY_MAX + 160;

/// Whitespace between label / separator / value in a JSONL capture: real
/// whitespace, or an escaped `\n` `\r` `\t` (one or two backslashes).
const ESC_WS: &str = r"(?:[ \t\r\n]|\\{1,2}[nrt])";

/// A newline-tolerant labeled/bearer value must look like a credential: a
/// digit, `+` or `=`. (`/` alone is deliberately not enough: file paths after
/// a `secret:` label are common and are not credentials.)
fn looks_like_credential(v: &str) -> bool {
    v.bytes()
        .any(|b| b.is_ascii_digit() || matches!(b, b'+' | b'='))
}

/// `v` starts as the base64 of a `user:password` pair, what a `Basic` header
/// and a docker `"auth"` field hold. Decoding tells it apart from a word:
/// `Basic authentication` never decodes to something with a colon in it.
fn is_basic_pair(v: &str) -> bool {
    use base64::Engine as _;
    let v = v.trim_end_matches('=');
    // Whole four-character groups only, so a value cut short still decodes.
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(&v[..v.len() - v.len() % 4])
        .is_ok_and(|raw| raw.contains(&b':'))
}

/// A quoted labeled value: credential-looking, or the rest of a value whose
/// start the same-line rule already redacted (`"[redacted:labeled-secret]!x"`).
fn is_quoted_credential(v: &str) -> bool {
    v.starts_with("[redacted:labeled-secret]") || (looks_like_credential(v) && !is_placeholder(v))
}

/// `$NAME`, or an HTML-escaped `<name>`: a place for a secret, not one.
fn is_placeholder(v: &str) -> bool {
    v.starts_with("&lt;")
        || v.strip_prefix('$').is_some_and(|n| {
            !n.is_empty()
                && n.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// Text that stands where a password can stand and is none: a variable, a call,
/// a path, a URL (it has a rule of its own), a date, a line number, `8-digit`,
/// or the name of a type or an algorithm.
fn is_no_password(v: &str) -> bool {
    const NAMES: [&str; 20] = [
        "argon2", "argon2i", "argon2id", "base32", "base58", "base64", "float32", "float64",
        "int128", "md5sum", "pbkdf2", "sha224", "sha256", "sha384", "sha512", "uint16", "uint32",
        "uint64", "utf-16", "utf-32",
    ];
    let name = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let digits = v.bytes().take_while(u8::is_ascii_digit).count();
    let after_digits = &v.as_bytes()[digits..];
    is_placeholder(v)
        || v.contains(['(', '['])
        || v.contains("://")
        || v.starts_with('%')
        || v.strip_prefix('$').is_some_and(|n| n.bytes().all(name))
        // `config.db1.pass`, `/run/secrets/db1`
        || (v.contains('/') && v.bytes().all(|b| name(b) || b"./-~".contains(&b)))
        || (v.contains('.') && v.bytes().all(|b| name(b) || b == b'.')
            && v.split('.').all(|part| !part.starts_with(|c: char| c.is_ascii_digit())))
        // `2026-12-30`, `10.0.0.1:80`; `12:let`; `8-digit`
        || (v.bytes().any(|b| b"-.:/".contains(&b))
            && v.bytes().all(|b| b.is_ascii_digit() || b"-.:/".contains(&b)))
        || (digits > 0 && after_digits.first() == Some(&b':'))
        || (matches!(digits, 1..=3)
            && after_digits.first() == Some(&b'-')
            && after_digits[1..].iter().all(u8::is_ascii_lowercase))
        // `v0.62.1`
        || v.strip_prefix(['v', 'V']).is_some_and(|n| {
            n.contains('.') && n.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        })
        || NAMES.iter().any(|n| v.eq_ignore_ascii_case(n))
        // `AES-256`, `sha256-hashed`
        || v.split_once('-').is_some_and(|(first, rest)| {
            (rest.bytes().all(|b| b.is_ascii_digit())
                && ["aes", "rsa", "sha"].iter().any(|n| first.eq_ignore_ascii_case(n)))
                || (rest.bytes().all(|b| b.is_ascii_lowercase())
                    && NAMES.iter().any(|n| first.eq_ignore_ascii_case(n)))
        })
}

/// The value after `the password is` or `password:`. A value that starts with a
/// marker is the rest of a password whose start an earlier rule took.
fn is_password_like(v: &str) -> bool {
    if v.starts_with("[redacted:labeled-secret]") {
        return true;
    }
    if v.len() < 6 || is_no_password(v) {
        return false;
    }
    let digit = v.bytes().any(|b| b.is_ascii_digit());
    let letter = v.bytes().any(|b| b.is_ascii_alphabetic());
    // `wrong!` ends with a symbol, `#required` begins with one, and a mail
    // address has an `@` and a dot.
    let mail = v.contains('@') && v.contains('.');
    let symbol_inside = !mail
        && v.as_bytes().windows(3).any(|w| {
            b"!@#$%^".contains(&w[1])
                && w[0].is_ascii_alphanumeric()
                && w[2].is_ascii_alphanumeric()
        });
    (digit && letter) || symbol_inside || v.bytes().all(|b| b.is_ascii_digit())
}

/// The value of `--password=`: any word, but for the ones that say where the
/// password comes from or that there is none.
fn is_password_option(v: &str) -> bool {
    const WORDS: [&str; 9] = [
        "true", "false", "none", "null", "stdin", "prompt", "auto", "empty", "required",
    ];
    v.len() >= 4
        && !is_no_password(v)
        && !v.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        && !WORDS.iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// A generated key: an unbroken run of eight or more letters and digits with a
/// letter after a digit. `kubernetes2026`, `sort_key_2` and dates are not.
fn is_key_like(v: &str) -> bool {
    !is_no_password(v)
        && v.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| {
            let digits = run.bytes().filter(u8::is_ascii_digit).count();
            let letter_after_digit = run
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .contains(|c: char| c.is_ascii_alphabetic());
            run.len() >= 8 && digits >= 2 && letter_after_digit
        })
}

fn token_rules() -> &'static [TokenRule] {
    static RULES: OnceLock<Vec<TokenRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mk = |kind, pat: &str| TokenRule {
            kind,
            re: Regex::new(pat).expect("valid token regex"),
        };
        // Order: widest/most-specific first so a broad rule can't shadow a
        // precise one. PEM spans (on one physical line, `\n` escaped) first.
        vec![
            mk(
                "private-key",
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----",
            ),
            // The same span across REAL newlines (non-JSON text lanes): ASCII
            // body only (never `"` or `\`, so a match can never swallow JSONL
            // record structure across lines), length-bounded, non-greedy up
            // to the END marker.
            mk(
                "private-key",
                r"-----BEGIN [A-Z ]{0,32}PRIVATE KEY-----[\x00-\x21\x23-\x5b\x5d-\x7f]{0,8192}?-----END [A-Z ]{0,32}PRIVATE KEY-----",
            ),
            mk("github-pat", r"github_pat_[A-Za-z0-9_]{60,}"),
            mk("github-token", r"gh[pousr]_[A-Za-z0-9]{36,}"),
            // `ASIA…` is the id of a temporary key. Could also hit a run of 20
            // capitals and digits that happens to start with those four.
            mk("aws-access-key-id", r"A(?:KIA|SIA)[0-9A-Z]{16}"),
            mk("slack-token", r"xox[baprs]-[A-Za-z0-9-]{10,}"),
            mk("google-api-key", r"AIza[0-9A-Za-z_\-]{35}"),
            mk("api-key", r"sk-[A-Za-z0-9_\-]{20,}"),
            mk("authelia-token", r"authelia_at_[A-Za-z0-9_\-.]{20,}"),
            mk(
                "jwt",
                r"eyJ[A-Za-z0-9_\-]{6,}\.[A-Za-z0-9_\-]{6,}\.[A-Za-z0-9_\-]{6,}",
            ),
            // Reader (`kbr_`) and guest (`kbg_`) link tokens: `kb reader issue`
            // / `kb guest issue` print one once, and it must never land in a
            // captured transcript. Prefix + 43 base64url characters.
            mk("kb-link-token", r"kb[rg]_[A-Za-z0-9_\-]{43}"),
            // Prefixed tokens of common services. Each prefix is the
            // service's own and the body is credential-long, so prose that
            // names a prefix (`glpat-`, `npm_config_registry`) never matches;
            // what could is an identifier with the prefix and one unbroken
            // run of that length after it.
            mk(
                "gitlab-token",
                r"gl(?:pat|dt|rt|ptt|cbt|soat)-[A-Za-z0-9_\-]{20,}",
            ),
            mk("npm-token", r"npm_[A-Za-z0-9]{36,}"),
            mk("huggingface-token", r"hf_[A-Za-z0-9]{30,}"),
            mk("stripe-key", r"(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}"),
            mk(
                "sendgrid-key",
                r"SG\.[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{40,}",
            ),
            mk("digitalocean-token", r"do[opr]_v1_[a-f0-9]{40,}"),
            mk("slack-token", r"xapp-[0-9]-[A-Za-z0-9\-]{20,}"),
            // Posting to the URL needs nothing else, so its path is the secret.
            mk(
                "slack-webhook",
                r"hooks\.slack\.com/(?:services|workflows|triggers)/[A-Za-z0-9/_\-]{20,}",
            ),
            mk("google-oauth-secret", r"GOCSPX-[A-Za-z0-9_\-]{20,}"),
            mk("google-oauth-token", r"ya29\.[A-Za-z0-9_\-]{20,}"),
        ]
    })
}

/// The kind of the first HIGH-PRECISION credential token in `s`, or `None`.
/// Built on the same `secrets` table the transcript scrub redacts with. The
/// lint predicts the dispatcher's secret gate, so it must never be LESS
/// sensitive than it: the GitHub-family bodies (classic and fine-grained PAT)
/// floor at 20 — the dispatcher's own scan floor — instead of the scrub's
/// stricter 36/60, and `sk-` has NO word-boundary requirement (the dispatcher
/// scans `sk-[A-Za-z0-9]{20,}` anywhere, so `desk-` followed by a 20-char
/// ALPHANUMERIC run is flagged by the gate and therefore here). The `sk-`
/// body class is alphanumeric only (no `_`/`-`), exactly the dispatcher's, so
/// a hyphenated slug such as `task-based-error-handling-rules` (whose `sk-`
/// is followed by short words) is NOT flagged. Short prose such as
/// `desk-shell`, or a bare prefix (a mention of `ghp_`), never matches: every
/// rule requires a credential-length body.
pub fn first_secret_token_kind(s: &str) -> Option<&'static str> {
    const OVERRIDDEN: [&str; 3] = ["github-token", "github-pat", "api-key"];
    static LINT: OnceLock<[TokenRule; 3]> = OnceLock::new();
    let lint = LINT.get_or_init(|| {
        let mk = |kind, pat: &str| TokenRule {
            kind,
            re: Regex::new(pat).expect("valid regex"),
        };
        [
            mk("github-token", r"gh[pousr]_[A-Za-z0-9]{20,}"),
            mk("github-pat", r"github_pat_[A-Za-z0-9_]{20,}"),
            mk("api-key", r"sk-[A-Za-z0-9]{20,}"),
        ]
    });
    if let Some(r) = lint.iter().find(|r| r.re.is_match(s)) {
        return Some(r.kind);
    }
    token_rules()
        .iter()
        .filter(|r| !OVERRIDDEN.contains(&r.kind))
        .find(|r| r.re.is_match(s))
        .map(|r| r.kind)
}

/// Names that say the value after them is a secret (matched ignoring case,
/// anywhere in a longer name: `db_password`, `CLIENT_SECRET`).
const SECRET_LABELS: &str = "api[_-]?key|apikey|secret|token|password|passwd|\
    access[_-]?token|refresh[_-]?token|auth[_-]?token|client[_-]?secret|private[_-]?key";

/// What may stand between a spoken label and `is` or `:`: `the password for the
/// db is`, `la password nuova del server è`.
const LABEL_OF: &str = r"(?:[ \t]+(?:new|current|nuova|attuale))?(?:[ \t]+(?:(?:for|of|to|on|di|del|dello|della|dei|per)[ \t]+|dell['’][ \t]*)[a-z0-9_.@-]+(?:[ \t]+[a-z0-9_.@-]+){0,2})?";

/// `:`, `=`, `is` or `è` (also typed `e'`, or `e` and a combining accent), with
/// Markdown marks around the label and a quote before the value. After a label
/// in quotes the value must have one too: a bare number in JSON has to stay.
const SAYS: &str = r#"(?:\\{0,3}["'][ \t]*[:=][ \t]*\\{0,3}["']|\*{0,2}(?:[ \t]*[:=]\*{0,2}[ \t]*|[ \t]+(?:is|was|è|é|e(?:['’`\x{300}]|&#39;)|era|sarà)(?:[ \t]+(?:now|ora|adesso))?(?:[ \t]*:)?[ \t]+)(?:\\{0,3}["'`«“‘]|\*{1,2})?)"#;

/// A value in running text, ASCII only: `, ; ) & |`, a quote, a space or a `<`
/// ends it, and a full stop, a colon or a `*` at its end is not part of it.
/// `(` and `[` are in it so that a call or an index can be told apart. Its
/// length has a limit: a long run with many labels in it would take very long.
const WORD_VALUE: &str =
    r"[A-Za-z0-9!@#$%^+~_](?:[A-Za-z0-9!@#$%^*+~_=?./:(\[-]{0,254}[A-Za-z0-9!@#$%^+~_=?-])?";

/// An optional quote around a label or a value, plain or behind up to three
/// backslashes (JSON inside a JSON string).
const QUOTE: &str = r#"(?:\\{0,3}["'])?"#;

fn labeled_rules() -> &'static [GroupRule] {
    static RULES: OnceLock<Vec<GroupRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mk = |kind, pat: &str, mask| GroupRule {
            kind,
            re: Regex::new(pat).expect("valid labeled regex"),
            mask,
            accept: None,
        };
        let mk_when = |kind, pat: &str, mask, accept: fn(&str) -> bool| GroupRule {
            kind,
            re: Regex::new(pat).expect("valid labeled regex"),
            mask,
            accept: Some(accept),
        };
        let mk_vetted = |kind, pat: &str, mask| mk_when(kind, pat, mask, looks_like_credential);
        let ws = ESC_WS;
        let q = r#"(?:\\{0,2}")?"#;
        vec![
            // `"api_key": "VALUE"`  /  `password=VALUE`  /  `secret: VALUE`
            mk(
                "labeled-secret",
                &format!(
                    r#"(?i)("?(?:{SECRET_LABELS})"?\s*[:=]\s*"?)([A-Za-z0-9+/=_\-\.]{{8,}})"#
                ),
                "[redacted:labeled-secret]",
            ),
            // `Authorization: Bearer TOKEN`
            mk(
                "bearer-token",
                r"(?i)(bearer\s+)([A-Za-z0-9._\-]{16,})",
                "[redacted:bearer-token]",
            ),
            // Newline-tolerant labeled secret: escaped `\n`/`\t`/`\r` count as
            // whitespace, the label may sit in escaped quotes, the value may
            // follow a (real or escaped) newline. Vetted (digit, `+` or `=`).
            // Runs after the same-line rule; its value class excludes `[`
            // (never re-matches a marker) and `{` (the stream's `\n{` cut can
            // never split a match).
            mk_vetted(
                "labeled-secret",
                &format!(
                    r#"(?i)({q}(?:{SECRET_LABELS}){q}{ws}{{0,64}}[:=]{ws}{{0,64}}{q})([A-Za-z0-9+/=_\-\.]{{8,}})"#
                ),
                "[redacted:labeled-secret]",
            ),
            mk_vetted(
                "bearer-token",
                &format!(r"(?i)(bearer{ws}{{1,64}})([A-Za-z0-9._\-]{{16,}})"),
                "[redacted:bearer-token]",
            ),
            // `AWS_SECRET_ACCESS_KEY=VALUE` — env var whose NAME implies a secret.
            // The boundary is ASCII: a Unicode `\b` is slow on text with any
            // non-ASCII byte, and would miss a name right after an `é`.
            mk(
                "env-secret",
                r"(?-u:\b)([A-Z][A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL|CREDENTIALS|APIKEY)[A-Z0-9_]*=)([^\s\x22\\]+)",
                "[masked]",
            ),
            // Shell line continuation after the `=`: `KEY=\<newline>  value`,
            // as a real newline or JSON-escaped (3+ backslashes then `n`). A
            // plain `KEY=` + newline (empty var) is NOT a continuation and
            // never matches. The value cannot start with `{` (stream cut).
            mk(
                "env-secret",
                r#"(?-u:\b)([A-Z][A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL|CREDENTIALS|APIKEY)[A-Z0-9_]*=(?:\\{3,8}n|\\[ \t]*\r?\n)(?:[ \t]|\\{1,2}t)*)([^\s\x22\\{][^\s\x22\\]*)"#,
                "[masked]",
            ),
            // The rules below run after the ones above, in this order, and
            // each keeps three properties. None can consume a line break and
            // none has `{` in a value class (the stream's `\n{` cut can never
            // split a match). None has `"` or `\` in a value class, so a
            // replacement never touches the JSON around it. And a rule whose
            // value class holds the `[` of a marker comes after every rule
            // that could unblock it, so a second pass finds nothing new.
            //
            // `aws_secret_access_key = VALUE`, `"SecretAccessKey": "VALUE"`,
            // Azure's `AccountKey=VALUE`. Vetted. Could also hit an id-like
            // constant of 16+ characters with a digit in it under a
            // `secret_key` or `access_key` label.
            mk_vetted(
                "cloud-secret-key",
                &format!(
                    r#"(?i)((?:access|account|secret)[_-]?key{QUOTE}[ \t]{{0,64}}[:=][ \t]{{0,64}}{QUOTE})([A-Za-z0-9+/=_\-]{{16,}})"#
                ),
                "[redacted:cloud-secret-key]",
            ),
            // Docker's `"auth": "BASE64"`. Only a value that decodes to a
            // `user:password` pair.
            mk_when(
                "basic-auth",
                r#"(?i)(\\{0,3}"auth\\{0,3}"[ \t]{0,64}:[ \t]{0,64}\\{0,3}")([A-Za-z0-9+/]{8,}={0,2})\\{0,3}""#,
                "[redacted:basic-auth]",
                is_basic_pair,
            ),
            // `Authorization: Basic BASE64`. Same check, so the words `Basic
            // authentication` after that header name stay.
            mk_when(
                "basic-auth",
                &format!(
                    r#"(?i)(authorization{QUOTE}[ \t]{{0,64}}[:=][ \t]{{0,64}}{QUOTE}basic[ \t]{{1,64}})([A-Za-z0-9+/]{{8,}}={{0,2}})"#
                ),
                "[redacted:basic-auth]",
                is_basic_pair,
            ),
            // `Cookie: a=1; b=2`, `Set-Cookie: a=1; Path=/`: every pair, since
            // any of them may be the session. The `;` may be gone (the env
            // rule takes it with the value of an `X_TOKEN=1;` cookie). Prose
            // after `cookie:` has no `name=` and stays; a `cookie: key=value`
            // setting does not.
            mk(
                "cookie",
                &format!(
                    r#"(?i)(cookie{QUOTE}[ \t]{{0,64}}:[ \t]{{0,64}}{QUOTE})([a-z0-9!#$%&*+.^_|~-]+=[^\s;,"'\\{{]+(?:;[ \t]*[a-z0-9!#$%&*+.^_|~-]+(?:=[^\s;,"'\\{{]*)?|[ \t]+[a-z0-9!#$%&*+.^_|~-]+=[^\s;,"'\\{{]+)*)"#
                ),
                "[redacted:cookie]",
            ),
            // `.netrc`: `machine H login U password P`, on one line or with
            // escaped line breaks. All of it is needed, so ordinary prose
            // about a login or a password never matches.
            mk(
                "netrc-credential",
                r#"((?:machine(?:[ \t]|\\{1,2}[nrt])+[^\s"\\{]+|default)(?:[ \t]|\\{1,2}[nrt])+login(?:[ \t]|\\{1,2}[nrt])+[^\s"\\{]+(?:[ \t]|\\{1,2}[nrt])+password(?:[ \t]|\\{1,2}[nrt])+)([^\s"\\{]{3,})"#,
                "[redacted:netrc-credential]",
            ),
            // `password: "P@ssw0rd!23"`: a quoted labeled value with
            // punctuation in it. The closing quote is required, the value has
            // no space and cannot start with `,` `}` `]` or `:`, so the quote
            // that ENDS a JSON string is never taken for an opening one.
            // Could also hit a quoted setting with a digit in it under one of
            // the labels (`token: "v2:colour"`).
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)((?:{SECRET_LABELS}){QUOTE}[ \t]{{0,64}}[:=][ \t]{{0,64}}\\{{0,3}}")([^\s"\\{{,}}\]:][^\s"\\{{]{{7,}})\\{{0,3}}""#
                ),
                "[redacted:labeled-secret]",
                is_quoted_credential,
            ),
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)((?:{SECRET_LABELS}){QUOTE}[ \t]{{0,64}}[:=][ \t]{{0,64}}\\{{0,3}}')([^\s"'\\{{,}}\]:][^\s"'\\{{]{{7,}})\\{{0,3}}'"#
                ),
                "[redacted:labeled-secret]",
                is_quoted_credential,
            ),
            // `la password è VALUE`, `the password for the db is VALUE`, and
            // `password: VALUE` where the first rule takes nothing or only the
            // start (`[redacted:labeled-secret]!x`). Could also hit a name with
            // a digit in it (`password: field_1`). `psw` and `pwd` are so short that
            // they turn up inside random letters: only as a word of their own.
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)((?:password|passwd|passphrase|passcode|(?-u:\b)(?:psw|pwd)|parola d['’]ordine){LABEL_OF}{SAYS})(\[redacted:labeled-secret\][!@#$%^~](?:[A-Za-z0-9!@#$%^*+~_=?./:-]{{0,254}}[A-Za-z0-9!@#$%^+~_=?-])?|{WORD_VALUE})"#
                ),
                "[redacted:labeled-secret]",
                is_password_like,
            ),
            // `chiave: VALUE`, `the api key is VALUE`. These words name other
            // things too, so only a generated key is taken.
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)((?:chiave(?:[ \t]+(?:api|segreta|privata))?|segreto|token|secret|(?:api|access|secret|private)[ _-]?key){LABEL_OF}{SAYS})({WORD_VALUE})"#
                ),
                "[redacted:labeled-secret]",
                is_key_like,
            ),
            // `--password=VALUE`, any word; `--password VALUE`, only what looks
            // like one (`--password is required`); `--token VALUE`, only a
            // generated key. The names may be longer: `--db-password`.
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)(--(?:(?:[a-z][a-z-]{{0,30}}-)?(?:password|passwd|passphrase)|pass)={QUOTE})({WORD_VALUE})"#
                ),
                "[redacted:labeled-secret]",
                is_password_option,
            ),
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)(--(?:[a-z][a-z-]{{0,30}}-)?(?:password|passwd|passphrase|pass)(?:[ \t]+|=){QUOTE})({WORD_VALUE})"#
                ),
                "[redacted:labeled-secret]",
                is_password_like,
            ),
            mk_when(
                "labeled-secret",
                &format!(
                    r#"(?i)(--(?:[a-z][a-z-]{{0,30}}-)?(?:token|secret|key)(?:[ \t]+|=){QUOTE})({WORD_VALUE})"#
                ),
                "[redacted:labeled-secret]",
                is_key_like,
            ),
            // `?key=VALUE`, `&sig=VALUE`, `&X-Amz-Signature=VALUE`.
            mk_when(
                "labeled-secret",
                r"(?i)((?:[?&]|&amp;)(?:(?:x-(?:amz|goog)-)?(?:sig|signature|credential)|auth|(?:(?:api|app|access|auth|secret|subscription)[_-]?)?key)=)([A-Za-z0-9%+/=_.~-]{16,})",
                "[redacted:labeled-secret]",
                is_key_like,
            ),
            // `scheme://user:PASSWORD@host` (the user may be empty, as in
            // `redis://:pw@h`), up to the last `@` before the path. A
            // `host:port` never matches, it has no `@` after it. Could also
            // hit the literal word `password` in a documented example URL.
            // Only the last character of the scheme is matched: a bounded run
            // before the `:` made this rule very slow. Group 1 is kept, so the
            // output is the same; a one-character scheme now matches too.
            mk_when(
                "url-credential",
                r#"([A-Za-z0-9+.\-]:(?:\\{0,2}/){2}[^\s/"'\\@:\[\]{}<>?#]*:)([^\s/"'\\{}<>?#]{3,})@"#,
                "[redacted:url-credential]",
                |v| !is_placeholder(v),
            ),
            // `curl -u user:PASSWORD`, up to the end of the command: `;`, `|`,
            // `&&` or a line end (a `\` before it goes on). `; charset=utf-8` in
            // a header and `; b=2` in a cookie are no end. Last, because the
            // rules above can take such a character out. A marker is matched
            // too, so that a second pass stops where the first one did. Could
            // also hit the literal `user:pass` of a documented example.
            mk(
                "basic-auth",
                r#"(curl(?:[^\r\n;|&\\]|;[ \t]*[a-z][a-z0-9_-]*=|&[^\r\n;|&\\]|\\{1,3}["'/]|\\{3,8}n)*?[ \t](?:-[a-zA-Z]*[uU]|--user|--proxy-user)[ \t=]*(?:\\{0,3}["'])?[^\s:"'\\{]+:)(\[redacted:[a-z-]+\]|[^\s"'\\{}\[<>$/][^\s"'\\{]{2,})"#,
                "[redacted:basic-auth]",
            ),
        ]
    })
}

fn path_rules() -> &'static [GroupRule] {
    static RULES: OnceLock<Vec<GroupRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mk = |pat: &str| GroupRule {
            kind: "home-path",
            re: Regex::new(pat).expect("valid path regex"),
            mask: "[user]",
            accept: None,
        };
        vec![
            mk(r"(/home/)([A-Za-z0-9_][A-Za-z0-9_.\-]*)"),
            mk(r"(/Users/)([A-Za-z0-9_][A-Za-z0-9_.\-]*)"),
        ]
    })
}

/// One `RegexSet` over every `secrets`-layer pattern (token + labeled rules),
/// used only as a no-match fast path by [`scrub_transcript`]. It is only as
/// fast as its slowest pattern: a Unicode `\b`, or a bounded run in front of a
/// rule, makes this one scan cost more than all the rules together.
fn secrets_prefilter() -> &'static regex::RegexSet {
    static SET: OnceLock<regex::RegexSet> = OnceLock::new();
    SET.get_or_init(|| {
        let pats: Vec<&str> = token_rules()
            .iter()
            .map(|r| r.re.as_str())
            .chain(labeled_rules().iter().map(|r| r.re.as_str()))
            .collect();
        regex::RegexSet::new(pats).expect("valid secrets prefilter set")
    })
}

fn apply_token_rules(text: &mut String, report: &mut ScrubReport) {
    for rule in token_rules() {
        let mut n = 0u32;
        let owned = match rule.re.replace_all(text.as_str(), |_: &Captures| {
            n += 1;
            format!("[redacted:{}]", rule.kind)
        }) {
            std::borrow::Cow::Owned(s) => Some(s),
            std::borrow::Cow::Borrowed(_) => None,
        };
        if let Some(s) = owned {
            *text = s;
        }
        report.bump(rule.kind, n);
    }
}

/// True when `v` is, in its entirety, a redaction marker this module writes
/// (`[masked]` or `[redacted:<kind>]`). A rule must NEVER treat a marker as a
/// secret value: doing so re-matches (and recounts) its own output on every
/// pass, so the scrub would not be idempotent (v0.49 RI: the env-secret rules'
/// non-whitespace value class swallowed `[masked]`, and `kb sessions rescrub`
/// reported and rewrote the same captures on every run).
fn is_marker(v: &str) -> bool {
    if v == "[masked]" {
        return true;
    }
    v.strip_prefix("[redacted:")
        .and_then(|r| r.strip_suffix(']'))
        .is_some_and(|kind| {
            !kind.is_empty() && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        })
}

fn apply_group_rules(text: &mut String, rules: &[GroupRule], report: &mut ScrubReport) {
    for rule in rules {
        let src = text.as_str();
        let mut out = String::new();
        let mut last = 0usize; // end of the last ACCEPTED match
        let mut pos = 0usize; // where the next search starts
        let mut n = 0u32;
        while pos <= src.len() {
            let Some(caps) = rule.re.captures_at(src, pos) else {
                break;
            };
            let m = caps.get(0).expect("group 0");
            let marker = is_marker(&caps[2]);
            if marker || rule.accept.is_some_and(|ok| !ok(&caps[2])) {
                // Vetoed: leave the text, count nothing. A vetoed match must
                // not SHADOW a real secret that overlaps it (v0.49 RI: the
                // newline-tolerant `password:\n \"client_secret\":\n \"X1…"`
                // veto swallowed the span holding the real secret, which only
                // a second pass found). A marker is skipped whole; any other
                // veto resumes one char after its start.
                pos = if marker {
                    m.end()
                } else {
                    let mut p = m.start() + 1;
                    while p < src.len() && !src.is_char_boundary(p) {
                        p += 1;
                    }
                    p
                };
                continue;
            }
            let secret = caps.get(2).expect("group 2");
            n += 1;
            out.push_str(&src[last..secret.start()]);
            out.push_str(rule.mask);
            last = secret.end();
            pos = secret.end();
        }
        if n > 0 {
            out.push_str(&src[last..]);
            *text = out;
        }
        report.bump(rule.kind, n);
    }
}

fn apply_entropy(text: &mut String, report: &mut ScrubReport) {
    static RE: OnceLock<Regex> = OnceLock::new();
    // GC-B8 — `/` is deliberately EXCLUDED from the run char class. A JSONL
    // transcript line escapes a literal `/` as `\/`; if a high-entropy run
    // were allowed to start ON that `/`, the match (and its replacement)
    // consumes the slash but leaves the preceding backslash behind, turning
    // a valid `\/` escape into an invalid `\[` one (the redaction marker
    // starts with `[`) and corrupting the line's JSON. Dropping `/` from the
    // class means a match can never begin (or continue) across a `/`, so
    // whatever precedes a match — including a `\/` escape — is always left
    // intact. This still catches real base64 secrets: `/` only ever splits
    // one candidate run into two (the alphanumeric halves either side of
    // it), each of which is still redacted on its own once it clears
    // `ENTROPY_MIN_LEN` — coverage of the secret's actual entropy is
    // unaffected, only the single low-information separator survives.
    let re = RE.get_or_init(|| {
        Regex::new(&format!(r"[A-Za-z0-9+=_\-]{{{ENTROPY_MIN_LEN},}}"))
            .expect("valid entropy regex")
    });
    let mut n = 0u32;
    let replaced = re
        .replace_all(text.as_str(), |caps: &Captures| {
            let m = &caps[0];
            // Don't re-redact a marker we just wrote.
            if m.contains("redacted") || shannon_entropy(m) <= ENTROPY_THRESHOLD {
                m.to_string()
            } else {
                n += 1;
                "[redacted:high-entropy]".to_string()
            }
        })
        .into_owned();
    *text = replaced;
    report.bump("high-entropy", n);
}

/// Minimum size at which [`SecretScrubStream`] considers cutting a new chunk.
pub const SCRUB_STREAM_CHUNK_BYTES: usize = 1024 * 1024;

/// Incremental, chunk-local twin of [`scrub_transcript`] with
/// [`ScrubOptions::secrets_only`], for callers that must not hold a whole
/// multi-MB transcript in memory. Lines are fed in order; the stream buffers
/// them and only scrubs a chunk when it may cut cleanly.
///
/// **Cut rule (what makes chunked output byte-identical to a whole-text
/// scrub).** A cut is taken only between a `\n` and a following line whose
/// FIRST byte is `{` (every JSONL record). No `secrets` pattern can match
/// across such a cut: the only constructs able to consume a newline are the
/// `\s*`/`\s+` runs of the labeled and bearer rules, and each needs a further
/// `[:=]` or token character AFTER the whitespace, while the byte right after
/// the cut is `{` (not whitespace, not `:`/`=`, not in any value class); every
/// other rule (`.*?`, `[^\s…]+`, character classes) cannot contain `\n`. The
/// longest span any single match can have is therefore bounded by the line it
/// sits on, so there is no cut-straddling partial secret by construction —
/// the cut never lands inside a match. (v0.48 SCR: the newline-tolerant rules
/// keep that argument — an ESCAPED newline is two ordinary characters, not a
/// line break, so it can never be a cut; every value class and the env
/// continuation's first-value-char class exclude `{`. The header, URL,
/// `.netrc`, cloud-key and quoted-value rules consume no real line break at
/// all: their whitespace is `[ \t]` and their classes exclude `\s` or list
/// what they accept. The ONE rule that can
/// span real lines is the multi-line PEM private key, whose body may contain a
/// `\n{` line: [`open_pem_tail`] HOLDS the cut while a BEGIN marker within the
/// last [`PEM_BODY_MAX`] bytes has no END marker yet, so the cut never lands
/// inside a PEM match either.) Text that never offers such a cut
/// (non-JSONL, one giant line) simply stays one chunk: correctness first,
/// memory second.
pub struct SecretScrubStream {
    pending: String,
    /// Minimum pending size before a cut is considered (tests shrink it).
    chunk_bytes: usize,
    /// Total redactions across every flushed chunk.
    pub redactions: u32,
}

impl Default for SecretScrubStream {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretScrubStream {
    pub fn new() -> Self {
        Self {
            pending: String::new(),
            chunk_bytes: SCRUB_STREAM_CHUNK_BYTES,
            redactions: 0,
        }
    }

    /// Test-only: cut at EVERY allowed boundary at/after `chunk_bytes`.
    #[cfg(test)]
    fn with_chunk_bytes(chunk_bytes: usize) -> Self {
        Self {
            chunk_bytes,
            ..Self::new()
        }
    }

    fn flush(&mut self, sink: &mut impl FnMut(&str)) {
        if self.pending.is_empty() {
            return;
        }
        let (out, report) = scrub_transcript(&self.pending, &ScrubOptions::secrets_only());
        self.redactions += report.total;
        sink(&out);
        self.pending.clear();
    }

    /// Feed the next physical line (INCLUDING its terminating `\n`, except
    /// possibly the last line of the input). Scrubbed chunks are handed to
    /// `sink` in order.
    pub fn push_line(&mut self, line: &str, sink: &mut impl FnMut(&str)) {
        if self.pending.len() >= self.chunk_bytes
            && self.pending.ends_with('\n')
            && line.starts_with('{')
            && !open_pem_tail(&self.pending)
        {
            self.flush(sink);
        }
        self.pending.push_str(line);
    }

    /// Flush the final chunk.
    pub fn finish(&mut self, sink: &mut impl FnMut(&str)) {
        self.flush(sink);
    }
}

/// True when the tail of `pending` holds a PEM private-key BEGIN marker with no
/// END marker after it: a cut here could split a multi-line PEM match. Only the
/// last [`PEM_HOLD_WINDOW`] bytes matter — a BEGIN older than that is further
/// from the cut than the PEM body bound, so it can no longer match across it.
fn open_pem_tail(pending: &str) -> bool {
    let mut start = pending.len().saturating_sub(PEM_HOLD_WINDOW);
    while !pending.is_char_boundary(start) {
        start += 1;
    }
    open_pem_at(&pending[start..]).is_some()
}

/// Where the PEM private key that has a BEGIN marker in `w` and no END marker
/// after it starts.
fn open_pem_at(w: &str) -> Option<usize> {
    static RES: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
        (
            Regex::new(r"-----BEGIN [A-Z ]{0,32}PRIVATE KEY-----").expect("valid"),
            Regex::new(r"-----END [A-Z ]{0,32}PRIVATE KEY-----").expect("valid"),
        )
    });
    let (begin, end) = &*RES;
    let after_last_end = end.find_iter(w).last().map_or(0, |m| m.end());
    begin
        .find(&w[after_last_end..])
        .map(|m| after_last_end + m.start())
}

/// The part of a text that is STILL BEING WRITTEN which may be shown now, with
/// its secrets redacted. Always call it with the whole text so far.
///
/// A rule matches a whole secret only, so half of one would pass. What could
/// still be half of one is therefore left out until more text settles it:
/// - the last word. Apart from a private key no rule has a secret with
///   whitespace in it, and a label before one stays in the text that is
///   scrubbed. Scripts that put no space between words lose less: without a
///   character that can belong to a label, a quote or a URL only the ASCII end
///   of the word can be a secret.
/// - a private key from its BEGIN marker on, until its END marker is there.
///
/// `ended`: nothing more follows, so the last word is whole.
///
/// The text is scrubbed as it is AND in the form it will have in the
/// transcript, a JSON string, where some rules see line breaks they do not see
/// in plain text: what is shown now is never less redacted than the finished
/// message.
pub fn scrub_growing(text: &str, ended: bool) -> String {
    let text = if ended {
        text
    } else {
        &text[..settled_len(text)]
    };
    // After the last word is gone: it may be the end of an END marker, and the
    // key before it is then not redacted.
    let text = &text[..open_pem_at(text).unwrap_or(text.len())];
    scrub_text(text).map(|(t, _)| t).unwrap_or_default()
}

/// A finished text with its secrets redacted, and how many were. It is scrubbed
/// as it is and as the JSON string it is in a transcript, so it is never less
/// redacted than the same words read from a capture or the live tail. A text
/// with no secret in it comes back unchanged. `None`: the redacted JSON form
/// did not read back, and the text must not be used.
pub fn scrub_text(text: &str) -> Option<(String, u32)> {
    let opts = ScrubOptions::secrets_only();
    let (plain, first) = scrub_transcript(text, &opts);
    let json = serde_json::to_string(&plain).ok()?;
    let (json, second) = scrub_transcript(&json, &opts);
    let text = serde_json::from_str(&json).ok()?;
    Some((text, first.total + second.total))
}

/// How much of a growing `text` ends before the word it is in the middle of.
fn settled_len(text: &str) -> usize {
    let word = text
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let last = &text[word..];
    let shown = if last.contains([':', '=', '@', '"', '\'', '\\']) {
        last.find(|c: char| c.is_ascii()).unwrap_or(0)
    } else {
        last.char_indices()
            .rev()
            .find(|(_, c)| !c.is_ascii())
            .map_or(0, |(i, c)| i + c.len_utf8())
    };
    word + shown
}

/// Shannon entropy of `s` in bits per byte.
fn shannon_entropy(s: &str) -> f64 {
    let mut counts = [0u32; 256];
    let mut total = 0u32;
    for b in s.bytes() {
        counts[b as usize] += 1;
        total += 1;
    }
    if total == 0 {
        return 0.0;
    }
    let total = total as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / total;
            -p * p.log2()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_tokens_of_both_families_are_redacted_and_bare_prefixes_are_not() {
        let body = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCde";
        assert_eq!(body.len(), 43);
        for prefix in ["kbg_", "kbr_"] {
            let line = format!(r#"{{"type":"user","text":"use {prefix}{body} now"}}"#);
            let (out, report) = scrub_transcript(&line, &ScrubOptions::secrets_only());
            assert!(!out.contains(body), "{prefix}: {out}");
            assert!(out.contains("[redacted:kb-link-token]"), "{out}");
            assert_eq!(report.by_kind.get("kb-link-token"), Some(&1));
            // The lint that predicts the dispatcher's gate flags it as well.
            assert_eq!(
                first_secret_token_kind(&format!("{prefix}{body}")),
                Some("kb-link-token")
            );
        }
        let bare = r#"{"text":"the kbg_ and kbr_ prefixes, and kbg_abcdefghijklmnopqrst"}"#;
        let (out, _) = scrub_transcript(bare, &ScrubOptions::secrets_only());
        assert_eq!(out, bare);
    }

    #[test]
    fn lint_secret_kind_matches_dispatcher_shapes_and_not_prose() {
        // Golden: the dispatcher scans `sk-[A-Za-z0-9]{20,}` / `ghp_[A-Za-z0-9]{20,}`.
        assert_eq!(
            first_secret_token_kind("sk-abcdefghij0123456789"),
            Some("api-key")
        );
        assert_eq!(
            first_secret_token_kind("ghp_abcdefghij0123456789"),
            Some("github-token")
        );
        assert_eq!(
            first_secret_token_kind(&format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP")),
            Some("aws-access-key-id")
        );
        // The dispatcher scans `sk-` anywhere: a >=20-char ALPHANUMERIC run
        // after `desk-` is flagged by the gate, so the lint must flag it too.
        assert_eq!(
            first_secret_token_kind("desk-abcdefghij0123456789"),
            Some("api-key")
        );
        // Hyphenated slugs are prose, not credentials (the body class has no `-`).
        for slug in [
            "disk-bound-and-everything-else-too",
            "task-based-error-handling-rules",
        ] {
            assert_eq!(first_secret_token_kind(slug), None, "{slug}");
        }
        assert_eq!(
            first_secret_token_kind("x-sk-abcdefghij0123456789"),
            Some("api-key")
        );
        // Floors: short fine-grained PAT bodies and authelia tokens are covered.
        assert_eq!(
            first_secret_token_kind("github_pat_11ABCDEFG0abcdefghij_xyz"),
            Some("github-pat")
        );
        assert_eq!(
            first_secret_token_kind("authelia_at_abcdefghij0123456789ABCDEF"),
            Some("authelia-token")
        );
        for prose in ["desk-shell", "disk-bound-and-so-on", "ghp_ in prose", "sk-"] {
            assert_eq!(first_secret_token_kind(prose), None, "{prose}");
        }
    }

    fn secrets() -> ScrubOptions {
        ScrubOptions::secrets_only()
    }

    #[test]
    fn redacts_known_token_shapes() {
        let cases = [
            (
                "call with sk-ant-abcdefghijklmnopqrstuvwxyz012345",
                "api-key",
            ),
            (
                "token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB",
                "github-token",
            ),
            ("id AKIAIOSFODNN7EXAMPLE here", "aws-access-key-id"),
            (
                "goog AIzaSyA1234567890abcdefghijklmnopqrstuvw done",
                "google-api-key",
            ),
        ];
        for (input, kind) in cases {
            let (out, rep) = scrub_transcript(input, &secrets());
            assert!(out.contains(&format!("[redacted:{kind}]")), "{kind}: {out}");
            assert_eq!(rep.by_kind.get(kind), Some(&1), "{kind} counted once");
        }
    }

    #[test]
    fn scrub_redacts_authelia_access_tokens() {
        let (out, rep) = scrub_transcript(
            "bearer-less leak authelia_at_abcdefghij0123456789ABCDEFGHIJ-_. end",
            &secrets(),
        );
        assert!(out.contains("[redacted:authelia-token]"), "{out}");
        assert!(!out.contains("abcdefghij0123456789"), "{out}");
        assert_eq!(rep.by_kind.get("authelia-token"), Some(&1));
        let (prose, _) = scrub_transcript("the authelia_at_ prefix is documented", &secrets());
        assert!(prose.contains("authelia_at_ prefix"), "{prose}");
    }

    #[test]
    fn redacts_pem_private_key_on_one_line() {
        let jsonl = r#"{"text":"key -----BEGIN RSA PRIVATE KEY-----\nMIIabc123\n-----END RSA PRIVATE KEY----- ok"}"#;
        let (out, rep) = scrub_transcript(jsonl, &secrets());
        assert!(out.contains("[redacted:private-key]"), "{out}");
        assert!(!out.contains("MIIabc123"));
        assert_eq!(rep.by_kind.get("private-key"), Some(&1));
        // JSON structure preserved.
        assert!(out.starts_with(r#"{"text":"#) && out.ends_with("}"));
    }

    #[test]
    fn redacts_labeled_and_env_secrets_keeps_label() {
        let jsonl =
            r#"{"a":"api_key: AbCdEf01234567","b":"AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMIabcdefgh"}"#;
        let (out, rep) = scrub_transcript(jsonl, &secrets());
        assert!(out.contains("api_key: [redacted:labeled-secret]"), "{out}");
        assert!(out.contains("AWS_SECRET_ACCESS_KEY=[masked]"), "{out}");
        assert!(!out.contains("AbCdEf01234567"));
        assert!(!out.contains("wJalrXUtnFEMIabcdefgh"));
        assert_eq!(rep.by_kind.get("labeled-secret"), Some(&1));
        assert_eq!(rep.by_kind.get("env-secret"), Some(&1));
    }

    #[test]
    fn paths_layer_is_independent_of_secrets() {
        let jsonl = r#"{"cwd":"/home/user/project/kb","u":"/Users/Bob/x"}"#;
        // secrets-only leaves paths intact.
        let (out, _) = scrub_transcript(jsonl, &secrets());
        assert!(
            out.contains("/home/user/project/kb"),
            "secrets-only keeps paths"
        );
        // paths layer anonymises the username segment, preserving the rest.
        let opts = ScrubOptions {
            secrets: false,
            paths: true,
            entropy: false,
        };
        let (out, rep) = scrub_transcript(jsonl, &opts);
        assert!(out.contains("/home/[user]/project/kb"), "{out}");
        assert!(out.contains("/Users/[user]/x"), "{out}");
        assert_eq!(rep.by_kind.get("home-path"), Some(&2));
    }

    #[test]
    fn entropy_layer_opt_in_spares_hex_catches_random() {
        let sha = "a".repeat(40); // low-entropy (all same char) → spared
        let hexish = "0123456789abcdef0123456789abcdef01234567"; // 40 hex ≈ 4.0 → spared
        let secret = "Xq7Zp2Lm9Wk4Rt6Yv8Bn3Cs5Df1Gh0Jl2Nm4Pr6Tw8Zx"; // high-entropy
        let jsonl = format!(r#"{{"s":"{sha}","h":"{hexish}","k":"{secret}"}}"#);
        // With entropy OFF, nothing touched.
        let (out, rep) = scrub_transcript(&jsonl, &secrets());
        assert_eq!(rep.total, 0, "entropy off → no redactions");
        assert!(out.contains(secret));
        // With entropy ON, only the high-entropy blob goes.
        let opts = ScrubOptions {
            secrets: false,
            paths: false,
            entropy: true,
        };
        let (out, rep) = scrub_transcript(&jsonl, &opts);
        assert!(out.contains(&sha), "all-same-char spared");
        assert!(out.contains(hexish), "pure hex spared");
        assert!(!out.contains(secret), "high-entropy redacted");
        assert_eq!(rep.by_kind.get("high-entropy"), Some(&1));
    }

    /// GC-B8 — a high-entropy run starting immediately after a JSON-escaped
    /// `\/` must not consume the `/` (which would leave the preceding `\`
    /// dangling in front of the `[redacted:…]` marker and produce an invalid
    /// `\[` escape). Exact shape: `"url":"http:\/\/<high-entropy>"`.
    #[test]
    fn entropy_layer_does_not_corrupt_escaped_forward_slash() {
        let secret = "Xq7Zp2Lm9Wk4Rt6Yv8Bn3Cs5Df1Gh0Jl2Nm4Pr6Tw8Zx"; // high-entropy
        let jsonl = format!(r#"{{"url":"http:\/\/{secret}"}}"#);
        let opts = ScrubOptions {
            secrets: false,
            paths: false,
            entropy: true,
        };
        let (out, rep) = scrub_transcript(&jsonl, &opts);
        assert!(
            !out.contains(secret),
            "the secret itself is redacted: {out}"
        );
        // The escaped slashes must survive untouched — no dangling `\[`.
        assert!(out.contains(r#"http:\/\/[redacted:high-entropy]"#), "{out}");
        assert!(
            !out.contains(r"\["),
            "no dangling backslash before the marker: {out}"
        );
        assert_eq!(rep.by_kind.get("high-entropy"), Some(&1));
        // The line must still parse as valid JSON.
        serde_json::from_str::<serde_json::Value>(&out)
            .unwrap_or_else(|e| panic!("scrubbed line not valid JSON: {e}\n{out}"));
    }

    #[test]
    fn deterministic_and_no_op_when_all_off() {
        let jsonl = r#"{"api_key":"sk-abcdefghijklmnopqrstuvwx","p":"/home/user/x"}"#;
        let opts = ScrubOptions {
            secrets: true,
            paths: true,
            entropy: true,
        };
        let a = scrub_transcript(jsonl, &opts);
        let b = scrub_transcript(jsonl, &opts);
        assert_eq!(a.0, b.0, "same input → same output");
        assert_eq!(a.1, b.1, "same input → same report");
        // No layer on → verbatim passthrough, empty report.
        let (out, rep) = scrub_transcript(jsonl, &ScrubOptions::default());
        assert_eq!(out, jsonl);
        assert_eq!(rep.total, 0);
    }

    #[test]
    fn scrubbed_output_stays_valid_json_per_line() {
        let jsonl = r#"{"sessionId":"abc","text":"token sk-abcdefghijklmnopqrstuvwx and AWS_SECRET_KEY=hunter2xxxxxxxx"}"#;
        let opts = ScrubOptions::secrets_only();
        let (out, _) = scrub_transcript(jsonl, &opts);
        // Each line still parses as JSON (the markers contain no `"`).
        for line in out.lines() {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("scrubbed line not valid JSON: {e}\n{line}"));
        }
    }

    /// The chunked stream is byte-identical to a whole-text scrub — including
    /// newline-spanning `\s+` matches (bearer, labeled) that must NOT be cut
    /// even when a chunk boundary is "due" — and reports the same total.
    #[test]
    fn stream_chunking_is_byte_identical_to_whole_text_scrub() {
        let mut text = String::new();
        let mut i = 0usize;
        while text.len() < 3 * SCRUB_STREAM_CHUNK_BYTES + 5_000 {
            text.push_str(&format!(
                "{{\"i\":{i},\"pad\":\"lorem ipsum dolor sit amet\"}}\n"
            ));
            if i.is_multiple_of(400) {
                text.push_str("Authorization: Bearer\nabcdefghijklmnopqrstuvwxyz0123456789\n");
                text.push_str("\"password\"\n:  hunter2hunter2\n");
                text.push_str(
                    "{\"k\":\"sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ\",\"e\":\"AWS_SECRET_KEY=abc12345\"}\n",
                );
            }
            i += 1;
        }
        let (whole, report) = scrub_transcript(&text, &ScrubOptions::secrets_only());
        let mut stream = SecretScrubStream::new();
        let mut out = String::new();
        let mut chunks = 0;
        let mut sink = |c: &str| {
            chunks += 1;
            out.push_str(c);
        };
        // Feed physical lines (the producer contract).
        for line in text.split_inclusive('\n') {
            stream.push_line(line, &mut sink);
        }
        stream.finish(&mut sink);
        assert!(chunks >= 3, "fixture must really be cut into chunks");
        assert_eq!(out, whole);
        assert_eq!(stream.redactions, report.total);
    }

    #[test]
    fn prefilter_fast_path_returns_clean_input_verbatim() {
        let clean = "{\"a\":\"nothing secret here\"}\n{\"b\":2}\n";
        let (out, rep) = scrub_transcript(clean, &ScrubOptions::secrets_only());
        assert_eq!(out, clean);
        assert_eq!(rep.total, 0);
        let dirty = "{\"a\":\"ghp_abcdefghijklmnopqrstuvwxyz0123456789\"}";
        let (out, rep) = scrub_transcript(dirty, &ScrubOptions::secrets_only());
        assert!(out.contains("[redacted:github-token]") && rep.total == 1);
    }

    // --- boundary-safety property tests (v0.48 SC review) -------------------

    /// One canonical sample per secrets rule: (rule, text, raw secret that must
    /// not survive). Built by concatenation so no real-looking token literal
    /// sits in the source.
    fn canonical_samples() -> Vec<(&'static str, String, String)> {
        let a = |n: usize| "A".repeat(n);
        let mut v: Vec<(&'static str, String, String)> = Vec::new();
        let mut tok = |rule: &'static str, t: String| v.push((rule, t.clone(), t));
        tok(
            "private-key",
            r"-----BEGIN RSA PRIVATE KEY-----\nMIIabc123\n{notastart\n-----END RSA PRIVATE KEY-----"
                .to_string(),
        );
        tok("github-pat", format!("github_pat_{}", a(70)));
        tok("github-token", format!("ghp_{}", a(40)));
        tok("aws-access-key-id", format!("AKIA{}", a(16)));
        tok("slack-token", format!("xoxb-{}", "1234567890abc"));
        tok("google-api-key", format!("AIza{}", a(35)));
        tok("api-key", format!("sk-{}", "QWERTYUIOPASDFGHJKLZXC12"));
        tok("authelia-token", format!("authelia_at_{}", a(24)));
        tok("jwt", "eyJhbGciOi.eyJzdWIiOiIx.SflKxwRJSMeK".to_string());
        tok("kb-link-token", format!("kbg_{}", a(43)));
        tok("aws-access-key-id", format!("ASIA{}", a(16)));
        tok("gitlab-token", format!("glpat-{}", a(24)));
        tok("npm-token", format!("npm_{}", a(36)));
        tok("huggingface-token", format!("hf_{}", a(34)));
        tok("stripe-key", format!("sk_live_{}", a(24)));
        tok("stripe-key", format!("rk_live_{}", a(24)));
        tok("sendgrid-key", format!("SG.{}.{}", a(22), a(43)));
        tok("digitalocean-token", format!("dop_v1_{}", "a".repeat(64)));
        tok("slack-token", format!("xapp-1-{}", a(24)));
        tok(
            "slack-webhook",
            format!("hooks.slack.com/services/T{}/B{}/{}", a(8), a(8), a(24)),
        );
        tok("google-oauth-secret", format!("GOCSPX-{}", a(28)));
        tok("google-oauth-token", format!("ya29.{}", a(40)));
        let lab = |rule: &'static str, t: &str, s: &str| (rule, t.to_string(), s.to_string());
        v.push(lab(
            "labeled-secret",
            "\"password\": \"hunter2hunter2\"",
            "hunter2hunter2",
        ));
        v.push(lab(
            "labeled-secret",
            "password\n:\n  hunter3hunter3",
            "hunter3hunter3",
        ));
        v.push(lab(
            "labeled-secret",
            "\"token\"\n=\n\"abcdEFGH98765\"",
            "abcdEFGH98765",
        ));
        v.push(lab(
            "bearer-token",
            "Authorization: Bearer abcdefghijklmnop1234",
            "abcdefghijklmnop1234",
        ));
        v.push(lab(
            "bearer-token",
            "Bearer\n\nzyxwvutsrqponmlk9876",
            "zyxwvutsrqponmlk9876",
        ));
        v.push(lab(
            "env-secret",
            "AWS_SECRET_KEY=abc12345xyz",
            "abc12345xyz",
        ));
        // v0.48 SCR: escaped-newline / real-newline-PEM shapes. The first
        // four are JSON-escaped already (no real newline), so the chunk
        // property test asserts they never leak.
        v.push(lab(
            "labeled-secret",
            r"password:\n  hunter2-very-secret",
            "hunter2-very-secret",
        ));
        v.push(lab(
            "labeled-secret",
            r#"\"client_secret\":\n \"Zx81QwErTy99\""#,
            "Zx81QwErTy99",
        ));
        v.push(lab(
            "bearer-token",
            r"Authorization: Bearer\nabcd1234efgh5678ijkl",
            "abcd1234efgh5678ijkl",
        ));
        v.push(lab(
            "env-secret",
            r"export API_TOKEN=\\\n  s3cr3tvalue99",
            "s3cr3tvalue99",
        ));
        v.push(lab(
            "env-secret",
            "export API_TOKEN=\\\n   s3cr3tvalue77",
            "s3cr3tvalue77",
        ));
        v.extend(header_url_and_cloud_samples());
        let pem =
            "-----BEGIN PRIVATE KEY-----\nMIIabc123\n{inner}\nQUJD\n-----END PRIVATE KEY-----";
        v.push(("private-key", pem.to_string(), pem.to_string()));
        v
    }

    /// `user:EXAMPLEEXAMPLE` in base64.
    const BASIC: &str = "dXNlcjpFWEFNUExFRVhBTVBMRQ==";

    /// One sample per shape of the rules that redact around a label, a header
    /// or a URL, each on one line: (kind, text, value that must not survive).
    fn header_url_and_cloud_samples() -> Vec<(&'static str, String, String)> {
        [
            (
                "cloud-secret-key",
                "aws_secret_access_key = EXAMPLEkeyEXAMPLEkey0000EXAMPLEkeyEXAMPLE",
                "EXAMPLEkeyEXAMPLEkey0000EXAMPLEkeyEXAMPLE",
            ),
            (
                "cloud-secret-key",
                r#""SecretAccessKey": "EXAMPLE1/EXAMPLE2+EXAMPLE3""#,
                "EXAMPLE1/EXAMPLE2+EXAMPLE3",
            ),
            (
                "cloud-secret-key",
                r#"\"SecretAccessKey\": \"EXAMPLE4/EXAMPLE5+EXAMPLE6\""#,
                "EXAMPLE4/EXAMPLE5+EXAMPLE6",
            ),
            (
                "cloud-secret-key",
                "AccountName=demo;AccountKey=EXAMPLE7EXAMPLE8EXAMPLE9==;Suffix=x",
                "EXAMPLE7EXAMPLE8EXAMPLE9==",
            ),
            (
                "basic-auth",
                "Authorization: Basic dXNlcjpFWEFNUExFRVhBTVBMRQ==",
                BASIC,
            ),
            (
                "basic-auth",
                r#"\"auth\": \"dXNlcjpFWEFNUExFRVhBTVBMRQ==\""#,
                BASIC,
            ),
            (
                "cookie",
                "Cookie: sid=EXAMPLEsession; theme=dark",
                "EXAMPLEsession",
            ),
            (
                "cookie",
                "set-cookie: sid=EXAMPLEsetting; Path=/; HttpOnly",
                "EXAMPLEsetting",
            ),
            (
                "netrc-credential",
                "machine git.example.com login demo password EXAMPLEnetrc",
                "EXAMPLEnetrc",
            ),
            (
                "netrc-credential",
                r"machine git.example.com\n  login demo\n  password EXAMPLElines",
                "EXAMPLElines",
            ),
            (
                "labeled-secret",
                r#"password: "P@ssEXAMPLE!23""#,
                "P@ssEXAMPLE!23",
            ),
            (
                "labeled-secret",
                r#"\"password\": \"P@ssEXAMPLE!24\""#,
                "P@ssEXAMPLE!24",
            ),
            (
                "labeled-secret",
                "db_password='P#ssEXAMPLE!25'",
                "P#ssEXAMPLE!25",
            ),
            (
                "url-credential",
                "DATABASE=postgres://demo:EXAMPLEpg@db.example.com/x",
                "EXAMPLEpg",
            ),
            ("labeled-secret", "la password è EXAMPLE1pw", "EXAMPLE1pw"),
            ("labeled-secret", "la password e' EXAMPLE2pw", "EXAMPLE2pw"),
            ("labeled-secret", "the password is EXAMPLE3pw", "EXAMPLE3pw"),
            ("labeled-secret", "password: EXA!4x", "EXA!4x"),
            ("labeled-secret", "chiave: EX4MPLE5c8D9e", "EX4MPLE5c8D9e"),
            (
                "labeled-secret",
                "mysql --password EXAMPLE6pw demo",
                "EXAMPLE6pw",
            ),
            ("labeled-secret", "mysql --password=exaword demo", "exaword"),
            (
                "labeled-secret",
                "cli --token EX4MPLE7token8x run",
                "EX4MPLE7token8x",
            ),
            (
                "labeled-secret",
                "https://api.example.com/v1?key=EXAMPLE8EXAMPLE9xyz",
                "EXAMPLE8EXAMPLE9xyz",
            ),
            (
                "basic-auth",
                "curl -sS -u demo:EXAMPLEcurl https://h.example.com/a",
                "EXAMPLEcurl",
            ),
            (
                "url-credential",
                "redis://:EXAMPLEredis@cache.example.com:6379",
                "EXAMPLEredis",
            ),
            (
                "url-credential",
                "origin https://demo:EXAMPLEgit@git.example.com/a.git (fetch)",
                "EXAMPLEgit",
            ),
        ]
        .into_iter()
        .map(|(kind, text, secret)| (kind, text.to_string(), secret.to_string()))
        .collect()
    }

    fn scrub_unfiltered(text: &str) -> (String, ScrubReport) {
        let mut report = ScrubReport::default();
        let mut t = text.to_string();
        apply_token_rules(&mut t, &mut report);
        apply_group_rules(&mut t, labeled_rules(), &mut report);
        (t, report)
    }

    /// Deterministic xorshift so the generated inputs are reproducible.
    struct Rng(u64);
    impl Rng {
        fn step(&mut self) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize
        }
    }

    #[test]
    fn prefilter_set_covers_every_rule_and_never_skips_a_matching_text() {
        let set = secrets_prefilter();
        let rules: Vec<&Regex> = token_rules()
            .iter()
            .map(|r| &r.re)
            .chain(labeled_rules().iter().map(|r| &r.re))
            .collect();
        assert_eq!(set.len(), rules.len(), "set holds every secrets rule");
        for (rule, text, _) in canonical_samples() {
            assert!(set.is_match(&text), "prefilter misses {rule}: {text}");
            let (out, rep) = scrub_transcript(&text, &ScrubOptions::secrets_only());
            let (slow, slow_rep) = scrub_unfiltered(&text);
            assert_eq!(out, slow, "{rule}: fast/slow output");
            assert_eq!(rep, slow_rep, "{rule}: fast/slow report");
            assert!(rep.total >= 1, "{rule} redacted");
        }
        // Clean text: the fast path must equal the slow path's no-op.
        for clean in ["", "{\"a\":1}\n{\"b\":\"x\"}\n", "token\n{\n", "Bearer {\n"] {
            let (slow, rep) = scrub_unfiltered(clean);
            assert_eq!(slow, clean);
            assert_eq!(rep.total, 0);
            assert_eq!(
                scrub_transcript(clean, &ScrubOptions::secrets_only()).0,
                clean
            );
        }
    }

    #[test]
    fn every_canonical_sample_is_redacted_and_clean_text_is_untouched() {
        for (rule, text, secret) in canonical_samples() {
            let (out, rep) = run(&text);
            assert!(rep.total >= 1, "{rule} redacted");
            assert!(!out.contains(&secret), "{rule}: secret survives: {out}");
        }
        for clean in ["", "{\"a\":1}\n{\"b\":\"x\"}\n", "token\n{\n", "Bearer {\n"] {
            let (out, rep) = run(clean);
            assert_eq!(out, clean);
            assert_eq!(rep.total, 0);
        }
    }

    /// A Unicode `\b` is slow on any text with a non-ASCII byte, which most
    /// transcripts have. Use `(?-u:\b)`.
    #[test]
    fn no_secrets_rule_uses_a_unicode_word_boundary() {
        let rules = token_rules()
            .iter()
            .map(|r| &r.re)
            .chain(labeled_rules().iter().map(|r| &r.re));
        for re in rules {
            let rest = re.as_str().replace(r"(?-u:\b)", "");
            assert!(!rest.contains(r"\b"), "Unicode \\b in {}", re.as_str());
        }
    }

    /// `DEPLOY_KEY` is no secret label, so only the env rules can match it.
    #[test]
    fn env_name_after_a_non_ascii_letter_is_redacted() {
        for (text, want) in [
            ("éDEPLOY_KEY=EXAMPLEenv", "éDEPLOY_KEY=[masked]"),
            (
                "éDEPLOY_KEY=\\\n  EXAMPLEcontinued",
                "éDEPLOY_KEY=\\\n  [masked]",
            ),
            ("éAPI_KEY=abc", "éAPI_KEY=[masked]"),
        ] {
            let (out, rep) = run(text);
            assert_eq!(out, want);
            assert_eq!(rep.by_kind.get("env-secret"), Some(&1), "{text}");
        }
    }

    #[test]
    fn url_credential_takes_any_scheme_length_and_needs_an_at_sign() {
        for (text, want) in [
            (
                "x://demo:EXAMPLEpw@host",
                "x://demo:[redacted:url-credential]@host",
            ),
            (
                "postgres+ssl://demo:EXAMPLEpw@host",
                "postgres+ssl://demo:[redacted:url-credential]@host",
            ),
        ] {
            let (out, rep) = run(text);
            assert_eq!(out, want);
            assert_eq!(rep.by_kind.get("url-credential"), Some(&1), "{text}");
        }
        for clean in [
            "host:8080 a@b",
            "https://host.example.com:8443/path",
            "x://host:8080/path a@b",
        ] {
            let (out, rep) = run(clean);
            assert_eq!(out, clean);
            assert_eq!(rep.total, 0, "{clean}");
        }
    }

    /// Every rule's sample placed straddling / adjacent to `\n{` boundaries,
    /// inside JSON strings, with whitespace-led labels/bearers ending a line
    /// right before a `{` line: the stream — cutting at EVERY allowed
    /// boundary — equals the whole-text scrub byte for byte, counts match,
    /// and no raw secret survives.
    #[test]
    fn chunked_scrub_equals_whole_text_for_every_rule_at_every_boundary() {
        let samples = canonical_samples();
        let fillers = [
            "{\"pad\":1}\n",
            "{\n",
            "{\"s\":\"a\\nb\"}\n",
            "Bearer\n",
            "token\n",
            "\"password\"\n",
            "password:\n",
            "api_key =\n",
            "\"secret\": \"\n",
            "AWS_SECRET_KEY=\n",
            "export API_TOKEN=\\\n",
            "-----BEGIN PRIVATE KEY-----\n",
            "-----END PRIVATE KEY-----\n",
            "password:\\n\n",
            "   \n",
            "\n",
            "not json line\n",
            "{\"é\":\"日本語\"}\n",
        ];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for iter in 0..400 {
            let mut text = String::new();
            let mut must_not_leak: Vec<String> = Vec::new();
            let mut exempt: Vec<String> = Vec::new();
            let n = 4 + rng.step() % 10;
            for _ in 0..n {
                match rng.step() % 4 {
                    0 | 1 => text.push_str(fillers[rng.step() % fillers.len()]),
                    2 => {
                        // The sample as its own JSONL record (JSON string).
                        let (_, t, secret) = &samples[rng.step() % samples.len()];
                        let esc = t.replace('\n', "\\n");
                        text.push_str(&format!("{{\"k\":\"{esc}\"}}\n"));
                        // The escaped form only redacts if it matches as-is;
                        // track the raw secret only for newline-free samples.
                        if !t.contains('\n') {
                            must_not_leak.push(secret.clone());
                        } else {
                            // Real-newline samples are escaped into the JSON
                            // string here, which changes their shape; their
                            // leak check runs on the bare-line branch only.
                            exempt.push(secret.clone());
                        }
                    }
                    _ => {
                        // The sample on bare physical lines, newline-spanning
                        // forms included, followed straight by a `{` record.
                        let (_, t, secret) = &samples[rng.step() % samples.len()];
                        text.push_str("{\"sep\":0}\n");
                        text.push_str(t);
                        text.push('\n');
                        text.push_str("{\"after\":true}\n");
                        must_not_leak.push(secret.clone());
                    }
                }
            }
            let (whole, report) = scrub_transcript(&text, &ScrubOptions::secrets_only());
            for chunk_bytes in [1usize, 17, 200] {
                let mut stream = SecretScrubStream::with_chunk_bytes(chunk_bytes);
                let mut out = String::new();
                let mut sink = |c: &str| out.push_str(c);
                for line in text.split_inclusive('\n') {
                    stream.push_line(line, &mut sink);
                }
                stream.finish(&mut sink);
                assert_eq!(out, whole, "iter {iter} chunk {chunk_bytes}\n{text}");
                assert_eq!(stream.redactions, report.total, "iter {iter} count");
            }
            for secret in must_not_leak.iter().filter(|x| !exempt.contains(x)) {
                assert!(
                    !whole.contains(secret.as_str()),
                    "iter {iter}: {secret} leaked\n{whole}"
                );
            }
        }
    }

    /// A REAL-newline PEM block IS redacted (v0.48 SCR), and the stream — held
    /// open while a BEGIN has no END — must produce the same bytes even when
    /// the body has `\n{` lines at every allowed cut.
    #[test]
    fn real_newline_pem_with_brace_line_is_chunked_identically() {
        let text = "{\"a\":1}\n-----BEGIN PRIVATE KEY-----\n{inner}\nMIIabc\n-----END PRIVATE KEY-----\n{\"b\":2}\n";
        let (whole, rep) = scrub_transcript(text, &ScrubOptions::secrets_only());
        let mut stream = SecretScrubStream::with_chunk_bytes(1);
        let mut out = String::new();
        let mut sink = |c: &str| out.push_str(c);
        for l in text.split_inclusive('\n') {
            stream.push_line(l, &mut sink);
        }
        stream.finish(&mut sink);
        assert_eq!(out, whole);
        assert_eq!(stream.redactions, rep.total);
        assert!(whole.contains("[redacted:private-key]"), "{whole}");
        assert!(!whole.contains("MIIabc") && !whole.contains("{inner}"));
        assert_eq!(rep.by_kind.get("private-key"), Some(&1));
    }

    fn run(text: &str) -> (String, ScrubReport) {
        scrub_transcript(text, &secrets())
    }

    #[test]
    fn escaped_newline_labeled_secrets_are_redacted() {
        for (input, secret) in [
            (
                r#"{"t":"password:\n  hunter2-very-secret"}"#,
                "hunter2-very-secret",
            ),
            (
                r#"{"t":"password:\\n  hunter2-very-secret"}"#,
                "hunter2-very-secret",
            ),
            (
                r#"{"t":"password:\r\n\t hunter2-very-secret"}"#,
                "hunter2-very-secret",
            ),
            (
                r#"{"t":"client_secret:\n    Zx81QwErTy99AbCd"}"#,
                "Zx81QwErTy99AbCd",
            ),
            (
                r#"{"t":"{\"client_secret\":\n \"Zx81QwErTy99\"}"}"#,
                "Zx81QwErTy99",
            ),
            (
                r#"{"t":"db:\n  api_key =\n  k3y-abcdefgh"}"#,
                "k3y-abcdefgh",
            ),
            (r#"{"t":"TOKEN=\nabcd1234efgh"}"#, "abcd1234efgh"),
        ] {
            let (out, rep) = run(input);
            assert!(!out.contains(secret), "leaked {secret}: {out}");
            assert!(out.contains("[redacted:labeled-secret]"), "{out}");
            assert!(rep.total >= 1);
            serde_json::from_str::<serde_json::Value>(&out)
                .unwrap_or_else(|e| panic!("invalid JSON after scrub: {e}\n{out}"));
        }
    }

    #[test]
    fn escaped_newline_bearer_is_redacted() {
        for input in [
            r#"{"t":"Authorization: Bearer\nabcd1234efgh5678ijkl"}"#,
            r#"{"t":"Authorization: Bearer\\n\\t abcd1234efgh5678ijkl"}"#,
            r#"{"t":"authorization: bearer \r\n abcd1234efgh5678ijkl"}"#,
        ] {
            let (out, rep) = run(input);
            assert!(!out.contains("abcd1234efgh5678ijkl"), "{out}");
            assert_eq!(rep.by_kind.get("bearer-token"), Some(&1), "{out}");
        }
    }

    #[test]
    fn env_secret_shell_continuation_is_redacted() {
        // JSON-escaped (`\` + `\n`), double-escaped, and real-newline forms.
        for (input, secret) in [
            (
                r#"{"t":"export API_TOKEN=\\\n  s3cr3tvalue99"}"#,
                "s3cr3tvalue99",
            ),
            (
                r#"{"t":"export API_TOKEN=\\\\\\n\\t s3cr3tvalue99"}"#,
                "s3cr3tvalue99",
            ),
            ("export API_TOKEN=\\\n   s3cr3tvalue99\n", "s3cr3tvalue99"),
        ] {
            let (out, rep) = run(input);
            assert!(!out.contains(secret), "leaked: {out}");
            assert_eq!(rep.by_kind.get("env-secret"), Some(&1), "{out}");
            assert!(out.contains("API_TOKEN="), "label kept: {out}");
        }
    }

    #[test]
    fn real_newline_pem_is_redacted_and_bounded() {
        let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\nabc+/=\n-----END RSA PRIVATE KEY-----";
        let (out, rep) = run(&format!("before\n{pem}\nafter\n"));
        assert_eq!(out, "before\n[redacted:private-key]\nafter\n");
        assert_eq!(rep.by_kind.get("private-key"), Some(&1));
        // Encrypted PEM with headers (hyphen, colon, comma) too.
        let enc = "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,AB12\n\nQUJD\n-----END RSA PRIVATE KEY-----";
        assert_eq!(run(enc).0, "[redacted:private-key]");
        // No END marker: nothing is swallowed.
        let open = "-----BEGIN PRIVATE KEY-----\nMIIabc\nand the rest of the file\n";
        assert_eq!(run(open).0, open);
        // Body longer than the bound is not matched (bounded, no runaway scan).
        let big = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
            "A".repeat(PEM_BODY_MAX + 10)
        );
        assert_eq!(run(&big).0, big);
        // Just inside the bound still matches.
        let fits = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
            "A".repeat(PEM_BODY_MAX - 10)
        );
        assert_eq!(run(&fits).0, "[redacted:private-key]");
        // Many unterminated BEGINs stay cheap and untouched.
        let many = "-----BEGIN PRIVATE KEY-----\nx\n".repeat(300);
        assert_eq!(run(&many).0, many);
        // The lint sees a multi-line PEM too.
        assert_eq!(first_secret_token_kind(pem), Some("private-key"));
    }

    /// One sample per shape, alone and as a string inside a JSONL record: the
    /// value goes under its own kind, the text around it stays, and the record
    /// still parses where the sample is valid inside a JSON string.
    #[test]
    fn each_credential_shape_is_redacted_under_its_kind() {
        let tokens = canonical_samples()
            .into_iter()
            .filter(|(kind, _, _)| {
                [
                    "aws-access-key-id",
                    "gitlab-token",
                    "npm-token",
                    "huggingface-token",
                    "stripe-key",
                    "sendgrid-key",
                    "digitalocean-token",
                    "slack-token",
                    "slack-webhook",
                    "google-oauth-secret",
                    "google-oauth-token",
                ]
                .contains(kind)
            })
            .inspect(|(kind, text, _)| assert_eq!(first_secret_token_kind(text), Some(*kind)));
        for (kind, text, secret) in tokens.chain(header_url_and_cloud_samples()) {
            let (out, rep) = run(&text);
            assert!(!out.contains(&secret), "{kind}: {out}");
            assert_eq!(rep.by_kind.get(kind), Some(&1), "{kind}: {out}");
            assert_eq!(rep.total, 1, "{kind}: {rep:?}");
            assert_eq!(
                out,
                text.replace(&secret, &format!("[redacted:{kind}]"))
                    .replace("; theme=dark", "")
                    .replace("; Path=/; HttpOnly", "")
                    .replace("sid=[", "["),
                "only the value is replaced"
            );
            let record = format!("{{\"t\":\"{text}\"}}");
            if serde_json::from_str::<serde_json::Value>(&record).is_ok() {
                let (out, _) = run(&record);
                assert!(!out.contains(&secret), "{kind}: {out}");
                serde_json::from_str::<serde_json::Value>(&out)
                    .unwrap_or_else(|e| panic!("invalid JSON after scrub: {e}\n{out}"));
            }
        }
    }

    /// The same-line rule stops at the first character outside its class; the
    /// quoted rule then takes the rest, so no tail of the password is left.
    #[test]
    fn a_quoted_password_is_redacted_to_its_closing_quote() {
        let (out, _) = run(r#"{"password":"EXAMPLE99!tail#7","next":"kept"}"#);
        assert_eq!(
            out,
            r#"{"password":"[redacted:labeled-secret]","next":"kept"}"#
        );
        // The env rule takes the first cookie and its `;`; the rest still go.
        let (out, _) = run("Cookie: XSRF_TOKEN=EXAMPLEa; sid=EXAMPLEb; theme=dark");
        assert_eq!(out, "Cookie: [redacted:cookie]");
        // The last `@` before the path ends the password of a URL.
        let (out, _) = run("amqp://demo:EXAMPLE@@pw@mq.example.com/v");
        assert_eq!(
            out,
            "amqp://demo:[redacted:url-credential]@mq.example.com/v"
        );
    }

    /// Passwords as people write them, in Italian and English, in commands and
    /// in URLs. `{}` stands for the value; around it nothing changes.
    #[test]
    fn a_password_in_running_text_or_a_command_is_redacted() {
        for (text, secret, kind) in [
            ("ok, la password è: {}, prova", "Gatto77x", "labeled-secret"),
            ("la password del server è {}.", "Gatto77x", "labeled-secret"),
            (
                "la password dell'utente demo e’ {}",
                "Gatto77x",
                "labeled-secret",
            ),
            (
                "la password nuova e\u{300} {}",
                "Gatto77x",
                "labeled-secret",
            ),
            (
                "la password adesso no, la password è ora {}",
                "Gatto77x",
                "labeled-secret",
            ),
            ("Parola d'ordine: {}", "Gatto77x", "labeled-secret"),
            (
                "la password era \"{}\" ieri",
                "gatto!nero",
                "labeled-secret",
            ),
            (
                "the password for the prod db is {} (see below)",
                "blue7sky",
                "labeled-secret",
            ),
            ("the password is `{}`", "blue7sky", "labeled-secret"),
            ("the password is {}", "482913", "labeled-secret"),
            ("psw: {}", "Gatto77x", "labeled-secret"),
            ("Server=db;Uid=demo;Pwd={};", "Gatto77x", "labeled-secret"),
            ("**Password:** {}", "blue7sky", "labeled-secret"),
            ("**password**: {}<br>", "blue7sky", "labeled-secret"),
            (r#"{"password":"{}"}"#, "bl!7y9", "labeled-secret"),
            ("password={}&next=1", "blue7s", "labeled-secret"),
            ("password: {}", "bluesky12!tail#7", "labeled-secret"),
            ("la chiave è {}", "9f3kd82hs7", "labeled-secret"),
            ("la chiave API è {}", "9f3kd82hs7", "labeled-secret"),
            ("chiave segreta: {}", "9f3kd82hs7", "labeled-secret"),
            ("the api key is {}", "9f3kd82hs7", "labeled-secret"),
            ("tool --db-password '{}' x", "blue7sky", "labeled-secret"),
            ("tool --passphrase={} x", "bluesky", "labeled-secret"),
            ("tool --pass={} x", "bluesky", "labeled-secret"),
            (
                "https://h.example.com/a?b=1&sig={}&c=2",
                "a8Xk29bQz71LmP0w%3D",
                "labeled-secret",
            ),
            (
                "https://h.example.com/a?b=1&amp;key={}",
                "a8Xk29bQz71LmP0w",
                "labeled-secret",
            ),
            (
                "curl https://h.example.com -u 'demo:{}'",
                "bluesky",
                "basic-auth",
            ),
            ("curl --user demo:{} -o x", "bluesky", "basic-auth"),
            (
                "curl -H 'Content-Type: text/plain; charset=utf-8' -u demo:{} x",
                "bluesky",
                "basic-auth",
            ),
            ("curl -b 'a=1; b=2' -u demo:{} x", "bluesky", "basic-auth"),
            (
                "curl 'https://h.example.com/a?b=1&c=2' -su demo:{}",
                "bluesky",
                "basic-auth",
            ),
            (
                r"curl https://h.example.com \\\n  -u demo:{}",
                "bluesky",
                "basic-auth",
            ),
        ] {
            let (out, rep) = run(&text.replace("{}", secret));
            let want = text.replace("{}", &format!("[redacted:{kind}]"));
            assert_eq!(out, want);
            assert!(rep.by_kind.contains_key(kind), "{text}: {rep:?}");
            assert_eq!(run(&out), (out.clone(), ScrubReport::default()), "{text}");
        }
    }

    /// The same words with no password after them, and code and commands that
    /// look like it.
    #[test]
    fn running_text_and_code_about_passwords_is_left_alone() {
        for line in [
            "la password e' sbagliata",
            "la password è sbagliata!",
            "la password è di 12 caratteri",
            "la password e' stata cambiata il 2026-12-30",
            "username e password e poi il codice 48291375",
            "la password del server è cambiata, chiedi a demo@example.com",
            "la chiave è nella cartella docs2026",
            "la chiave è articolo2026",
            "parole chiave: kubernetes2026, docker",
            "chiave: valore",
            "the password is wrong",
            "the password is wrong!",
            "the password is 12 characters long, or an 8-digit code",
            "the password is 8-digit",
            "the password is in config.db1.pass",
            "the password is config.db1.pass",
            "the password is /run/db1/pw",
            "the password is $PASS_1 or $pass12",
            "the token is expired, the secret is out",
            "password: string",
            "password: Option<String>,",
            "password?: string | null;",
            "fn login(password: &str, token: u64) -> bool",
            "const password = read1(x);",
            "password: sha256",
            "the password is sha256-hashed, the key is AES-256",
            "the password is AES-256",
            "password: v0.62.1",
            "pwd: /srv/app1/node@18",
            "Xk2pwd:9fA3kd82 and a9Psw:7bQ2xx41",
            r#"{"password":1234567,"token":7}"#,
            "password: ask@it.example",
            "password: #required",
            "password:12:  let x",
            r#"{"q":"password:","rows":["password is ", 123456789]}"#,
            "tool --password",
            "tool --multi-pass=fast",
            "tool --password --host1 x",
            "tool --password-stdin < file1",
            "--password is required, --token too",
            "tool --password=$PASS --password=false --password=<pw>",
            "tool --sort-key created_at_2 --key path/to/key1.pem",
            "https://h.example.com/a?key=user_profile_page_2&sig=short",
            "docker run -u 1000:1000 image",
            "curl https://h.example.com; docker run -u 1000:1000 image",
            "curl https://h.example.com && docker run -u 1000:1000 image",
            r"curl https://h.example.com\ndocker run -u 1000:1000 image",
            "curl -u demo:$PASS https://h.example.com",
            "curl -u demo: https://h.example.com:8080/a",
        ] {
            let (out, rep) = run(line);
            assert_eq!(out, line, "false positive");
            assert_eq!(rep.total, 0, "{line}");
        }
    }

    /// Ordinary lines that sit close to one of the shapes.
    #[test]
    fn ordinary_lines_near_a_credential_shape_are_left_alone() {
        for line in [
            "HTTP Basic authentication is off by default",
            "Authorization: Basic authentication is required",
            r#""auth": "authentication-service""#,
            r#""auth": "OAuth2Provider""#,
            "a cookie: it is stored in the browser",
            "Cookie: ${SESSION_COOKIE}",
            "http://localhost:4000/a?b=c, then mail ops@example.com",
            "http://127.0.0.1:4000 answers user@example.com",
            "git clone ssh://git@git.example.com:2222/a.git",
            "https://demo:$GIT_TOKEN@git.example.com/a.git",
            "https://demo:{token}@git.example.com and https://demo:<token>@host",
            "secret_key: SecretString, access_key: load_access_key_from_env",
            "the machine login page asks for a password again",
            r#"password: "Enter your password 2x""#,
            r#"{"q":"token:","rows":["secret:", 12345678901, "x"]}"#,
            r#"token: "var(--accent)""#,
            "npm_config_registry hf_transfer glpat- sk_live_ ya29. SG.Kernel.Memory",
            "xapp-forwarding-is-on-for-this-host",
            "https://hooks.slack.com/services is the base URL",
        ] {
            let (out, rep) = run(line);
            assert_eq!(out, line, "false positive");
            assert_eq!(rep.total, 0, "{line}");
        }
    }

    /// False-positive guard: code, docs prose and this file's own rule text
    /// that mention a label followed by an (escaped) newline are untouched.
    #[test]
    fn newline_tolerant_rules_leave_non_secrets_alone() {
        let neg = [
            r#"{"t":"password:\n  {"}"#,
            r#"{"t":"struct Login {\n    password:\n        SecretString,\n}"}"#,
            r#"{"t":"token:\n    TokenKind::Identifier"}"#,
            r#"{"t":"fn f(token:\n  Option<String>)"}"#,
            r#"{"t":"the password:\n  see the docs for details"}"#,
            r#"{"t":"api_key:\n  your_api_key_here"}"#,
            r#"{"t":"secret:\n  required"}"#,
            r#"{"t":"secret:\n  /run/secrets/db_password"}"#,
            r#"{"t":"token:\n  config.items.list"}"#,
            r#"{"t":"pub fn next(&mut self) -> Token {\n    token:\n        TokenKind::Ident,\n}"}"#,
            "schema:\n  password:\n    type: string\n  token:\n    kind: text\n",
            r#"{"t":"Bearer\nauthentication-scheme-header is described"}"#,
            r#"{"t":"Bearer\n  token_endpoint_handler_name"}"#,
            r#"{"t":"export API_TOKEN=\n  next_line_of_the_script"}"#,
            r#"{"t":"export API_TOKEN=\\\n  {"}"#,
            r#"{"t":"export TOKEN=\\\n"}"#,
            "password:\n  {\"a\":1}\n",
            "-----BEGIN PUBLIC KEY-----\nMIIabc\n-----END PUBLIC KEY-----",
            // The scrubber's own rule text.
            r#"(?i)(bearer(?:[ \t\r\n]|\\{1,2}[nrt]){1,64})([A-Za-z0-9._\-]{16,})"#,
            r"`password:\n  hunter2…`, `Bearer\n<token>`",
        ];
        for input in neg {
            let (out, rep) = run(input);
            assert_eq!(out, input, "false positive: {out}");
            assert_eq!(rep.total, 0, "{input}");
        }
    }

    /// Every changed rule is in the prefilter and agrees with the unfiltered
    /// path on the new shapes (guards the RegexSet against drifting).
    #[test]
    fn prefilter_agrees_on_new_shapes() {
        for text in [
            r#"{"t":"password:\n  hunter2-very-secret"}"#,
            r#"{"t":"Bearer\nabcd1234efgh5678ijkl"}"#,
            "export API_TOKEN=\\\n   s3cr3tvalue99\n",
            "-----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY-----",
        ] {
            assert!(secrets_prefilter().is_match(text), "{text}");
            assert_eq!(run(text), scrub_unfiltered(text), "{text}");
        }
    }

    #[test]
    fn newline_tolerant_shapes_are_redacted() {
        for (text, secret) in [
            (
                r#"{"t":"password:\n  hunter2-very-secret"}"#,
                "hunter2-very-secret",
            ),
            (
                r#"{"t":"Bearer\nabcd1234efgh5678ijkl"}"#,
                "abcd1234efgh5678ijkl",
            ),
            ("export API_TOKEN=\\\n   s3cr3tvalue99\n", "s3cr3tvalue99"),
            (
                "-----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY-----",
                "MII",
            ),
        ] {
            let (out, rep) = run(text);
            assert!(rep.total >= 1, "{text}");
            assert!(!out.contains(secret), "{out}");
        }
    }

    /// A BEGIN at the end of one JSONL record and an END in a later record must
    /// not be swallowed as one "PEM": the match would eat the record
    /// boundaries and leave invalid JSON. Every output line stays valid JSON,
    /// whole-text and chunked alike.
    #[test]
    fn pem_rule_never_spans_jsonl_records() {
        let text = "{\"t\":\"grep -n BEGIN -----BEGIN PRIVATE KEY-----\"}\n{\"t\":\"middle\"}\n{\"t\":\"-----END PRIVATE KEY-----\"}\n";
        let (whole, rep) = run(text);
        assert_eq!(whole, text);
        assert_eq!(rep.total, 0);
        for line in whole.lines() {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("invalid JSON line: {e}\n{line}"));
        }
        for chunk_bytes in [1usize, 17] {
            let mut stream = SecretScrubStream::with_chunk_bytes(chunk_bytes);
            let mut out = String::new();
            let mut sink = |c: &str| out.push_str(c);
            for line in text.split_inclusive('\n') {
                stream.push_line(line, &mut sink);
            }
            stream.finish(&mut sink);
            assert_eq!(out, whole);
        }
    }

    /// v0.49 RI — `scrub(scrub(x)) == scrub(x)` byte for byte and the second
    /// report is zero, for every canonical sample (alone, doubled, in a JSON
    /// record, on bare lines) and for generated mixtures that also embed the
    /// scrubber's own markers in the shapes that used to re-match
    /// (`KEY=[masked]`, `TOKEN=[redacted:…]`, `Bearer [redacted:…]`, …).
    #[test]
    fn scrub_is_idempotent_for_every_rule_and_lane() {
        let o = secrets();
        let check = |label: &str, text: &str| {
            let (once, _) = scrub_transcript(text, &o);
            let (twice, r2) = scrub_transcript(&once, &o);
            assert_eq!(twice, once, "{label}: second pass changed bytes\n{text}");
            assert_eq!(r2.total, 0, "{label}: second pass reported {r2:?}\n{once}");
        };
        let samples = canonical_samples();
        for (rule, t, _) in &samples {
            check(rule, t);
            check(rule, &format!("{t} {t}"));
            check(rule, &format!("{{\"k\":\"{}\"}}\n", t.replace('\n', "\\n")));
            check(rule, &format!("{{\"a\":1}}\n{t}\n{{\"b\":2}}\n"));
        }
        let marker_shapes = [
            "FOO_TOKEN=[masked]",
            "export MY_SECRET=[masked] tail",
            "API_KEY=[redacted:api-key]",
            "DB_PASSWORD=[redacted:labeled-secret]",
            "KEY=\\\\\\n  [masked]",
            "KEY=\\\n  [masked]",
            "password: [redacted:labeled-secret]",
            "\"token\": \"[redacted:github-token]\"",
            "Bearer [redacted:bearer-token]",
            "Bearer\n[redacted:bearer-token]",
            "{\"c\":\"password:\\n  [redacted:labeled-secret]\"}",
            "[redacted:private-key]",
            "AKIA[redacted:aws-access-key-id]",
        ];
        for m in marker_shapes {
            check(m, m);
        }
        // A marker-valued env var is left exactly as is, and not counted.
        let (out, rep) = scrub_transcript("FOO_TOKEN=[masked] and API_KEY=[redacted:api-key]", &o);
        assert_eq!(out, "FOO_TOKEN=[masked] and API_KEY=[redacted:api-key]");
        assert_eq!(rep.total, 0);
        // A non-marker value that merely STARTS like a marker is still masked.
        let (out, _) = scrub_transcript("FOO_TOKEN=[masked]trailing", &o);
        assert_eq!(out, "FOO_TOKEN=[masked]");

        let fillers = [
            "{\"pad\":1}\n",
            "Bearer\n",
            "password:\n",
            "export API_TOKEN=\\\n",
            "FOO_TOKEN=[masked]\n",
            "SECRET=[redacted:api-key] ",
            "token: ",
            "[masked]",
            "[redacted:labeled-secret]",
            " ",
            "\n",
            "\\n",
            "=",
            ":",
            "&quot;",
        ];
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        for iter in 0..600 {
            let mut text = String::new();
            for _ in 0..(3 + rng.step() % 10) {
                if rng.step().is_multiple_of(3) {
                    let (_, t, _) = &samples[rng.step() % samples.len()];
                    text.push_str(t);
                } else {
                    text.push_str(fillers[rng.step() % fillers.len()]);
                }
            }
            check(&format!("iter {iter}"), &text);
        }
    }

    /// v0.49 RI review — a vetoed newline-tolerant match must not shadow the
    /// real secret behind its inner label: ONE pass redacts it. (Without the
    /// resume-after-start walk the veto consumed the span and only a second
    /// pass found `X1abcdefgh`.)
    #[test]
    fn vetoed_label_does_not_shadow_an_inner_labeled_secret_on_pass_one() {
        let text = r#"password:\n "client_secret":\n "X1abcdefgh""#;
        let (once, rep) = scrub_transcript(text, &secrets());
        assert!(!once.contains("X1abcdefgh"), "leaked on pass 1: {once}");
        assert!(rep.total >= 1);
        let (twice, r2) = scrub_transcript(&once, &secrets());
        assert_eq!((twice, r2.total), (once, 0));
    }

    /// Resuming after a veto steps one CHAR (not byte): a multi-byte label
    /// start (`ſ` case-folds to `s`) must not panic or split, and a secret
    /// after it is still redacted.
    #[test]
    fn veto_resume_is_char_boundary_safe() {
        let text = "ſecret:\\n abcdefghi \u{2100}ſecret:\\n abcdefghi ſecret:\\n Z9abcdefgh";
        let (out, _) = scrub_transcript(text, &secrets());
        assert!(!out.contains("Z9abcdefgh"), "{out}");
    }

    /// Adversarial runs of overlapping vetoed matches stay linear-ish.
    #[test]
    fn many_vetoed_matches_are_not_quadratic() {
        let t0 = std::time::Instant::now();
        for unit in [
            "password: abcdefgh ",
            "password:\\n \\\"client_secret\\\":\\n ",
            "secretsecretsecret:secretsecretsecret:",
            "bearer abcdefghijklmnopq.",
            "token:",
            "--a--pass b ",
            "curl -u a ",
        ] {
            let text = unit.repeat(20_000);
            let (_, rep) = scrub_transcript(&text, &secrets());
            let _ = rep;
        }
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(20),
            "took {:?}",
            t0.elapsed()
        );
    }

    /// Varied words of many lengths, next to accented text, scrub fast. The
    /// limit is generous; it catches a bounded run in front of a rule. No `k`
    /// or `_` in the words, so no token prefix turns up by chance.
    #[test]
    fn accented_text_with_varied_words_scrubs_fast() {
        const CHARS: &[u8] = b"abcdefghijlmnopqrstuvwxyzABCDEFGHSTX0123456789-./:";
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut text = String::new();
        while text.len() < 8 * 1024 * 1024 {
            text.push_str("{\"t\":\"perché ");
            for _ in 0..40 {
                for _ in 0..1 + rng.step() % 48 {
                    text.push(CHARS[rng.step() % CHARS.len()] as char);
                }
                text.push(' ');
            }
            text.push_str("日本語\"}\n");
        }
        let t0 = std::time::Instant::now();
        let (out, rep) = scrub_transcript(&text, &secrets());
        let took = t0.elapsed();
        assert!(out == text && rep.total == 0, "clean text unchanged");
        assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
    }

    /// With no markers and no vetoes the walk is byte-for-byte `replace_all`.
    #[test]
    fn group_walk_equals_replace_all_when_nothing_is_vetoed() {
        let mut text = String::new();
        for (_, t, _) in canonical_samples() {
            text.push_str(&t);
            text.push_str(" and ");
            text.push_str(&t);
            text.push('\n');
        }
        text.push_str("/home/alice/x /Users/bob.k/y");
        for rule in labeled_rules().iter().chain(path_rules()) {
            if rule.accept.is_some() {
                continue;
            }
            let mut n = 0u32;
            let want = rule
                .re
                .replace_all(&text, |c: &Captures| {
                    n += 1;
                    format!("{}{}", &c[1], rule.mask)
                })
                .into_owned();
            let mut got = text.clone();
            let mut rep = ScrubReport::default();
            apply_group_rules(&mut got, std::slice::from_ref(rule), &mut rep);
            assert_eq!(got, want, "{}", rule.re.as_str());
            assert_eq!(rep.total, n);
        }
    }

    /// Every rule's sample, written one character at a time: no cut shows the
    /// start of the secret, and the finished text shows none of it.
    #[test]
    fn a_growing_text_never_shows_the_start_of_a_secret() {
        for (rule, sample, secret) in canonical_samples() {
            // The markers of a private key are no secret, its body is.
            let start = if rule == "private-key" {
                "MIIabc".to_string()
            } else {
                secret.chars().take(6).collect::<String>()
            };
            // The label put in its place may start like the secret itself.
            let label = format!("[redacted:{rule}]");
            let leaks = |shown: &str| shown.replace(&label, "").contains(&start);
            let full = format!("so I use {sample} and go on");
            let cuts = full.char_indices().map(|(i, _)| i).chain([full.len()]);
            for cut in cuts {
                let shown = scrub_growing(&full[..cut], false);
                assert!(!leaks(&shown), "{rule} at {cut}: {shown}");
            }
            let shown = scrub_growing(&full, true);
            assert!(!leaks(&shown), "{rule}, finished: {shown}");
            assert!(shown.starts_with("so I use"), "{rule}: {shown}");
            assert!(shown.ends_with("go on"), "{rule}: {shown}");
        }
    }

    #[test]
    fn a_growing_text_holds_back_its_last_word_only() {
        for (text, want) in [
            ("", ""),
            ("one", ""),
            ("one two", "one "),
            ("one two\n", "one two\n"),
            // No spaces between the words: only the ASCII end can be a secret.
            ("使用这个接口", "使用这个接口"),
            ("使用sk-abc", "使用"),
            ("值=使用sk", "值"),
            ("done\u{2014}sk-abc", "done\u{2014}"),
            ("said \"quoted\\n\" text ", "said \"quoted\\n\" text "),
        ] {
            assert_eq!(scrub_growing(text, false), want, "{text:?}");
        }
        assert_eq!(scrub_growing("one two", true), "one two");
    }

    #[test]
    fn a_private_key_without_its_end_is_held_back_even_when_the_text_ended() {
        let open = "key:\n-----BEGIN PRIVATE KEY-----\nMIIabc123 \nQUJD \n";
        assert_eq!(scrub_growing(open, false), "key:\n");
        assert_eq!(scrub_growing(open, true), "key:\n");
        // Its END marker stands at the very end: it is the last word, which is
        // held back, and the key with it.
        let closing = format!("{open}-----END PRIVATE KEY-----");
        assert_eq!(scrub_growing(&closing, false), "key:\n");
        let shut = format!("{open}-----END PRIVATE KEY-----\nthat was it");
        let shown = scrub_growing(&shut, true);
        assert_eq!(shown, "key:\n[redacted:private-key]\nthat was it");
    }

    #[test]
    fn a_finished_text_is_redacted_and_counted_and_a_clean_one_is_unchanged() {
        let clean = "---\ntitle: x\n---\n\n| a | b |\n|---|---|\n\n```sh\necho \"hi\\n\"\n```\n\t<template>\u{2014}</template>\n";
        assert_eq!(scrub_text(clean), Some((clean.to_string(), 0)));

        let key = format!("sk-{}", "a1B2".repeat(8));
        // The second secret is one only the transcript form shows.
        let text = format!(
            "use {key} here\nmachine h.example.com\n  login demo\n  password EXAMPLElines\nok"
        );
        let (shown, n) = scrub_text(&text).expect("reads back");
        assert_eq!(n, 2, "{shown}");
        assert!(!shown.contains(&key) && !shown.contains("EXAMPLElines"));
        assert!(shown.starts_with("use [redacted:api-key] here\n") && shown.ends_with("\nok"));
        // Text that was scrubbed before counts nothing new.
        assert_eq!(scrub_text(&shown), Some((shown.clone(), 0)));
    }

    /// A `.netrc` over real lines is redacted in a transcript line only: the
    /// live text must not show what the finished message will hide.
    #[test]
    fn a_growing_text_is_as_redacted_as_its_transcript_line() {
        let text = "machine h.example.com\n  login demo\n  password EXAMPLElines\nok ";
        assert!(!scrub_growing(text, false).contains("EXAMPLElines"));
    }
}
