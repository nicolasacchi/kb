//! The address of a repository, as somebody types it or copies it from a browser.
//!
//! What is taken: `https://`, `ssh://`, `user@host:path`, `owner/name` for GitHub,
//! and the address of a page of a repository (its front page, a branch, a pull
//! request). Git never gets the text itself: the address it gets is put together
//! again from parts that were looked at one by one. So nothing in it can be an
//! option (`-`), another transport (`ext::`, `file:`), a control character or a
//! shell's word, and no part of it is `..`.
//!
//! **No secret.** An https address with anything before an `@` is refused, for it is
//! a password or a token; so is a password in an ssh one. What stands behind `?` or
//! `#` is dropped. An error never repeats the address.

/// Longest address, in bytes.
pub const MAX_BYTES: usize = 512;

/// Why a text is no address for a clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// There is a password or a token in it.
    Password,
    /// It is neither https nor ssh.
    Protocol,
    /// It is no address of a repository.
    Address,
}

/// What a page address asks for besides the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wants {
    /// The branch, with whatever followed it: only the server knows where the
    /// name of the branch ends.
    Branch(String),
    /// A pull request, and the ref the server keeps it under.
    Pull { number: u32, git_ref: String },
}

/// A repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// What git gets.
    pub url: String,
    /// The same with the page that was asked for: this parses to the same again.
    pub clean: String,
    /// To read: `owner/name` on GitHub, else with the host.
    pub label: String,
    /// What a folder of it is called.
    pub name: String,
    /// The branch or pull request.
    pub wants: Option<Wants>,
    /// It was only `owner/name`: which way it is fetched is the person's habit.
    pub short: bool,
    /// Host and path, for [`same_as`](Address::same_as).
    id: String,
}

const GITHUB: &str = "github.com";

/// On these a name in other letters is the same repository.
const ANY_CASE: [&str; 4] = [GITHUB, "gitlab.com", "bitbucket.org", "codeberg.org"];

/// The third part of a page's address, on hosts where a repository has two.
const PAGES: [&str; 13] = [
    "actions", "blob", "branches", "commit", "commits", "issues", "pull", "pulls", "releases",
    "src", "tags", "tree", "wiki",
];

/// Read `text`.
pub fn parse(text: &str) -> Result<Address, Bad> {
    let text = text.trim();
    let odd = |c: char| c.is_control() || c.is_whitespace();
    if text.is_empty() || text.len() > MAX_BYTES || text.starts_with('-') || text.contains(odd) {
        return Err(Bad::Address);
    }
    if let Some((scheme, rest)) = text.split_once("://") {
        return match scheme.to_ascii_lowercase().as_str() {
            "https" => web(rest),
            "ssh" => ssh(rest),
            _ => Err(Bad::Protocol),
        };
    }
    if text.contains("::") {
        return Err(Bad::Protocol);
    }
    if let Some((who, path)) = text.split_once(':') {
        return match who.split_once('@') {
            Some((user, host)) => scp(user, host, path),
            None if path.contains('@') => Err(Bad::Password),
            None if who.eq_ignore_ascii_case("file") => Err(Bad::Protocol),
            None => Err(Bad::Address),
        };
    }
    let parts: Vec<&str> = text.trim_end_matches('/').split('/').collect();
    match parts.as_slice() {
        [owner, name] if is_owner(owner) && is_part(name) => {
            let mut address = web(&format!("{GITHUB}/{owner}/{name}"))?;
            address.short = true;
            Ok(address)
        }
        [host, _, _, ..] if host.contains('.') => web(text),
        _ => Err(Bad::Address),
    }
}

impl Address {
    /// Whether `url`, the remote of a clone, is this repository, by whichever way
    /// it is fetched.
    pub fn same_as(&self, url: &str) -> bool {
        let mut url = url.trim().to_string();
        // An old clone may have a password there. It is not looked at.
        if let Some(rest) = url.strip_prefix("https://") {
            let host = rest.split('/').next().unwrap_or_default();
            if let Some((secret, _)) = host.rsplit_once('@') {
                url = format!("https://{}", &rest[secret.len() + 1..]);
            }
        }
        parse(&url).is_ok_and(|other| other.id == self.id)
    }

    /// Whether git speaks ssh for it.
    pub fn is_ssh(&self) -> bool {
        !self.url.starts_with("https://")
    }

    /// The same repository on GitHub by ssh.
    pub fn github_by_ssh(&self) -> Option<String> {
        let on_github = self.id.starts_with("github.com/");
        // Without the host, on GitHub, the label is the path as it was written.
        on_github.then(|| format!("git@{GITHUB}:{}.git", self.label))
    }
}

fn web(rest: &str) -> Result<Address, Bad> {
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.contains('@') {
        return Err(Bad::Password);
    }
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    if !is_host(host) {
        return Err(Bad::Address);
    }
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    // GitLab puts a `-` between a repository and its pages.
    let (repo, page) = match parts.iter().position(|p| *p == "-") {
        Some(at) => (&parts[..at], &parts[at + 1..]),
        None if host == GITHUB && parts.len() >= 2 => parts.split_at(2),
        None if host == GITHUB => return Err(Bad::Address),
        None if parts.len() > 2 && PAGES.contains(&parts[2]) => parts.split_at(2),
        None => parts.split_at(parts.len()),
    };
    if repo.is_empty() || !repo.iter().all(|p| is_part(p)) {
        return Err(Bad::Address);
    }
    let wants = match page {
        ["tree", branch @ ..] | ["src", "branch", branch @ ..] if !branch.is_empty() => {
            if !branch.iter().all(|p| is_part(p)) {
                return Err(Bad::Address);
            }
            Some(Wants::Branch(branch.join("/")))
        }
        ["pull" | "pulls", number, ..] => pull(number, "pull"),
        ["merge_requests", number, ..] => pull(number, "merge-requests"),
        _ => None,
    };
    let repo = repo.join("/");
    let url = format!("https://{host}/{repo}");
    let clean = match &wants {
        None => url.clone(),
        Some(_) => {
            // Only what was read above, and that is all of it that matters.
            let page: Vec<&str> = match page {
                ["tree" | "src", ..] => page.to_vec(),
                _ => page[..2].to_vec(),
            };
            let between = if parts.contains(&"-") { "/-/" } else { "/" };
            format!("{url}{between}{}", page.join("/"))
        }
    };
    Ok(address(url, clean, host, &repo, wants))
}

fn pull(number: &str, kind: &str) -> Option<Wants> {
    let number = number.parse::<u32>().ok().filter(|n| *n > 0)?;
    Some(Wants::Pull {
        number,
        git_ref: format!("refs/{kind}/{number}/head"),
    })
}

fn ssh(rest: &str) -> Result<Address, Bad> {
    let (at, path) = rest.split_once('/').ok_or(Bad::Address)?;
    let (user, host) = match at.rsplit_once('@') {
        Some((user, _)) if user.contains(':') => return Err(Bad::Password),
        Some((user, host)) => (format!("{}@", user_name(user)?), host),
        None => (String::new(), at),
    };
    let host = host.to_ascii_lowercase();
    if !is_host(&host) {
        return Err(Bad::Address);
    }
    let path = plain_path(path)?;
    let url = format!("ssh://{user}{host}/{path}");
    let bare = host.split(':').next().unwrap_or_default();
    Ok(address(url.clone(), url, bare, &path, None))
}

fn scp(user: &str, host: &str, path: &str) -> Result<Address, Bad> {
    // `user:secret@host/...` without its `https://`.
    if path.contains('@') {
        return Err(Bad::Password);
    }
    let user = user_name(user)?;
    let host = host.to_ascii_lowercase();
    if !is_host(&host) || host.contains(':') {
        return Err(Bad::Address);
    }
    let root = if path.starts_with('/') { "/" } else { "" };
    let path = plain_path(path.trim_start_matches('/'))?;
    let url = format!("{user}@{host}:{root}{path}");
    Ok(address(url.clone(), url, &host, &path, None))
}

fn plain_path(path: &str) -> Result<String, Bad> {
    let path = path.trim_end_matches('/');
    let mut parts = path.split('/');
    // `~name` is a home on the server.
    let first = parts.next().unwrap_or_default();
    let first_ok = is_part(
        first
            .strip_prefix('~')
            .filter(|r| !r.is_empty())
            .unwrap_or(first),
    );
    if first_ok && parts.all(is_part) {
        Ok(path.to_string())
    } else {
        Err(Bad::Address)
    }
}

fn address(url: String, clean: String, host: &str, path: &str, wants: Option<Wants>) -> Address {
    let bare = path.strip_suffix(".git").unwrap_or(path);
    let label = if host == GITHUB {
        bare.to_string()
    } else {
        format!("{host}/{bare}")
    };
    let id = format!("{host}/{bare}");
    let id = if ANY_CASE.contains(&host) {
        id.to_ascii_lowercase()
    } else {
        id
    };
    Address {
        name: folder_name(bare.rsplit('/').next().unwrap_or_default()),
        url,
        clean,
        label,
        wants,
        short: false,
        id,
    }
}

/// The last part of the path as the name of a folder.
fn folder_name(part: &str) -> String {
    let kept: String = part
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(super::folder::MAX_NAME_BYTES)
        .collect();
    let kept = kept.trim_start_matches(['.', '-']);
    if kept.is_empty() {
        "project".to_string()
    } else {
        kept.to_string()
    }
}

fn is_owner(text: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    !text.is_empty() && !text.starts_with('-') && text.bytes().all(plain)
}

fn user_name(user: &str) -> Result<&str, Bad> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    if !user.is_empty() && !user.starts_with('-') && user.bytes().all(plain) {
        Ok(user)
    } else {
        Err(Bad::Address)
    }
}

/// A host name, with a port when it has one.
fn is_host(host: &str) -> bool {
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name.bytes().all(plain)
        && port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p > 0))
}

/// One part of a path: no option, no way up, nothing a shell or a server would
/// read as more than a name.
fn is_part(part: &str) -> bool {
    let plain = |c: char| {
        c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '@' | '=' | ',' | '%')
    };
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.starts_with('-')
        && part.chars().all(plain)
        && escapes_are_plain(part)
}

/// Every `%` stands for a character that could have been written out: no control
/// character, no slash, no dot.
fn escapes_are_plain(part: &str) -> bool {
    part.split('%').skip(1).all(|after| {
        let code = after.get(..2).and_then(|h| u8::from_str_radix(h, 16).ok());
        code.is_some_and(|c| c >= 0x20 && !matches!(c, 0x7f | b'/' | b'.' | b'\\'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_to_name_a_repository_is_read() {
        for (text, url, label, name) in [
            (
                "https://github.com/acme/garden",
                "https://github.com/acme/garden",
                "acme/garden",
                "garden",
            ),
            (
                " https://www.GitHub.com/acme/garden.git/ ",
                "https://github.com/acme/garden.git",
                "acme/garden",
                "garden",
            ),
            (
                "acme/garden",
                "https://github.com/acme/garden",
                "acme/garden",
                "garden",
            ),
            (
                "github.com/acme/garden/issues?q=x",
                "https://github.com/acme/garden",
                "acme/garden",
                "garden",
            ),
            (
                "git@github.com:acme/.garden.git",
                "git@github.com:acme/.garden.git",
                "acme/.garden",
                "garden",
            ),
            (
                "ssh://git@git.example.org:2222/~me/site.git",
                "ssh://git@git.example.org:2222/~me/site.git",
                "git.example.org/~me/site",
                "site",
            ),
            (
                "https://gitlab.com/a/b/c/-/issues",
                "https://gitlab.com/a/b/c",
                "gitlab.com/a/b/c",
                "c",
            ),
            (
                "https://git.example.org/pub/scm/a.git#readme",
                "https://git.example.org/pub/scm/a.git",
                "git.example.org/pub/scm/a",
                "a",
            ),
        ] {
            let got = parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            assert_eq!((&*got.url, &*got.label, &*got.name), (url, label, name));
            assert_eq!(got.wants, None, "{text}");
            let again = parse(&got.clean).unwrap();
            assert_eq!((again.url, again.id), (got.url, got.id), "{text}");
        }
    }

    #[test]
    fn a_page_leads_to_its_branch_or_pull_request() {
        let branch = |b: &str| Some(Wants::Branch(b.to_string()));
        let pull = |number: u32, git_ref: &str| {
            let git_ref = git_ref.to_string();
            Some(Wants::Pull { number, git_ref })
        };
        for (text, wants) in [
            ("https://github.com/a/b/tree/main", branch("main")),
            (
                "https://github.com/a/b/tree/fix/login/docs",
                branch("fix/login/docs"),
            ),
            (
                "https://github.com/a/b/pull/12/files#diff-1",
                pull(12, "refs/pull/12/head"),
            ),
            ("https://codeberg.org/a/b/src/branch/next", branch("next")),
            (
                "https://codeberg.org/a/b/pulls/3",
                pull(3, "refs/pull/3/head"),
            ),
            ("https://gitlab.com/a/x/b/-/tree/next", branch("next")),
            (
                "https://gitlab.com/a/x/b/-/merge_requests/7/diffs",
                pull(7, "refs/merge-requests/7/head"),
            ),
            ("https://github.com/a/b/pulls", None),
            ("https://github.com/a/b/blob/main/x.rs", None),
        ] {
            let got = parse(text).unwrap();
            assert_eq!(got.wants, wants, "{text}");
            assert!(got.url.ends_with("/b"), "{text}");
            let again = parse(&got.clean).unwrap();
            assert_eq!((again.url, again.wants), (got.url, got.wants), "{text}");
        }
    }

    #[test]
    fn nothing_but_an_address_gets_through() {
        for (text, bad) in [
            ("", Bad::Address),
            ("-uevil/x", Bad::Address),
            ("--upload-pack=touch x", Bad::Address),
            ("ext::sh -c id", Bad::Address),
            ("ext::sh", Bad::Protocol),
            ("file:///srv/garden", Bad::Protocol),
            ("file:/srv/garden", Bad::Protocol),
            ("http://github.com/a/b", Bad::Protocol),
            ("git://github.com/a/b", Bad::Protocol),
            ("/srv/garden", Bad::Address),
            ("../garden", Bad::Address),
            ("garden", Bad::Address),
            ("https://github.com/acme", Bad::Address),
            ("https://github.com/a/..", Bad::Address),
            ("https://github.com/a/%2e%2e", Bad::Address),
            ("https://github.com/a/b%0ac", Bad::Address),
            ("https://github.com/a/$(id)", Bad::Address),
            ("https://github.com/a/b\nc", Bad::Address),
            ("https://-oProxyCommand=x/a/b", Bad::Address),
            ("https://github.com/a/b/tree/--force", Bad::Address),
            ("ssh://-oProxyCommand=x/a/b", Bad::Address),
            ("ssh://-x@example.org/a/b", Bad::Address),
            ("git@-oProxyCommand=x:a/b", Bad::Address),
            ("git@example.org:-x", Bad::Address),
            ("https://me:secret@github.com/a/b", Bad::Password),
            ("https://ghp_secret@github.com/a/b", Bad::Password),
            ("ssh://git:secret@example.org/a/b", Bad::Password),
            ("me:secret@github.com/a/b", Bad::Password),
        ] {
            assert_eq!(parse(text), Err(bad), "{text:?}");
        }
        assert_eq!(parse(&format!("a/{}", "b".repeat(600))), Err(Bad::Address));
    }

    #[test]
    fn the_same_repository_is_known_by_every_way_to_it() {
        let garden = parse("Acme/Garden").unwrap();
        for url in [
            "https://github.com/acme/garden.git",
            "git@github.com:acme/garden.git",
            "ssh://git@github.com/acme/garden",
            "https://me:secret@github.com/acme/garden",
        ] {
            assert!(garden.same_as(url), "{url}");
        }
        for url in [
            "https://github.com/acme/kitchen",
            "https://gitlab.com/acme/garden",
            "/srv/garden",
            "",
        ] {
            assert!(!garden.same_as(url), "{url}");
        }
        let own = parse("https://git.example.org/Acme/garden").unwrap();
        assert!(!own.same_as("https://git.example.org/acme/garden"));
    }

    #[test]
    fn github_by_ssh_keeps_the_name_as_it_was_written() {
        let by_ssh = |text: &str| parse(text).unwrap().github_by_ssh();
        let want = Some("git@github.com:Acme/Garden.git".to_string());
        assert_eq!(by_ssh("Acme/Garden"), want);
        assert_eq!(by_ssh("https://github.com/Acme/Garden.git"), want);
        assert_eq!(by_ssh("https://gitlab.com/a/b"), None);
    }
}
