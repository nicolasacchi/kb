//! `kb lint` — deterministic structural checks over one kb's source folder:
//! dead relative links, links to files the kb does not index, missing
//! `kb-category` / `kb-tags` metas on HTML artifacts, duplicate element ids.
//!
//! OFFLINE by design, like `kb validate`: the source root, `skip_patterns`
//! and the indexable-extension map all come from `kb.toml` (resolved with the
//! same `KbConfig` methods the daemon uses), and the engine
//! (`kb_core::lint`) only reads files. No daemon, no index, no LLM, so a CI
//! job can run it on a checkout and the report is reproducible. The one thing
//! it cannot see is daemon-held state: per-file exclusions made in the SPA
//! (`kb exclude`) live in the kb's sqlite, which a read-only lint never opens.
//!
//! Exit: 0 clean (or findings within `--max-findings`, or `--advisory`);
//! 1 findings over the ceiling; 2 usage or run errors (unknown kb, bad
//! `--path`, bad class, unreadable config, missing source folder).

use super::{load_config_or_default, resolve_config_path};
use anyhow::Result;
use kb_core::lint::{lint_tree, Class, Finding, LintOptions};
use serde_json::json;
use std::path::{Component, Path, PathBuf};

pub struct Args<'a> {
    pub config: Option<&'a PathBuf>,
    pub kb: Option<&'a str>,
    pub path: Option<&'a Path>,
    pub classes: &'a [String],
    pub json: bool,
    pub limit: usize,
    pub max_findings: usize,
    pub advisory: bool,
    pub include_skipped: bool,
}

fn usage_exit(msg: &str) -> ! {
    eprintln!("kb lint: {msg}");
    std::process::exit(2);
}

/// Any failure that is not "findings over the ceiling" (bad config, missing
/// source folder, I/O) exits 2, so a CI job can tell a broken run from a
/// corpus with findings (exit 1).
pub fn run(a: Args<'_>) -> Result<()> {
    if let Err(e) = run_inner(a) {
        usage_exit(&format!("{e:#}"));
    }
    Ok(())
}

fn run_inner(a: Args<'_>) -> Result<()> {
    let wanted = match parse_classes(a.classes) {
        Ok(c) => c,
        Err(m) => usage_exit(&m),
    };
    let cfg_path = resolve_config_path(a.config)?;
    let cfg = load_config_or_default(&cfg_path)?;
    let names: Vec<&str> = cfg.kb.keys().map(|k| k.as_str()).collect();
    let kb_name = match (a.kb, names.as_slice()) {
        (Some(k), _) => k.to_string(),
        (None, [only]) => (*only).to_string(),
        (None, []) => usage_exit("no kbs configured (`kb add <path>` registers one)"),
        (None, many) => usage_exit(&format!(
            "several kbs configured, pick one with --kb ({})",
            many.join(", ")
        )),
    };
    let Some((_, section)) = cfg.kb.iter().find(|(k, _)| k.as_str() == kb_name) else {
        usage_exit(&format!(
            "unknown kb `{kb_name}` (configured: {})",
            names.join(", ")
        ));
    };
    if let Some(p) = a.path {
        if p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
            usage_exit("--path must be a folder inside the kb, relative to its source root");
        }
        if !section.path.join(p).is_dir() {
            usage_exit(&format!("--path {} is not a folder in the kb", p.display()));
        }
    }
    let extensions = cfg.resolved_extension_map(section);
    let report = lint_tree(
        &section.path,
        &LintOptions {
            skip_patterns: &section.skip_patterns,
            extensions: &extensions,
            subdir: a.path,
            include_skipped: a.include_skipped,
        },
    )?;
    let findings: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| wanted.contains(&f.class))
        .collect();

    if a.json {
        print_json(&kb_name, report.files_scanned, &wanted, &findings);
    } else {
        print_human(&kb_name, report.files_scanned, &wanted, &findings, a.limit);
    }
    if !a.advisory && findings.len() > a.max_findings {
        std::process::exit(1);
    }
    Ok(())
}

fn parse_classes(raw: &[String]) -> Result<Vec<Class>, String> {
    if raw.is_empty() {
        return Ok(Class::ALL.to_vec());
    }
    let mut out = Vec::new();
    for r in raw {
        let c = Class::parse(r).ok_or_else(|| {
            let all: Vec<&str> = Class::ALL.iter().map(|c| c.as_str()).collect();
            format!("unknown class `{r}` (one of: {})", all.join(", "))
        })?;
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out.sort();
    Ok(out)
}

fn print_json(kb: &str, scanned: usize, wanted: &[Class], findings: &[&Finding]) {
    let counts: serde_json::Map<String, serde_json::Value> = wanted
        .iter()
        .map(|c| {
            let n = findings.iter().filter(|f| f.class == *c).count();
            (c.as_str().to_string(), json!(n))
        })
        .collect();
    let list: Vec<_> = findings
        .iter()
        .map(|f| {
            json!({
                "class": f.class.as_str(),
                "file": f.file,
                "line": f.line,
                "target": f.target,
            })
        })
        .collect();
    let out = json!({
        "kb": kb,
        "files_scanned": scanned,
        "total": findings.len(),
        "counts": counts,
        "findings": list,
    });
    println!("{out}");
}

fn print_human(kb: &str, scanned: usize, wanted: &[Class], findings: &[&Finding], limit: usize) {
    println!("kb lint: {kb} ({scanned} files scanned)");
    if findings.is_empty() {
        println!("  clean");
        return;
    }
    for class in wanted {
        let of: Vec<&&Finding> = findings.iter().filter(|f| f.class == *class).collect();
        if of.is_empty() {
            continue;
        }
        println!("\n{} ({})", class.as_str(), of.len());
        for f in of.iter().take(limit) {
            println!("  {}:{}  {}", f.file, f.line, f.target);
        }
        if of.len() > limit {
            println!("  ... and {} more (--json lists all)", of.len() - limit);
        }
    }
    println!("\n{} finding(s)", findings.len());
}
