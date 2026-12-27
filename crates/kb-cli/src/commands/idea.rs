//! `kb idea`: what somebody proposed for a project and nobody started yet
//! (`GET`/`POST /api/ideas`, `PATCH`/`DELETE /api/ideas/{id}`).
//!
//! An agent writes its proposals down here instead of only in its answer; the
//! operator starts one from the Terminals page, and the agent that gets it reads
//! it with `show` and closes it with `done`. Starting one has no verb: it is the
//! operator's press, and the daemon refuses it to a token.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;

use crate::http::{client_with_timeout_and_bearer, send_json};

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";

/// What every verb needs.
pub struct Ctx<'a> {
    pub daemon: Option<&'a str>,
    pub bearer: Option<&'a str>,
    pub json: bool,
}

impl Ctx<'_> {
    fn url(&self, path: &str) -> String {
        let base = self.daemon.unwrap_or(DEFAULT_DAEMON);
        format!("{}/api/ideas{path}", base.trim_end_matches('/'))
    }

    fn client(&self) -> Result<reqwest::Client> {
        client_with_timeout_and_bearer(10, self.bearer)
    }
}

/// `i_` and 12 hex digits, as `list` prints it.
fn check_id(id: &str) -> Result<&str> {
    let hex = id.strip_prefix("i_").unwrap_or_default();
    if hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{id:?} is not an idea's id: use one that `kb idea list` prints");
    }
    Ok(id)
}

/// The folder an idea is for: the main checkout, also from a linked worktree.
fn project_of(root: &Path) -> Result<String> {
    match root.file_name().and_then(|n| n.to_str()) {
        Some(name) => Ok(name.to_string()),
        None => bail!("no project here: run it in the project's folder, or pass --project"),
    }
}

fn field<'a>(idea: &'a Value, name: &str) -> &'a str {
    idea[name].as_str().unwrap_or_default()
}

/// `i_0123456789ab  demo  started  The title`.
fn row(idea: &Value) -> String {
    format!(
        "{}  {}  {}  {}",
        field(idea, "id"),
        field(idea, "project"),
        field(idea, "state"),
        field(idea, "title")
    )
}

pub async fn add(
    ctx: &Ctx<'_>,
    title: &str,
    body: Option<&str>,
    project: Option<&str>,
) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let root = super::memory::resolve_repo_root(Some(&cwd));
    let here = project_of(&root);
    let project = match project {
        Some(p) => p.to_string(),
        None => here
            .as_deref()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .to_string(),
    };
    // The folder of another project is not known here.
    let folder = here
        .is_ok_and(|h| h == project)
        .then(|| root.to_string_lossy());
    let ident = crate::session_identity::resolve_process(None, None, &cwd);
    let req = ctx.client()?.post(ctx.url("")).json(&json!({
        "project": project,
        "title": title,
        "body": body,
        "cwd": folder,
        "by": { "harness": ident.harness, "session": ident.session_id },
    }));
    let idea = send_json(req, "kb idea add").await?;
    if ctx.json {
        println!("{idea}");
    } else {
        println!("{}", row(&idea));
    }
    Ok(())
}

async fn fetch(ctx: &Ctx<'_>, project: Option<&str>) -> Result<Vec<Value>> {
    let mut req = ctx.client()?.get(ctx.url(""));
    if let Some(project) = project {
        req = req.query(&[("project", project)]);
    }
    let mut list = send_json(req, "kb idea list").await?;
    match list["ideas"].take() {
        Value::Array(ideas) => Ok(ideas),
        _ => bail!("kb idea list: the daemon answered without a list"),
    }
}

pub async fn list(ctx: &Ctx<'_>, project: Option<&str>, all: bool, done: bool) -> Result<()> {
    let here = match (project, all) {
        (Some(p), _) => Some(p.to_string()),
        (None, true) => None,
        (None, false) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            Some(project_of(&super::memory::resolve_repo_root(Some(&cwd)))?)
        }
    };
    let mut ideas = fetch(ctx, here.as_deref()).await?;
    ideas.retain(|i| done || field(i, "state") != "done");
    if ctx.json {
        println!("{}", Value::Array(ideas));
        return Ok(());
    }
    if ideas.is_empty() {
        let of = here.map_or(String::new(), |p| format!(" for {p}"));
        println!("no ideas{of}");
    }
    for idea in &ideas {
        println!("{}", row(idea));
    }
    Ok(())
}

pub async fn show(ctx: &Ctx<'_>, id: &str) -> Result<()> {
    let id = check_id(id)?;
    let ideas = fetch(ctx, None).await?;
    let Some(idea) = ideas.iter().find(|i| field(i, "id") == id) else {
        bail!("no idea {id}: it was deleted, or done long ago");
    };
    if ctx.json {
        println!("{idea}");
        return Ok(());
    }
    println!("{}", row(idea));
    for name in ["cwd", "body"] {
        let text = field(idea, name);
        if !text.is_empty() {
            println!("\n{text}");
        }
    }
    Ok(())
}

pub async fn set_state(ctx: &Ctx<'_>, id: &str, state: &str) -> Result<()> {
    let url = ctx.url(&format!("/{}", check_id(id)?));
    let req = ctx.client()?.patch(url).json(&json!({ "state": state }));
    let idea = send_json(req, "kb idea").await?;
    if ctx.json {
        println!("{idea}");
    } else {
        println!("{}", row(&idea));
    }
    Ok(())
}

pub async fn drop(ctx: &Ctx<'_>, id: &str) -> Result<()> {
    let id = check_id(id)?;
    let req = ctx.client()?.delete(ctx.url(&format!("/{id}")));
    send_json(req, "kb idea drop").await?;
    if ctx.json {
        println!("{}", json!({ "dropped": id }));
    } else {
        println!("dropped {id}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_one_that_the_list_prints() {
        assert!(check_id("i_0123456789ab").is_ok());
        for bad in [
            "",
            "i_",
            "0123456789ab",
            "i_0123456789a/",
            "i_0123456789abc",
        ] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_row_names_the_idea_its_project_and_how_it_stands() {
        let idea = json!({"id": "i_1", "project": "demo", "state": "open", "title": "A list"});
        assert_eq!(row(&idea), "i_1  demo  open  A list");
        assert_eq!(project_of(Path::new("/srv/demo")).unwrap(), "demo");
        assert!(project_of(Path::new("/")).is_err());
    }
}
