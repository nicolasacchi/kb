//! Artifact subdomain serving — `<id>.artifacts.localhost:4000`.
//!
//! Resolves the requested file under the kb's source folder, injects the
//! probe script via `kb_core::iframe::inject_script` if it's the entry-
//! point HTML, and serves with the appropriate Content-Type.
//!
//! v0.0.1 serves only the canon corpus path verbatim — multi-page artifacts
//! work because the parent HTML has relative links to siblings that resolve
//! under the same subdomain.

use crate::middleware::error_to_problem_json;
use crate::state::KbHandles;
use axum::{
    body::Body,
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode, Uri},
    response::IntoResponse,
};
use kb_core::iframe::{
    inject_annotator, inject_inline_head_script, inject_script, inline_script_json,
    parse_artifact_host_id, ArtifactHostId,
};
use kb_core::review::{self, ReviewFile};
use kb_core::scrub::OutboundCache;
use kb_core::types::KbName;
use regex::Regex;
use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock};

const PROBE_PATH: &str = "/_kb/probe.js";
const ANNOTATE_PATH: &str = "/_kb/annotate.js";
/// v0.6+ H3 — inline runtime injected on every artifact serve.
/// Posts debounced scroll updates to the parent SPA and listens for
/// `kb:scroll-to` resume messages. See `runtime_js` for the source.
const RUNTIME_PATH: &str = "/_kb/runtime.js";
/// READ1 - the server-owned reading-mode stylesheet. The runtime fetches it
/// once when the parent posts `kb:read`; no parent-supplied string ever
/// reaches a style sink.
const READING_CSS_PATH: &str = "/_kb/reading.css";
const READING_CSS: &str = include_str!("reading.css");
/// IDEA6 - the "citation is the door" block, spliced into `runtime_js`. It is
/// plain ES2015 defining `kbInstallCodeDoors(TARGET)`; the parent posts the
/// doors, the block decorates matching `<code>` elements with attributes only.
const DOORS_JS: &str = include_str!("runtime_doors.js");
/// READ1b - the artifact host's font route: `/_kb/fonts/<name>.woff2`, served
/// from the SPA bundle's own `fonts/` directory (the self-hosted Source Serif 4
/// and JetBrains Mono subsets), so the house sheet's `@font-face` set resolves
/// without bundling a second copy of the files into the binary.
const FONTS_PATH_PREFIX: &str = "/_kb/fonts/";

/// What `/_kb/reading.css` serves and the runtime injects on `r`: the scoped
/// sheet, then the house `@font-face` set (appended, so the sheet still starts
/// with its first rule).
fn reading_css_served() -> &'static str {
    static CSS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSS.get_or_init(|| format!("{READING_CSS}\n{}", kb_core::markdown::HOUSE_FONT_FACES))
}

/// The `data-kb-read` value of a serve-time-injected page: it follows the OS
/// colour scheme until the parent posts `kb:read` with the SPA's own.
const HOUSE_AUTO: &str = "auto";

/// The dark palette of [`READING_CSS`] re-keyed on `prefers-color-scheme` for
/// `data-kb-read="auto"`. Derived from the sheet's own dark rule, so the two
/// palettes cannot drift. The `/_kb/reading.css` file itself carries no
/// `@media` (it is toggled by attribute only); this exists only in the inline
/// copy a serve-time-styled page receives.
fn house_inline_css() -> &'static str {
    static CSS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSS.get_or_init(|| {
        let head = "html[data-kb-read][data-kb-read=\"dark\"] {";
        let decls = READING_CSS
            .find(head)
            .and_then(|i| {
                let rest = &READING_CSS[i + head.len()..];
                rest.find('}').map(|j| rest[..j].trim().to_string())
            })
            .unwrap_or_default();
        format!(
            "{}\n@media (prefers-color-scheme: dark) {{ html[data-kb-read=\"{HOUSE_AUTO}\"] {{ {decls} }} }}",
            reading_css_served()
        )
    })
}

/// Default-dev `parent_origin` (`http://localhost:4000`). Treated as
/// the "not configured for production" sentinel - the configured
/// targetOrigin stays `'*'` (the injected scripts then refine it to the
/// parent's real origin at runtime where the browser reports it) and the
/// `frame-ancestors` CSP is the loopback-wildcard [`DEV_FRAME_ANCESTORS`],
/// so the common dev flows (SPA at 127.0.0.1, vite at :4738 proxying)
/// keep working while the open web cannot frame an artifact. Self-hosters
/// set `[server] parent_origin` to a real origin for the exact lockdown.
fn postmessage_target(origin_cfg: &crate::state::OriginConfig) -> &str {
    let p = origin_cfg.parent_origin.as_str();
    if p.is_empty() || p == kb_core::config::ServerSection::DEFAULT_PARENT_ORIGIN {
        "*"
    } else {
        p
    }
}

/// SPA origin a *top-level* artifact load should bounce to — used by the
/// per-page bounce in `serve` and the top-level branch of
/// `trampoline_response`. Returns the configured `parent_origin` in
/// production; an empty string in default-dev (where `postmessage_target`
/// is `'*'`), signalling the injected script to derive the origin from
/// `window.location` instead (the dev SPA port/host varies — 127.0.0.1,
/// vite proxy — so a hardcoded default would bounce to the wrong origin).
fn spa_origin_lit(origin_cfg: &crate::state::OriginConfig) -> &str {
    if postmessage_target(origin_cfg) == "*" {
        ""
    } else {
        origin_cfg.parent_origin.as_str()
    }
}

/// Dev-default `frame-ancestors`: any port on a loopback host name. The dev
/// SPA may be the daemon itself, a vite server on another port, or reached as
/// `localhost` or `127.0.0.1`, so the port is a wildcard - but a page on the
/// open web can no longer frame `<id>.artifacts.localhost:4000/?cm=on`
/// (A1.f7). `[::1]` is omitted: browsers do not agree on IPv6 literals in
/// CSP host-sources.
const DEV_FRAME_ANCESTORS: &str = "frame-ancestors http://localhost:* http://127.0.0.1:*;";

/// `Content-Security-Policy: frame-ancestors` value for artifact subdomain
/// responses. ALWAYS set: a configured `parent_origin` yields
/// `frame-ancestors <parent_origin>;` (only that SPA can iframe artifacts);
/// the default-dev `parent_origin` yields [`DEV_FRAME_ANCESTORS`] rather than
/// no header, so the unconfigured posture is not "anyone may frame this".
fn artifact_csp_header(origin_cfg: &crate::state::OriginConfig) -> Option<HeaderValue> {
    let target = postmessage_target(origin_cfg);
    if target == "*" {
        return Some(HeaderValue::from_static(DEV_FRAME_ANCESTORS));
    }
    HeaderValue::from_str(&format!("frame-ancestors {target};")).ok()
}

/// Attach the `Content-Security-Policy: frame-ancestors` header (if any)
/// to an artifact-subdomain response — kept as a one-liner so every
/// return path in `serve` and `trampoline_response` is uniformly
/// hardened.
fn with_artifact_csp(
    mut resp: Response<Body>,
    origin_cfg: &crate::state::OriginConfig,
) -> Response<Body> {
    if let Some(value) = artifact_csp_header(origin_cfg) {
        resp.headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, value);
    }
    resp
}

/// Tiny inline probe script — the Playwright iframe smoke test (phase 18)
/// loads this and `postMessage`s its results back to the parent. The exact
/// body matches what spike-iframe used; the targetOrigin is templated in
/// (`'*'` in default dev, the configured `parent_origin` in production).
fn probe_js(target_origin: &str) -> String {
    // JSON-encode so quotes/backslashes in a real origin can't break out.
    let target_lit = serde_json::to_string(target_origin).unwrap_or_else(|_| "\"*\"".to_string());
    format!(
        r#"// kb iframe probe — runs inside artifact subdomain
(function() {{
  const TARGET = {target_lit};
  // Dev default (`TARGET === '*'`): the immediate parent's origin is known in
  // Chromium/Safari via ancestorOrigins - post to it, never to '*'. Firefox
  // has no ancestorOrigins, so it alone keeps '*' (frame-ancestors still
  // limits who can be the parent).
  const SEND = (TARGET === '*' && location.ancestorOrigins && location.ancestorOrigins.length) ? location.ancestorOrigins[0] : TARGET;
  const origin = window.location.origin;
  function report(check, ok, detail) {{
    try {{
      window.parent.postMessage({{ kind: 'kb-probe', origin, check, ok, detail }}, SEND);
    }} catch (e) {{}}
  }}
  // 1. localStorage write
  try {{
    const key = 'kb-probe-' + Date.now();
    localStorage.setItem(key, 'hello');
    report('localStorage', true, key);
  }} catch (e) {{
    report('localStorage', false, String(e));
  }}
  // 2. parent.document access (must throw SecurityError)
  try {{
    void window.parent.document.body;
    report('cross_origin_parent_doc_access', false, 'unexpectedly readable');
  }} catch (e) {{
    report('cross_origin_parent_doc_access', true, 'SecurityError as expected');
  }}
  // 3. Notify the parent SPA of the current sub-page so multi-page
  // artifacts reflect internal navigation in the outer URL. Skip '/'
  // so the entrypoint never clobbers a path the parent already trusts.
  try {{
    var path = window.location.pathname;
    if (path && path !== '/') {{
      window.parent.postMessage({{
        kind: 'pm:page',
        label: path.replace(/^\//, ''),
        src: path
      }}, SEND);
    }}
  }} catch (e) {{}}
}})();
"#
    )
}

/// v0.6+ H3 — scroll-reporter runtime. Inlined like `probe_js` so it
/// works without an SPA build. Two responsibilities:
///
/// 1. Listen for window `scroll`, debounce 500ms, post `kb:scroll` to
///    parent with the current `y` and the document's `scrollMax`. The
///    SPA throttles its server POSTs separately (debounced 1s) so
///    we're not aiming for low-latency here — just "captures the
///    settled position after the user stops".
///
/// 2. Listen for `message` from the parent; on `{kind:'kb:scroll-to', y}`,
///    call `scrollTo` inside a `requestAnimationFrame` so layout has
///    settled before the jump. The parent waits for the
///    `kb-probe` ready ping before posting, and the probe is injected after
///    this script, so the listener is there when the answer comes.
///
/// 3. Say when the end of the document was in view (`reached_end` in
///    `kb:reading`, sticky). Scrolling to the end is enough. Where the reader
///    did not scroll (a document of one screen, or the page as `resume` put
///    it) the end being visible proves nothing, so half the reading time of
///    the text must have passed first, at most 20 s, and the last heading
///    must be visible: a slide deck shows one of many screens.
///
/// The words of a section are counted like `kb_core::reader_pages` does: the
/// texts from its heading (included) to the next one, so that the website and
/// the reader surface agree on a percentage.
///
/// `resume` on `kb:scroll-to-id` is the parent continuing at the stored
/// place. It never moves a page the reader has already scrolled, does nothing
/// for a section on the first half screen, and answers `kb:resumed` when the
/// page did move.
///
/// `target_origin` mirrors `probe_js`: `'*'` in default-dev,
/// `parent_origin` in production. Cross-origin enforcement also
/// happens on the parent (origin allow-listing in detail.tsx).
fn runtime_js(target_origin: &str) -> String {
    let target_lit = serde_json::to_string(target_origin).unwrap_or_else(|_| "\"*\"".to_string());
    format!(
        r#"// kb iframe runtime — scroll capture + resume + TOC mini-spy (P3)
(function() {{
  const TARGET = {target_lit};
  // Dev default (`TARGET === '*'`): the immediate parent's origin is known in
  // Chromium/Safari via ancestorOrigins - post to it, never to '*'. Firefox
  // has no ancestorOrigins, so it alone keeps '*' (frame-ancestors still
  // limits who can be the parent).
  const SEND = (TARGET === '*' && location.ancestorOrigins && location.ancestorOrigins.length) ? location.ancestorOrigins[0] : TARGET;
  let timer = null;
  function snapshot() {{
    const y = window.scrollY || document.documentElement.scrollTop || 0;
    const max = Math.max(
      document.documentElement.scrollHeight || 0,
      (document.body && document.body.scrollHeight) || 0
    );
    try {{
      window.parent.postMessage({{ kind: 'kb:scroll', y: y, max: max }}, SEND);
    }} catch (e) {{}}
  }}
  // v0.12 P3 — emit a TOC of the artifact's headings + an active-
  // section indicator as the user scrolls. The SPA renders a tiny
  // mini-spy on the iframe overlay; click → posts 'kb:scroll-to-id'
  // back here to scroll the iframe.
  let toc = [];
  function buildToc() {{
    const out = [];
    const hs = document.querySelectorAll('h1, h2, h3');
    for (const h of hs) {{
      const text = (h.textContent || '').trim();
      if (!text) continue;
      // Ensure each heading has an id so kb:scroll-to-id works.
      if (!h.id) {{
        const slug = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/(^-|-$)/g, '');
        h.id = 'kb-h-' + (slug || ('h' + out.length));
      }}
      out.push({{
        id: h.id,
        text: text.length > 60 ? text.slice(0, 57) + '…' : text,
        level: Number(h.tagName.slice(1)) || 1,
        top: h.offsetTop,
      }});
    }}
    toc = out;
    buildMeta();
    try {{
      window.parent.postMessage({{ kind: 'kb:toc', toc: out }}, SEND);
    }} catch (e) {{}}
  }}
  function activeSectionId() {{
    if (toc.length === 0) return null;
    const y = (window.scrollY || 0) + 80;
    let cur = toc[0].id;
    for (const h of toc) {{
      if (h.top <= y) cur = h.id;
      else break;
    }}
    return cur;
  }}
  let lastActive = null;
  function emitActive() {{
    const id = activeSectionId();
    if (id && id !== lastActive) {{
      lastActive = id;
      onSectionChange(id);
      try {{
        window.parent.postMessage({{ kind: 'kb:section', id: id }}, SEND);
      }} catch (e) {{}}
    }}
  }}
  // The heading the parent asked for, until it is reached: the request can be
  // here before buildToc gave the headings their ids.
  let wanted = null, loaded = false;
  function goToWanted() {{
    const el = wanted && document.getElementById(wanted.id);
    if (el) {{ jumpTo(el, wanted); wanted = null; }}
  }}
  function onScroll() {{
    wanted = null;
    if (hoverA) clearHover();
    rResume();
    if (timer) clearTimeout(timer);
    timer = setTimeout(function() {{
      snapshot(); emitActive();
      if (!eDone && atEnd()) snapshotReading();
    }}, 500);
  }}
  window.addEventListener('scroll', onScroll, {{ passive: true }});
  // The 500ms debounce above can leave the parent's last-known offset
  // stale by up to that much when the page goes away; flush one final
  // `kb:scroll` (and drop any live peek) on pagehide, mirroring the
  // reading tracker's own pagehide flush below.
  window.addEventListener('pagehide', function() {{ snapshot(); clearHover(); }});

  // --- RP-track reading capture: per-section dwell + active reading time.
  // Stopwatch-with-pause — credit elapsed active time to the CURRENT section
  // on every boundary (section change, tab hidden, idle, pagehide), never
  // while paused. Values are CUMULATIVE per visit; the parent POSTs them to
  // /history/reading and the server max-merges. On a 30-min resume the parent
  // seeds us via 'kb:reading-seed' so the cumulative counters never regress.
  // Cross-origin: we can only postMessage the parent (it owns the POST and
  // the reliable final flush on iframe unmount). The full TOC is reported
  // every beacon (untouched sections at dwell 0 / enters 0) so the summary
  // can mark sections Unseen, not just rank the ones that were touched.
  var R_IDLE_MS = 30000, R_FLUSH_MS = 5000;
  var rDwell = Object.create(null);   // section_id -> cumulative active ms
  var rEnters = Object.create(null);  // section_id -> enter count
  var rMeta = Object.create(null);    // section_id -> {{idx,text,level,words,content_px}}
  var rActiveMs = 0;                  // cumulative active ms this visit
  var rCur = null;                    // current section id (the stop-point)
  var rTick = null;                   // ms at last accrual; null = paused
  var rIdleTimer = null, rSeeded = false;
  function rAccrue() {{
    if (rTick === null || document.hidden) return;
    var dt = Date.now() - rTick;
    if (dt > 0) {{
      if (rCur) rDwell[rCur] = (rDwell[rCur] || 0) + dt;
      rActiveMs += dt;
    }}
    rTick = Date.now();
  }}
  function rPause() {{ rAccrue(); rTick = null; }}
  function rResume() {{
    if (rTick === null && !document.hidden) rTick = Date.now();
    if (rIdleTimer) clearTimeout(rIdleTimer);
    rIdleTimer = setTimeout(rPause, R_IDLE_MS);
  }}
  function onSectionChange(id) {{
    rAccrue();                         // credit elapsed to the OLD section first
    rCur = id;
    if (id) rEnters[id] = (rEnters[id] || 0) + 1;
    if (rTick === null && !document.hidden) rTick = Date.now();
  }}
  function rWordsBetween(id, nextId) {{
    var el = document.getElementById(id);
    if (!el) return 0;
    var stop = nextId ? document.getElementById(nextId) : null;
    var words = 0, node, walk = document.createTreeWalker(document.body, 4);
    walk.currentNode = el;
    while ((node = walk.nextNode()) && !(stop && stop.contains(node))) {{
      var t = node.data.trim();
      if (t && !node.parentNode.closest('script,style,noscript')) words += t.split(/\s+/).length;
    }}
    return words;
  }}
  function buildMeta() {{               // recomputed each buildToc (content_px settles on `load`)
    var docMax = Math.max(
      document.documentElement.scrollHeight || 0,
      (document.body && document.body.scrollHeight) || 0
    );
    for (var i = 0; i < toc.length; i++) {{
      var h = toc[i], next = toc[i + 1];
      var px = (next ? next.top : docMax) - h.top;
      var prev = rMeta[h.id];
      rMeta[h.id] = {{
        idx: i, text: h.text, level: h.level,
        words: (prev && prev.words) || rWordsBetween(h.id, next && next.id),
        content_px: px > 0 ? px : 0
      }};
    }}
  }}
  var eDone = false, eY = 0, eBase = 0, eWords = -1;   // see runtime_js (3.)
  function atEnd() {{
    var d = document.documentElement, b = document.body, h = window.innerHeight, y = window.scrollY;
    if (eDone || !b || !h) return eDone;
    if (y + h < Math.max(d.scrollHeight, b.scrollHeight) - 48) return false;
    if (Math.abs(y - eY) < 2) {{
      var n = toc.length && document.getElementById(toc[toc.length - 1].id);
      var r = n && n.getBoundingClientRect();
      if (r && (!r.height || r.top > h)) return false;
      if (eWords < 0) eWords = (b.innerText || '').split(/\s+/).length;
      if (rActiveMs - eBase < Math.min(1000 + eWords * 150, 20000)) return false;
    }}
    return (eDone = true);
  }}
  function snapshotReading() {{
    rAccrue();                         // settle the current section before reporting
    var sections = [];
    for (var id in rMeta) {{
      var m = rMeta[id];
      sections.push({{
        id: id, idx: m.idx, text: m.text, level: m.level,
        words: m.words || 0, content_px: m.content_px || 0,
        dwell_ms: Math.round(rDwell[id] || 0), enters: rEnters[id] || 0
      }});
    }}
    try {{
      window.parent.postMessage({{
        kind: 'kb:reading', sections: sections,
        active_ms: Math.round(rActiveMs), last_section: rCur, reached_end: atEnd()
      }}, SEND);
    }} catch (e) {{}}
  }}
  ['mousemove', 'keydown', 'pointerdown', 'wheel', 'touchstart'].forEach(function(t) {{
    window.addEventListener(t, rResume, {{ passive: true }});
  }});
  document.addEventListener('visibilitychange', function() {{
    if (document.hidden) {{ rPause(); snapshotReading(); }}   // primary flush
    else rResume();
  }});
  window.addEventListener('pagehide', function() {{ rPause(); snapshotReading(); }}); // best-effort
  setInterval(function() {{
    if (rTick !== null && !document.hidden) snapshotReading();
  }}, R_FLUSH_MS);
  // Build the TOC after a frame so most styles + image-driven offsets
  // have settled. A second emit on `load` covers late layout.
  if (document.readyState === 'loading') {{
    document.addEventListener('DOMContentLoaded', function() {{
      requestAnimationFrame(function() {{ buildToc(); emitActive(); goToWanted(); }});
    }});
  }} else {{
    requestAnimationFrame(function() {{ buildToc(); emitActive(); goToWanted(); }});
  }}
  window.addEventListener('load', function() {{
    buildToc(); emitActive(); goToWanted();
    loaded = true;
    wanted = null;
    if (!toc.length) rResume();        // no section starts the clock
  }});

  function jumpTo(el, to) {{
    requestAnimationFrame(function() {{
      if (to.resume) {{
        if (window.scrollY > 1 || el.getBoundingClientRect().top < window.innerHeight / 2) return;
        el.scrollIntoView({{ behavior: 'instant', block: 'start' }});
        eY = window.scrollY; eBase = rActiveMs;
        window.parent.postMessage({{ kind: 'kb:resumed', id: to.id }}, SEND);
        return;
      }}
      try {{
        el.scrollIntoView({{ behavior: 'smooth', block: 'start' }});
      }} catch (e) {{
        window.scrollTo(0, el.offsetTop || 0);
      }}
      // RLs1 — arrival flash (`?sec=` links, reading-list hops): an amber
      // wash and a left bar, held 600 ms, then faded. It leaves no CSS and
      // no DOM state behind.
      if (to.flash && el.animate) {{
        try {{
          el.animate(
            [
              {{ backgroundColor: 'rgba(255, 200, 87, 0.30)',
                 boxShadow: '-4px 0 0 0 rgba(255, 200, 87, 0.9)' }},
              {{ backgroundColor: 'rgba(255, 200, 87, 0.30)',
                 boxShadow: '-4px 0 0 0 rgba(255, 200, 87, 0.9)',
                 offset: 0.35 }},
              {{ backgroundColor: 'transparent', boxShadow: 'none' }}
            ],
            {{ duration: 1800, easing: 'ease-out' }}
          );
        }} catch (e) {{ /* Web Animations unavailable — scroll alone is fine */ }}
      }}
    }});
  }}

  // Listen for parent's scroll-to resume message. requestAnimationFrame
  // defers one frame so layout has settled before scrollTo (the iframe
  // may not have hit its final scrollHeight at message-arrival time).
  window.addEventListener('message', function(ev) {{
    const data = ev && ev.data;
    if (!data) return;
    if (data.kind === 'kb:scroll-to') {{
      const y = Number(data.y);
      if (!(y >= 0)) return;
      requestAnimationFrame(function() {{
        try {{ window.scrollTo({{ top: y }}); }} catch (e) {{ window.scrollTo(0, y); }}
      }});
      return;
    }}
    if (data.kind === 'kb:scroll-to-id') {{
      wanted = {{ id: String(data.id || ''), resume: data.resume, flash: data.flash }};
      goToWanted();
      if (loaded) wanted = null;
      return;
    }}
    // RP-track seed-on-open (F6): restore the visit's prior cumulative
    // reading state once, so beacons stay monotonic across a 30-min resume.
    if (data.kind === 'kb:reading-seed') {{
      if (rSeeded) return;
      rSeeded = true;
      rActiveMs = Number(data.active_ms) || 0;
      if (data.last_section) rCur = String(data.last_section);
      var ss = data.sections || [];
      for (var i = 0; i < ss.length; i++) {{
        var s = ss[i];
        if (!s || !s.id) continue;
        rDwell[s.id] = Number(s.dwell_ms) || 0;
        rEnters[s.id] = Number(s.enters) || 0;
      }}
      return;
    }}
  }});

  // --- READ1: parent-requested reading layer (kb:read) -------------------
  // CSS-only and reversible: one <style id="kb-read-style"> whose text is the
  // daemon's own /_kb/reading.css, plus a data-kb-read attribute on <html>.
  // Nothing is read from the message beyond two validated flags, and no DOM
  // node or text is rewritten, so #6 anchors (body-rooted cssPath + text
  // snippets) stay valid. Inert until the parent posts kb:read.
  var READ_CSS = null;               // cached /_kb/reading.css text
  var READ_SEQ = 0;                  // latest kb:read request; stale fetches drop out
  var READ_OPTED_OUT = null;         // cached author opt-out (meta is static)
  var READ_STYLE_ID = 'kb-read-style';
  // The daemon styled this page at serve time (style + data-kb-read="auto" are
  // already present when the runtime starts). Such a page is never re-judged by
  // readUnsuitable() when `r` turns the sheet back on.
  var READ_SERVED = !!document.getElementById(READ_STYLE_ID) &&
    document.documentElement.getAttribute('data-kb-read') === 'auto';
  function readOptedOut() {{
    if (READ_OPTED_OUT === null) {{
      READ_OPTED_OUT = !!document.querySelector('meta[name="kb-reading"][content="off"]');
    }}
    return READ_OPTED_OUT;
  }}
  function readAck(state, why) {{
    var m = {{ kind: 'kb:read-state', state: state }};
    if (why) m.why = why;
    try {{
      window.parent.postMessage(m, SEND);
    }} catch (e) {{}}
  }}
  // kb's own output that already carries the house voice: a Markdown page
  // (body.kb-md-prose) or a rendered session (its own light/dark pair). The
  // runtime never layers a second sheet over them. A page the daemon styled at
  // serve time is covered by the idempotent branch in onReadMessage (the
  // style element already exists), so `r` toggles that one sheet off and on.
  function readHouse() {{
    var b = document.body;
    return !!(b && (b.classList.contains('kb-md-prose') || document.querySelector('main.ses-flow')));
  }}
  function readUnsuitable() {{
    if (readOptedOut()) return 'author';
    var body = document.body;
    if (!body) return 'short';
    var root = document.documentElement;
    var total = Math.max(1, (root.scrollWidth || 0) * (root.scrollHeight || 0));
    var media = 0;
    var els = body.querySelectorAll('img, video, canvas, svg, iframe, object, embed');
    for (var i = 0; i < els.length; i++) {{
      var r = els[i].getBoundingClientRect();
      media += Math.max(0, r.width) * Math.max(0, r.height);
    }}
    if (readHouse()) return 'house';
    var ratio = media / total;
    if (ratio > 0.5) return 'media';
    var text = (body.innerText || '').trim();
    if (text.length < 400 && ratio > 0.2) return 'short';
    return '';
  }}
  function readTopBlock() {{
    var el = document.elementFromPoint(20, 8);
    while (el && el !== document.body && el !== document.documentElement) {{
      var d = getComputedStyle(el).display;
      if (d === 'block' || d === 'list-item' || d === 'table' || d === 'flex' || d === 'grid') break;
      el = el.parentElement;
    }}
    if (!el || el === document.body || el === document.documentElement) return null;
    return {{ el: el, top: el.getBoundingClientRect().top }};
  }}
  function readSettle(pin) {{
    try {{
      if (pin) {{
        var dy = pin.el.getBoundingClientRect().top - pin.top;
        if (dy) window.scrollBy(0, dy);
      }}
    }} catch (e) {{}}
    buildToc();
    emitActive();
  }}
  function readOff(pin) {{
    var st = document.getElementById(READ_STYLE_ID);
    if (st && st.parentNode) st.parentNode.removeChild(st);
    document.documentElement.removeAttribute('data-kb-read');
    readSettle(pin);
    readAck('off');
  }}
  function readOn(scheme, pin) {{
    var root = document.documentElement;
    var st = document.getElementById(READ_STYLE_ID);
    if (!st) {{
      st = document.createElement('style');
      st.id = READ_STYLE_ID;
      st.textContent = READ_CSS;
      (document.head || root).appendChild(st);
    }}
    root.setAttribute('data-kb-read', scheme);
    var mw = '';
    try {{ mw = getComputedStyle(document.body).maxWidth; }} catch (e) {{}}
    if (!mw || mw === 'none') {{
      var bad = document.getElementById(READ_STYLE_ID);
      if (bad && bad.parentNode) bad.parentNode.removeChild(bad);
      root.removeAttribute('data-kb-read');
      readAck('unsuitable', 'load');
      return;
    }}
    readSettle(pin);
    readAck('on');
  }}
  function onReadMessage(ev) {{
    if (!ev || ev.source !== window.parent) return;
    if (TARGET !== '*' && ev.origin !== TARGET) return;
    var data = ev.data;
    if (!data || data.kind !== 'kb:read') return;
    var seq = ++READ_SEQ;
    var on = !!data.on;
    var scheme = data.scheme === 'dark' ? 'dark' : 'light';
    var pin = readTopBlock();
    if (!on) {{ readOff(pin); return; }}
    var root = document.documentElement;
    if (document.getElementById(READ_STYLE_ID)) {{   // idempotent: scheme only
      root.setAttribute('data-kb-read', scheme);
      readAck('on');
      return;
    }}
    var why = READ_SERVED ? (readOptedOut() ? 'author' : '') : readUnsuitable();
    if (why) {{
      // A Markdown page owns its palette; let it follow the SPA's scheme.
      if (why === 'house' && document.body.classList.contains('kb-md-prose')) {{
        root.setAttribute('data-kb-read', scheme);
      }}
      readAck('unsuitable', why);
      return;
    }}
    if (READ_CSS !== null) {{ readOn(scheme, pin); return; }}
    var failed = function() {{ if (seq === READ_SEQ) readAck('unsuitable', 'load'); }};
    try {{
      fetch('/_kb/reading.css', {{ credentials: 'omit' }}).then(function(r) {{
        if (!r.ok) throw new Error('status');
        return r.text();
      }}).then(function(css) {{
        if (!css) {{ failed(); return; }}
        READ_CSS = css;
        if (seq !== READ_SEQ) return;   // a newer kb:read superseded this one
        readOn(scheme, readTopBlock());
      }}).catch(failed);
    }} catch (e) {{ failed(); }}
  }}
  window.addEventListener('message', onReadMessage);
  // Key-forward lane: a bare reader key pressed while the iframe holds focus
  // goes to the parent, which whitelists it and runs its own handler. Closed
  // list, passive, bubble phase, never preventDefault. Only `r` (the reading
  // toggle) is silenced by the author's opt-out.
  var FWD_KEYS = ['r', 'o', 'b', '[', ']', 'n', 'p', 'u', 'x'];
  document.addEventListener('keydown', function(e) {{
    if (FWD_KEYS.indexOf(e.key) < 0) return;
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    if (e.isComposing || e.defaultPrevented) return;
    var t = e.target;
    var tag = t && t.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (t && t.isContentEditable)) return;
    if (e.key === 'r' && readOptedOut()) return;
    try {{
      window.parent.postMessage({{ kind: 'kb:key', key: e.key }}, SEND);
    }} catch (err) {{}}
  }}, {{ passive: true }});
  function readReady() {{
    try {{
      window.parent.postMessage({{ kind: 'kb:read-ready' }}, SEND);
    }} catch (e) {{}}
    // A page the daemon already styled is visibly ON: say so (after the
    // ready, which resets the parent's per-document state) so the More-menu
    // row and the next `r` start from the truth instead of 'unknown'.
    if (READ_SERVED && document.getElementById(READ_STYLE_ID) && !readOptedOut()) readAck('on');
  }}
  if (document.readyState === 'loading') {{
    document.addEventListener('DOMContentLoaded', readReady);
  }} else {{
    readReady();
  }}

  // Link-peek relay — a delegated mouseover/mouseout pair reports the
  // anchor under the pointer to the parent, which owns every decision
  // about what is peekable (this side stays dumb: no href-shape
  // filtering). `rect` is in iframe-viewport coords; the parent offsets
  // it by the frame's own box.
  var hoverA = null;
  function clearHover() {{
    if (!hoverA) return;
    hoverA = null;
    try {{
      window.parent.postMessage({{ kind: 'kb:link-clear' }}, SEND);
    }} catch (e) {{}}
  }}
  document.addEventListener('mouseover', function(e) {{
    try {{
      var a = e.target && e.target.closest && e.target.closest('a[href]');
      if (!a || a === hoverA) return;
      var url;
      try {{ url = new URL(a.href, location.href); }} catch (err) {{ return; }}
      var r = a.getBoundingClientRect();
      var text = (a.textContent || '').trim();
      if (text.length > 120) text = text.slice(0, 120);
      hoverA = a;
      window.parent.postMessage({{
        kind: 'kb:link-hover',
        href: url.href,
        rect: {{ x: r.left, y: r.top, w: r.width, h: r.height }},
        text: text
      }}, SEND);
    }} catch (err) {{}}
  }});
  document.addEventListener('mouseout', function(e) {{
    try {{
      if (!hoverA) return;
      var t = e.target;
      if (t !== hoverA && !(t && hoverA.contains && hoverA.contains(t))) return;
      var to = e.relatedTarget;
      if (to && hoverA.contains && hoverA.contains(to)) return;   // still inside
      clearHover();
    }} catch (err) {{}}
  }});

  // Artifact-shaped CROSS-origin links: a sibling artifact's own
  // subdomain (same host remainder, different first label — derived from
  // `location.host` at runtime so the configured `artifact_host_suffix`
  // is never hardcoded here, #7) or an SPA permalink `/a/<kb>/<rel>`.
  // Left to the browser these navigate the iframe out from under the
  // parent, desyncing every piece of SPA chrome; relayed as
  // `kb:link-open` the parent routes them like any other artifact open.
  // A permalink MUST be relayed whenever the parent's origin is known: the
  // SPA refuses to be framed, so a native navigation would end on the
  // browser's error page inside this iframe.
  var HOST_REM = (function() {{
    try {{
      var d = location.host.indexOf('.');
      return d > 0 ? location.host.slice(d) : '';
    }} catch (e) {{ return ''; }}
  }})();
  function isArtifactSubdomain(url) {{
    if (!HOST_REM || url.host === location.host) return false;
    var d = url.host.indexOf('.');
    return d > 0 && url.host.slice(d) === HOST_REM;
  }}
  // The parent's origin for that decision. Without ancestorOrigins the
  // referrer names it: the SPA sets no referrer policy, so the first page of
  // the frame gets the SPA's origin. It names something else after a
  // navigation inside the frame, so it is a hint for this one test and never
  // a postMessage target: a wrong one could only drop messages.
  var PARENT = SEND;
  if (PARENT === '*' && window.parent !== window) {{
    try {{
      var ref = new URL(document.referrer).origin;
      if (ref !== location.origin) PARENT = ref;
    }} catch (e) {{}}
  }}
  function isSpaPermalink(url) {{
    if (!/^\/a\/[^/]+\/.+/.test(url.pathname)) return false;
    if (url.origin === location.origin) return true;
    return PARENT !== '*' && url.origin === PARENT;   // unknown parent -> native
  }}

  // kb back-button fix (A1) — a cross-artifact link makes THIS iframe do a
  // real PUSH navigation to the server trampoline, which pollutes the
  // browser's joint session history (the classic iframe back-trap: pressing
  // Back then walks the iframe's internal stack instead of the parent's
  // per-artifact route entries, often landing on the gallery). The sandbox
  // has no `allow-top-navigation`, so a SAME-FRAME `location.replace` is
  // allowed and REPLACES the iframe entry instead of pushing — the
  // trampoline -> `open-artifact` -> parent push (detail.tsx) then yields
  // exactly one clean browser-history entry per artifact, and the iframe is
  // re-keyed per id so no stale trampoline is restored. Bubble phase (not
  // capture) so an artifact's own click handler can preventDefault first
  // and keep custom navigation; hash-only links scroll natively;
  // modified / _blank / cross-origin clicks are left untouched (the
  // allow-popups-to-escape-sandbox + top-level bounce path is unchanged).
  document.addEventListener('click', function(e) {{
    if (e.defaultPrevented || e.button !== 0) return;
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    var a = e.target && e.target.closest && e.target.closest('a[href]');
    if (!a) return;
    var tgt = a.getAttribute('target');
    if (tgt && tgt !== '_self') return;
    if (a.hasAttribute('download')) return;
    var url;
    try {{ url = new URL(a.href, location.href); }} catch (err) {{ return; }}
    // A link to THIS very document (a bare '#hash', or the page itself) is
    // never a cross-document open — checked BEFORE the artifact-shape relay
    // below, not only in the same-origin block further down. An artifact
    // whose own served path happens to match the SPA permalink shape
    // (`/a/<kb>/<rel>` — reachable once the same-origin branch below has
    // taken the frame to a nested page) would otherwise have its internal
    // anchors relayed out as `kb:link-open` and lose native hash scrolling.
    var samePage = url.origin === location.origin
      && url.pathname === location.pathname
      && url.search === location.search;
    if (!samePage && (isArtifactSubdomain(url) || isSpaPermalink(url))) {{
      e.preventDefault();
      snapshot();                                      // true leave-point
      try {{
        window.parent.postMessage({{ kind: 'kb:link-open', href: url.href }}, SEND);
      }} catch (err) {{}}
      return;
    }}
    if (url.origin !== location.origin) return;        // external -> native
    if (url.href === location.href) return;            // self / empty href
    // pure same-page #hash -> let the browser scroll natively
    if (samePage && url.hash) return;
    e.preventDefault();
    snapshot();                                        // true leave-point
    try {{ location.replace(url.href); }} catch (err) {{ location.href = url.href; }}
  }});

  // --- IDEA6: the citation is the door (see runtime_doors.js) ------------
{DOORS_JS}
  kbInstallCodeDoors(TARGET);
}})();
"#
    )
}

pub async fn serve(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
) -> Response<Body> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(host_id) = parse_artifact_host_id(host, &state.origin.artifact_host_suffix) else {
        return (StatusCode::NOT_FOUND, "not an artifact subdomain").into_response();
    };

    let raw_path = uri.path();
    if raw_path == PROBE_PATH {
        let target = postmessage_target(&state.origin);
        let mut resp = (StatusCode::OK, probe_js(target)).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        );
        return with_artifact_csp(resp, &state.origin);
    }
    if raw_path == RUNTIME_PATH {
        let target = postmessage_target(&state.origin);
        let mut resp = (StatusCode::OK, runtime_js(target)).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        );
        return with_artifact_csp(resp, &state.origin);
    }
    if raw_path == ANNOTATE_PATH {
        return with_artifact_csp(serve_annotate_js(&state), &state.origin);
    }
    if raw_path == READING_CSS_PATH {
        return with_artifact_csp(serve_reading_css(&headers), &state.origin);
    }
    if let Some(name) = raw_path.strip_prefix(FONTS_PATH_PREFIX) {
        return with_artifact_csp(serve_house_font(&state, name), &state.origin);
    }

    // Resolve the file. For `/`, use `<id>.html`. For other paths, use the
    // path relative to the kb source folder. Path traversal is blocked by
    // canonicalising against the source root.
    //
    // Multi-kb dispatch: a BARE artifact subdomain doesn't encode the kb
    // name, only the id — `resolve_artifact_kb` walks the BTreeMap of kbs
    // (deterministic alphabetical order) and returns the first one whose
    // storage owns the (path-based) artifact id, OR — for legacy
    // file-stem ids — whose source tree contains `<id>.html`. Without
    // this, picking an arbitrary kb via `kbs.values().next()`
    // mis-resolves every artifact owned by the other kb. Pre-v0.7 bug. A
    // QUALIFIED subdomain (`{kb_enc}--{id}`, ARTIFACT HOST GRAMMAR v2)
    // names its kb explicitly — this disambiguates the case two kbs share
    // a source-relative path (and so hash to the SAME id): the bare-id
    // walk above would always pick the alphabetically-first owner for
    // every colliding id, silently mis-serving every other kb's copy.
    let Some((ctx, root_resolved, artifact_id)) = resolve_artifact_kb(&state, &host_id).await
    else {
        return (StatusCode::NOT_FOUND, "artifact not found").into_response();
    };
    let artifact_id = artifact_id.as_str();

    // `ctx.source_path` is already canonicalised once at daemon bring-up
    // (invariant #27; lib.rs canonicalises `kb_section.path`), so it IS the
    // canonical source root. No per-request `canonicalize()` syscall on this
    // hot path (every iframe + sibling-asset GET).
    let source_root = ctx.source_path.clone();

    // For path-id subdomains, `resolve_artifact_kb` returns the
    // resolved file path; use its parent as `asset_base` so sibling-asset
    // requests on the same subdomain resolve relative to the entrypoint's
    // own directory rather than the kb root. Without this, an artifact at
    // `<root>/foo/index.html` referencing `_assets/x.css` would 404 (the
    // daemon would look under `<root>/_assets/x.css`).
    let entry = root_resolved.clone();
    let asset_base: PathBuf = match root_resolved.as_ref() {
        Some(p) => p
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| source_root.clone()),
        None => source_root.clone(),
    };

    let resolved = if raw_path == "/" {
        match root_resolved {
            Some(p) => p,
            None => {
                let candidate = asset_base.join(format!("{artifact_id}.html"));
                match candidate.canonicalize() {
                    Ok(p) => p,
                    Err(_) => {
                        return (StatusCode::NOT_FOUND, "artifact not found").into_response();
                    }
                }
            }
        }
    } else {
        let rel = raw_path.trim_start_matches('/');
        // Walk up from asset_base toward source_root, probing each
        // level for `rel`. First hit wins so a nearer `_assets/`
        // shadows a further-up one — matches author intent for
        // shared assets in the nearest ancestor folder, and lets a
        // chapter at depth ≥ 2 (e.g. `foo/steps/INDEX.html` with
        // `<link href="_assets/x.css">`) pick up `foo/_assets/x.css`.
        // Ok-but-escape at any level is rejected as path traversal
        // (matches the `escape.txt` regression test at every depth);
        // Err (no file at this level) walks to the parent. The
        // `starts_with(&source_root)` guard stays the trust boundary
        // — walk-up only changes WHERE the resolver looks, never
        // WHAT is reachable beyond source_root. A file this host does not
        // serve (`is_servable`) walks on exactly like a missing one, and so
        // does a hidden link out of the root: the 400 would confirm it.
        let mut probe = asset_base.clone();
        let canon = loop {
            match probe.join(rel).canonicalize() {
                Ok(p)
                    if !p.starts_with(&source_root)
                        && !reaches_hidden(Path::new(rel), Path::new("")) =>
                {
                    let err = kb_core::Error::BadRequest("path traversal".into());
                    return error_to_problem_json(&err);
                }
                Ok(p) if is_servable(&p, entry.as_deref(), ctx) => break p,
                Ok(_) | Err(_) => {}
            }
            if probe == source_root {
                return (StatusCode::NOT_FOUND, "artifact not found").into_response();
            }
            match probe.parent() {
                Some(p) => probe = p.to_path_buf(),
                None => {
                    return (StatusCode::NOT_FOUND, "artifact not found").into_response();
                }
            }
        };
        // Whichever branch produced `canon`, check whether the file is
        // itself a DIFFERENT indexed artifact. If so, bubble navigation
        // up to the parent SPA via a trampoline that postMessages
        // `open-artifact` — the iframe re-mounts at the target's own
        // subdomain so origin isolation is preserved. Skipping this
        // check on the asset_base branch was the cohabiting-siblings
        // bug: a same-folder link to another indexed artifact would be
        // served normally, the probe would fire `pm:page`, and the
        // parent SPA would mis-route the URL to `?p=<sibling>` of the
        // *current* artifact instead of switching subdomains.
        // Errors from `get_by_source_path` fall through to serve the
        // file (matches pre-fix behaviour on the fallback branch — a
        // storage hiccup shouldn't 5xx a static asset).
        let path_str = canon.to_string_lossy().to_string();
        if let Ok(Some(target)) = ctx.storage.get_by_source_path(path_str).await {
            if target.id != artifact_id {
                let target_rel = kb_core::paths::doc_rel_path(&target.path, &source_root);
                return trampoline_response(&ctx.kb_name, &target.id, &target_rel, &state.origin);
            }
        }
        canon
    };
    if !resolved.starts_with(&source_root) {
        let err = kb_core::Error::BadRequest("path traversal".into());
        return error_to_problem_json(&err);
    }
    // FXUP — a stored terminal-upload original (`*.kbblob`) is operator
    // bytes with a sender-controlled type: never serve it on an artifact
    // origin, via the entry or the sibling-asset walk. The same 404 body as
    // a missing file, so there is no existence oracle. `is_servable` again:
    // the entry file did not go through the walk above.
    if is_kbblob(&resolved) || !is_servable(&resolved, entry.as_deref(), ctx) {
        return (StatusCode::NOT_FOUND, "artifact not found").into_response();
    }

    // OL TIME2 — `?at=<unix>` on the ENTRY file serves the body as it stood
    // (nearest-prior through the same `memento_for` the versions route uses),
    // pushed through TODAY'S pipeline below. Sibling assets and sub-pages are
    // never time-travelled (they resolve to today's siblings, as the reader's
    // caption says). A historical render is NOT a read: this handler writes
    // no history row and no reading progress for any request, and the SPA
    // suppresses its visit beacons for an `?at=` pane.
    let as_of_at = if raw_path == "/" {
        match requested_as_of(&uri) {
            Ok(v) => v,
            Err(e) => return error_to_problem_json(&kb_core::Error::BadRequest(e)),
        }
    } else {
        None
    };
    let mut historical: Option<HistoricalRender> = None;
    let mut then_text: Option<String> = None;
    if let Some(at) = as_of_at {
        let is_transcript = matches!(
            ctx.storage.get_by_id(artifact_id.to_string()).await,
            Ok(Some(d)) if d.kb_category.as_deref() == Some("memory-session")
        );
        if is_transcript {
            // Transcripts are episodic memory (#11), not versioned documents.
            let err = kb_core::Error::NotFound(
                "transcripts are not versioned documents; there is no earlier body to open".into(),
            );
            return error_to_problem_json(&err);
        }
        match super::versions::as_of_body(ctx, &resolved, artifact_id, at).await {
            super::versions::AsOfBody::Working => {}
            super::versions::AsOfBody::Then {
                text,
                version,
                exact,
            } => {
                historical = Some(HistoricalRender {
                    at,
                    version_ts: version.ts_unix,
                    exact,
                });
                then_text = Some(text);
            }
            super::versions::AsOfBody::Unserved(note) => {
                return error_to_problem_json(&kb_core::Error::NotFound(note));
            }
        }
    }

    let content_type = super::guess_content_type(&resolved);
    // Markdown artifacts render to a full HTML page HERE — BEFORE the scrub —
    // so the inline `<template id="kb-prompt">` strip and the probe/runtime/
    // annotator injections all run over the SAME DOM the indexer saw. Markdown
    // is served ONLY from this CSP-wrapped, scrubbed `text/html` branch; it
    // never falls through to the raw-bytes branch below (we don't route it via
    // `guess_content_type`, which would label a mapped extension octet-stream).
    // SC5 — reads `ctx.ext_map` (the SAME per-kb resolved map `index_file` used
    // to pick the parse pipeline), not the hardcoded `.md`/`.markdown` extension
    // check: a `[indexer.indexable_extensions]` mapping (e.g. `txt = "markdown"`)
    // now renders here instead of falling through to raw bytes.
    let is_md = ctx.ext_map.is_markdown(&resolved);
    if is_md || content_type == "text/html; charset=utf-8" {
        let input = RenderInput {
            source: match then_text {
                Some(text) => RenderSource::Text(text),
                None => RenderSource::File(resolved.clone()),
            },
            is_md,
            raw: wants_raw(&uri),
            // Decided here, not in the blocking task: it needs the request's
            // headers.
            non_loopback: crate::scrub::looks_non_loopback(
                Some(peer.ip()),
                &headers,
                &state.origin.trusted_proxies.load(),
            ),
            outbound: ctx.outbound.clone(),
            kb_name: ctx.kb_name.clone(),
        };
        let injected = match render_off_worker(input).await {
            Ok(html) => html,
            Err(RenderError::Read(e)) => {
                return (StatusCode::NOT_FOUND, format!("read failed: {e}")).into_response();
            }
            Err(RenderError::NotUtf8) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, "non-utf8 artifact").into_response();
            }
            Err(RenderError::Failed(e)) => return error_to_problem_json(&e),
        };
        // Then, when the SPA toggled annotate mode, inject the v0.2 annotator
        // (data block + deferred script), after the runtime and the probe:
        // defer ordering preserves run order (runtime → probe → annotator).
        // A historical render never carries the annotator: anchors are
        // cssPath/snippet on the ORIGINAL DOM (#6), so a comment authored
        // against an old body would anchor to a DOM the file no longer has.
        let cm_on = historical.is_none() && wants_annotator(&uri);
        let with_annotator = if cm_on {
            match build_comments_payload(&state, ctx, artifact_id) {
                Ok(payload) => match inject_annotator(
                    &injected,
                    &payload,
                    ANNOTATE_PATH,
                    postmessage_target(&state.origin),
                ) {
                    Ok(s) => s,
                    Err(e) => return error_to_problem_json(&e),
                },
                Err(e) => return error_to_problem_json(&e),
            }
        } else {
            injected
        };

        // Top-level bounce: when this page is opened as its own tab (e.g.
        // ctrl/⌘/middle-click on a link inside an artifact iframe) rather
        // than embedded in the kb SPA, redirect to the kb wrapper so the
        // new tab gets chrome/comments/history. `window.top !== self`
        // skips it when framed; the `.artifacts.` referrer gate keeps
        // directly-typed / externally-shared raw artifact links raw. KB +
        // REL are templated raw and encoded in JS exactly like the SPA's
        // `artifactHref`, so the permalink matches what the SPA resolves.
        let rel = kb_core::paths::doc_rel_path(&resolved.to_string_lossy(), &source_root);
        let kb_json = script_literal(ctx.kb_name.as_str());
        let rel_json = script_literal(&rel);
        let spa_json = script_literal(spa_origin_lit(&state.origin));
        // A historical render opened as its own tab bounces to the wrapper
        // WITH its coordinate, so the new tab is the same moment in time.
        let at_query_json = script_literal(
            &historical
                .as_ref()
                .map(|h| format!("?at={}", h.at))
                .unwrap_or_default(),
        );
        let bounce_js = format!(
            "(function(){{\
               if(window.top!==window.self)return;\
               try{{var r=document.referrer;if(!r||new URL(r).hostname.indexOf('.artifacts.')<0)return;}}catch(e){{return;}}\
               var SPA={spa_json}||(location.protocol+'//'+location.host.replace(/^[^.]+\\.artifacts\\./,''));\
               var KB={kb_json},REL={rel_json};\
               location.replace(SPA+'/a/'+encodeURIComponent(KB)+'/'+REL.split('/').map(encodeURIComponent).join('/')+{at_query_json});\
             }})();"
        );
        let with_bounce = match inject_inline_head_script(&with_annotator, &bounce_js) {
            Ok(s) => s,
            Err(e) => return error_to_problem_json(&e),
        };

        let mut resp = (StatusCode::OK, with_bounce).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        resp.headers_mut().insert(
            "X-Kb-Artifact-Id",
            HeaderValue::from_str(artifact_id).unwrap_or(HeaderValue::from_static("?")),
        );
        // Cache headers: plain bytes vary on Accept/Cookie; ?cm=on
        // bytes additionally vary on Authorization (v0.4 B2 — prevents
        // a reverse proxy from leaking one user's comments to another)
        // and force private, no-store so no proxy ever caches the
        // user-specific comment payload.
        if let Some(h) = &historical {
            // The answer for a given `at` changes the moment the working
            // tree is rewritten or a newer snapshot lands, so it is never
            // cached; `Memento-Datetime` (RFC 7089) is the resolved
            // version's OWN datetime, not the requested one.
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            if let Some(v) = super::versions::http_date(h.version_ts) {
                resp.headers_mut().insert("memento-datetime", v);
            }
            if let Ok(v) = HeaderValue::from_str(if h.exact { "exact" } else { "nearest-prior" }) {
                resp.headers_mut().insert("x-kb-as-of-relation", v);
            }
            resp.headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept, Cookie"));
        } else if cm_on {
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            resp.headers_mut().insert(
                header::VARY,
                HeaderValue::from_static("Authorization, Accept, Cookie"),
            );
        } else {
            resp.headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept, Cookie"));
        }
        with_artifact_csp(resp, &state.origin)
    } else {
        let bytes = match then_text {
            Some(t) => t.into_bytes(),
            None => match tokio::fs::read(&resolved).await {
                Ok(b) => b,
                Err(e) => {
                    return (StatusCode::NOT_FOUND, format!("read failed: {e}")).into_response();
                }
            },
        };
        let mut resp = (StatusCode::OK, bytes).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_str(content_type)
                .unwrap_or(HeaderValue::from_static("application/octet-stream")),
        );
        with_artifact_csp(resp, &state.origin)
    }
}

/// Where the source of a render comes from.
enum RenderSource {
    File(PathBuf),
    /// An older version's text, already read (`?at=`).
    Text(String),
}

/// Everything [`render_entry`] needs, owned, so it can run on another thread.
/// Whatever depends on the request is decided before.
struct RenderInput {
    source: RenderSource,
    is_md: bool,
    /// `?raw=1`.
    raw: bool,
    /// The caller is not on loopback, so the page is scrubbed.
    non_loopback: bool,
    outbound: Option<Arc<OutboundCache>>,
    kb_name: KbName,
}

enum RenderError {
    Read(std::io::Error),
    NotUtf8,
    Failed(kb_core::Error),
}

/// [`render_entry`] off the async worker: a session capture is megabytes of
/// transcript to read, scrub and render, and the worker has other requests.
async fn render_off_worker(input: RenderInput) -> Result<String, RenderError> {
    match tokio::task::spawn_blocking(move || render_entry(input)).await {
        Ok(rendered) => rendered,
        Err(e) => {
            let e = anyhow::anyhow!("artifact render join failed: {e}");
            Err(RenderError::Failed(kb_core::Error::Internal(e)))
        }
    }
}

/// An HTML or Markdown page as the artifact host serves it, up to the probe
/// and the runtime. The order of the steps is load-bearing: the scrub runs
/// before anything is rendered from the page or added to it. Blocking.
fn render_entry(input: RenderInput) -> Result<String, RenderError> {
    let RenderInput {
        source,
        is_md,
        raw,
        non_loopback,
        outbound,
        kb_name,
    } = input;
    let bytes = match source {
        RenderSource::Text(text) => text.into_bytes(),
        RenderSource::File(path) => std::fs::read(path).map_err(RenderError::Read)?,
    };
    let src = std::str::from_utf8(&bytes).map_err(|_| RenderError::NotUtf8)?;
    let rendered_md: String;
    let html: &str = if is_md {
        // The page's own sheet, plus the house @font-face set - added HERE
        // (not in render_page) because its /_kb/fonts/ URLs only resolve on
        // an artifact host; shares and exports keep the plain page.
        rendered_md = kb_core::markdown::render_page(src).replacen(
            "</style>",
            &format!("{}</style>", kb_core::markdown::HOUSE_FONT_FACES),
            1,
        );
        &rendered_md
    } else {
        src
    };

    // v0.3 G3 — outbound scrubbing. Runs FIRST so probe/annotator
    // injection doesn't accidentally leak through to the scrubbed
    // bytes (the probe is dev infrastructure; we don't want it
    // stripped, but we DO want kb-prompt + PII gone before any
    // post-processing). Triggered only on non-loopback origins; what
    // runs is `outbound_html`'s decision (the per-kb outbound config,
    // plus the transcript floor for a session capture).
    let scrubbed: Cow<'_, str> = if non_loopback {
        outbound_html(html, outbound.as_deref())
    } else {
        Cow::Borrowed(html)
    };
    let scrubbed_html: &str = &scrubbed;

    // v0.14+ — captured Stop-hook transcripts (kb-category=memory-session)
    // are stored as raw JSONL wrapped in <pre> for losslessness. Apply
    // the session_render transform here so the reader gets structured
    // HTML (user/assistant cards, collapsible tool cards) instead of a
    // wall of JSON. Pure HTML→HTML; downstream probe/runtime/annotator
    // injections still apply.
    // A5 — `?raw=1` skips ONLY the session_render transform, serving the
    // (still-scrubbed) raw <pre> JSONL transcript. The scrub above already
    // ran, so raw NEVER bypasses the outbound kb-prompt strip (#5/#9).
    let rendered_owned: String;
    let working_html: &str = if raw {
        scrubbed_html
    } else {
        match kb_core::session_render::render_if_session(scrubbed_html, kb_name.as_str()) {
            Some(rendered) => {
                rendered_owned = rendered;
                &rendered_owned
            }
            None => scrubbed_html,
        }
    };

    // READ1b - a page with no voice of its own (every memory artifact)
    // gets kb's house reading sheet at serve time: head-only, source bytes
    // never rewritten, deterministic. Markdown and session renders carry
    // their own `<style>` and are skipped by construction, as is `?raw=1`.
    let house_owned: String;
    let working_html: &str = if is_md || raw {
        working_html
    } else {
        match kb_core::iframe::inject_house_voice(working_html, house_inline_css(), HOUSE_AUTO) {
            Ok(Some(styled)) => {
                house_owned = styled;
                &house_owned
            }
            Ok(None) => working_html,
            // Styling is decoration: a page the scanner cannot parse is
            // served as it is rather than refused.
            Err(e) => {
                tracing::warn!(error = %e, "house voice skipped: rewriter error");
                working_html
            }
        }
    };

    // The runtime goes before the probe. The parent answers the probe's
    // `kb-probe` at once (scroll place, `?sec=`, reading seed), and between
    // two deferred scripts the browser may handle messages: with the probe
    // first, an answer could arrive while nobody listened and was lost.
    let with_runtime = inject_script(working_html, RUNTIME_PATH).map_err(RenderError::Failed)?;
    inject_script(&with_runtime, PROBE_PATH).map_err(RenderError::Failed)
}

/// A JS string literal for an inline `<script>` ([`inline_script_json`]).
/// Serialising a `str` cannot fail; the fallback is the empty string.
fn script_literal(value: &str) -> String {
    inline_script_json(value).unwrap_or_else(|_| "\"\"".into())
}

/// What a caller that is not on loopback may read of one document's HTML: the
/// kb's `[outbound]` rules, and for a captured session transcript also the
/// secrets and entropy layers that `GET /api/sessions/{id}/raw` forces on the
/// same caller. The transcript layers need no `[outbound]` section.
///
/// The caller decides WHEN (`scrub::looks_non_loopback`); every route that
/// hands out a document's HTML shares this one answer to WHAT.
pub(super) fn outbound_html<'a>(html: &'a str, rules: Option<&OutboundCache>) -> Cow<'a, str> {
    let floored = if kb_core::session_render::is_session_transcript(html) {
        Cow::Owned(scrub_capture(html))
    } else {
        Cow::Borrowed(html)
    };
    match rules {
        Some(cache) => Cow::Owned(crate::scrub::scrub(&floored, cache)),
        None => floored,
    }
}

/// [`outbound_html`] for a document's SOURCE file. An HTML artifact's source
/// is its HTML. Markdown stays Markdown, with the inline prompt template cut
/// and the redactions applied.
pub(super) fn outbound_source<'a>(
    src: &'a str,
    is_markdown: bool,
    rules: Option<&OutboundCache>,
) -> Cow<'a, str> {
    if !is_markdown {
        return outbound_html(src, rules);
    }
    let Some(cache) = rules else {
        return Cow::Borrowed(src);
    };
    let stripped = if cache.strip_kb_prompt {
        cut_markdown_prompt(src)
    } else {
        Cow::Borrowed(src)
    };
    Cow::Owned(kb_core::reader_html::redact_text(&stripped, Some(cache)))
}

/// Run the transcript scrub over a whole capture page, one run of text
/// between two `<` at a time. The transcript inside `<pre>` is HTML-escaped,
/// so it is a single run; no rule's value stops at a tag by itself, so a page
/// scrubbed in one piece could lose the `</title>` or `</pre>` after a value.
/// The markers a redaction leaves hold no quote and none of `&<>`, so the
/// JSON lines and the markup stay valid.
fn scrub_capture(html: &str) -> String {
    use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
    let opts = ScrubOptions {
        secrets: true,
        paths: false,
        entropy: true,
    };
    let mut out = String::with_capacity(html.len());
    for (i, run) in html.split('<').enumerate() {
        if i > 0 {
            out.push('<');
        }
        out.push_str(&scrub_transcript(run, &opts).0);
    }
    out
}

/// Cut the `<template id="kb-prompt">` element out of Markdown source.
///
/// The HTML stripper cannot run on Markdown: a `<script>` quoted in a code
/// span would read as an open element and hide the template after it. So the
/// rendered page decides whether there is a prompt at all (a template that is
/// only quoted in code is not one), and the source is then cut by tag, nested
/// templates included. An unclosed template is cut to the end of the file.
fn cut_markdown_prompt(src: &str) -> Cow<'_, str> {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)<template\b[^>]*\bid\s*=\s*["']?kb-prompt\b[^>]*>"#)
            .expect("valid prompt template regex")
    });
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)</?template\b[^>]*>").expect("valid template tag regex"));
    if !src.contains("kb-prompt") {
        return Cow::Borrowed(src);
    }
    let page = kb_core::markdown::render_page(src);
    if kb_core::reader_html::strip_kb_prompt(&page).is_ok_and(|stripped| stripped == page) {
        return Cow::Borrowed(src);
    }
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(start) = OPEN.find(rest) {
        out.push_str(&rest[..start.start()]);
        rest = &rest[start.end()..];
        let mut depth = 1usize;
        let mut end = rest.len();
        for t in TAG.find_iter(rest) {
            if t.as_str().starts_with("</") {
                depth -= 1;
            } else {
                depth += 1;
            }
            if depth == 0 {
                end = t.end();
                break;
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Serve `/_kb/reading.css` (READ1): the compiled-in stylesheet with a
/// content-hash ETag, so a daemon upgrade that changes the file changes the
/// validator and a matching `If-None-Match` is a 304.
fn serve_reading_css(req_headers: &HeaderMap) -> Response<Body> {
    use sha2::{Digest, Sha256};
    let css = reading_css_served();
    let digest = Sha256::digest(css.as_bytes());
    let etag = format!("\"{}\"", hex::encode(&digest[..16]));
    let fresh = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').any(|t| t.trim() == etag))
        .unwrap_or(false);
    let mut resp = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut r = (StatusCode::OK, css).into_response();
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/css; charset=utf-8"),
        );
        r
    };
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

/// A house font file name: `SourceSerif4-*` / `JetBrainsMono-*`, `.woff2`, and
/// nothing that could leave the SPA bundle's `fonts/` directory.
fn house_font_name_ok(name: &str) -> bool {
    (name.starts_with("SourceSerif4-") || name.starts_with("JetBrainsMono-"))
        && name.ends_with(".woff2")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && !name.contains("..")
}

/// Serve `/_kb/fonts/<name>` (READ1b) from `<spa_dist>/fonts/`. The names are
/// stable, so the response is immutable for a year; a font revision ships under
/// a new file name.
fn serve_house_font(state: &Arc<KbHandles>, name: &str) -> Response<Body> {
    if !house_font_name_ok(name) {
        return (StatusCode::NOT_FOUND, "unknown font").into_response();
    }
    let Some(spa_dist) = state.spa_dist.as_deref() else {
        return (StatusCode::NOT_FOUND, "fonts unavailable - SPA not built").into_response();
    };
    match std::fs::read(spa_dist.join("fonts").join(name)) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static("font/woff2"));
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            h.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            resp
        }
        Err(_) => (StatusCode::NOT_FOUND, "font not found").into_response(),
    }
}

/// Serve `/_kb/annotate.js` from the SPA bundle. The annotator is built
/// by Vite as a separate entry; we resolve it dynamically so the alias
/// path stays stable across content-hashed bundle filenames.
///
/// Resolution order (first hit wins):
///   1. `<spa_dist>/annotate.js` — non-hashed direct entry
///   2. `<spa_dist>/assets/annotate-*.js` — hashed Vite output
///
/// Returns 404 problem+json when no SPA bundle is configured (cargo
/// test runs without `npm run build` — fine; the iframe just won't
/// have annotations until the SPA is built).
fn serve_annotate_js(state: &Arc<KbHandles>) -> Response<Body> {
    let Some(spa_dist) = state.spa_dist.as_deref() else {
        return (
            StatusCode::NOT_FOUND,
            "annotator script unavailable — SPA not built",
        )
            .into_response();
    };
    let direct = spa_dist.join("annotate.js");
    let path = if direct.is_file() {
        direct
    } else if let Some(p) = find_hashed_annotator(spa_dist) {
        p
    } else {
        return (StatusCode::NOT_FOUND, "annotate.js not found in SPA dist").into_response();
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            );
            // Short cache: the alias /_kb/annotate.js may swap to a new
            // bundle on rebuild, but iframes hit it for hours of a single
            // session. 1h max-age trades freshness for throughput.
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600"),
            );
            resp
        }
        Err(e) => (StatusCode::NOT_FOUND, format!("read annotate.js: {e}")).into_response(),
    }
}

fn find_hashed_annotator(spa_dist: &Path) -> Option<PathBuf> {
    let assets = spa_dist.join("assets");
    // `read_dir` order is OS-defined; if multiple `annotate-*.js` linger
    // (a stale bundle beside a fresh one) pick deterministically — the
    // lexicographically-greatest name — not whatever the FS yielded last.
    std::fs::read_dir(&assets)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("annotate-") && n.ends_with(".js"))
        })
        .max()
}

/// OL TIME2 — the facts about a historical render that the response headers
/// carry (the body itself is indistinguishable from today's pipeline output).
struct HistoricalRender {
    /// The requested instant (echoed into the new-tab bounce).
    at: i64,
    /// The resolved version's OWN timestamp (`Memento-Datetime`).
    version_ts: i64,
    /// True only when the version landed on the requested second.
    exact: bool,
}

/// `?at=<unix seconds>` on an artifact origin. `Ok(None)` when absent; a
/// present but malformed value is an explicit 400 rather than a silent
/// fall-back to today's body (that would present the present as the past).
/// Any instant is accepted: the façade answers every `at`, and the working
/// tree wins at `t >= mtime`.
fn requested_as_of(uri: &Uri) -> Result<Option<i64>, String> {
    let Some(q) = uri.query() else {
        return Ok(None);
    };
    match q
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == "at")
    {
        Some((_, v)) => super::versions::parse_at(v).map(Some),
        None => Ok(None),
    }
}

/// True iff the URL has `?cm=on` (or any other truthy `cm=`) in the query string.
fn wants_annotator(uri: &Uri) -> bool {
    let Some(q) = uri.query() else {
        return false;
    };
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .any(|(k, v)| k == "cm" && matches!(v, "on" | "1" | "true"))
}

/// A5 — `?raw=1` (or `raw=true`) opts out of the session_render transform so
/// the reader can see / download the raw JSONL transcript. Scrub still applies.
fn wants_raw(uri: &Uri) -> bool {
    let Some(q) = uri.query() else {
        return false;
    };
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .any(|(k, v)| k == "raw" && matches!(v, "1" | "true" | "on"))
}

/// Build the kb-comments/1 payload to inline. If a review file already
/// exists for this artifact, load it; otherwise emit an empty skeleton
/// so the annotator always sees a well-formed `window.__KB_COMMENTS`.
///
/// LEAK GUARD (matrix row #6) — private notes are stripped here, with no
/// opt-in flag. `?cm=on` is a *rendering* flag, not an authorization
/// mechanism: the artifact-subdomain serve path is unauthenticated
/// (`middleware.rs:218-224`, "the artifact subdomain handler stays
/// open"), so anything inlined here is world-readable. This is why
/// `web/src/scripts/annotate.ts` — a hand-written strict subset of the
/// comment shape, capped at 12 KiB in CI — never learns a `tags`/
/// `private` field: the payload it receives can contain neither. The
/// note browser (`/review-notes`, operator route) is where notes are
/// read.
///
/// O1 (adversarial review 2026-09-30) — `etag` is the REPRESENTATION
/// token from `routes::review::body_etag`, hashed over the FILTERED
/// document that is inlined below, not `review::etag_for(&path)` over the
/// unfiltered sidecar. The old token made this payload an unauthenticated
/// existence oracle for private notes: this handler is deliberately OUTSIDE
/// the /api nest, so anyone who can resolve `<id>.artifacts.localhost` got
/// a token that moved on every private-note create and edit — dating the
/// note to the write, over a body that never changed and never contained
/// it. Same rule as `ReviewFile::into_public_view`: what the
/// reader may not see must not be observable, and "the ETag moved" is
/// observable.
///
/// The disk-revision token still exists where it is needed — `If-Match` on
/// a write (`kb_core::review::save_atomic`) — and `body_etag`'s domain
/// prefix keeps the two hash spaces disjoint.
fn build_comments_payload(
    state: &Arc<KbHandles>,
    ctx: &crate::state::KbContext,
    artifact_id: &str,
) -> kb_core::Result<serde_json::Value> {
    let kb_name: KbName = ctx.kb_name.clone();
    let path = state.paths.kb_review_file(&kb_name, artifact_id);
    comments_payload(&kb_name, artifact_id, review::load(&path)?)
}

/// The `?cm=on` payload, split out of [`build_comments_payload`] so the
/// leak guard AND the etag derivation are unit-testable without standing
/// up `KbHandles`/`KbContext`. `loaded` is `None` when no review file
/// exists, in which case `etag` is `null` — the same wire shape as before,
/// and for the same reason `routes::review::review_response` sends no
/// ETag over the skeleton: its `generated_at` is `Utc::now()`, so hashing
/// it would produce a different token on every render of an artifact with
/// no comments (most of them) and the field would mean nothing.
fn comments_payload(
    kb_name: &KbName,
    artifact_id: &str,
    loaded: Option<ReviewFile>,
) -> kb_core::Result<serde_json::Value> {
    let (file, etag) = match loaded {
        Some(file) => {
            // v0.44 P2 (A2-5) — a sidecar with nothing PUBLIC in it (a
            // notes-only one) collapses to the exact skeleton an absent
            // sidecar gets, and carries no etag either; otherwise the first
            // private note flipped `etag` from null to a string and made the
            // artifact title appear, on an unauthenticated endpoint.
            let (view, blank) = file.into_public_view();
            let file = serde_json::to_value(view)?;
            // Hash the `Value`, not the `ReviewFile`: this is the exact
            // serialization that lands in the payload below, so the token
            // is a validator for the bytes inlined rather than for some
            // nearby-but-differently-ordered encoding of them. Costs one
            // extra pass over a few KB on a path that already re-reads and
            // rewrites the whole HTML document.
            let etag = if blank {
                None
            } else {
                Some(super::review::body_etag(&serde_json::to_vec(&file)?))
            };
            (file, etag)
        }
        None => (
            serde_json::to_value(ReviewFile::public_skeleton(kb_name, artifact_id))?,
            None,
        ),
    };
    Ok(serde_json::json!({
        "v": 1,
        "etag": etag,
        "file": file,
    }))
}

/// Helper retained for future code that may need a typed PathBuf result.
#[allow(dead_code)]
fn artifact_path(source: &Path, id: &str) -> PathBuf {
    source.join(format!("{id}.html"))
}

/// Cross-artifact navigation trampoline. When a relative link inside an
/// artifact resolves (under the kb's source root) to a file that's itself
/// an indexed artifact, this body postMessages `open-artifact` to the
/// parent SPA so the outer route changes to `/a/<kb>/<target_id>` — the
/// iframe re-mounts at the target's own subdomain, preserving origin
/// isolation (cookies, localStorage, comments keyed on the target id).
///
/// A 302 redirect won't do the job: redirecting to `<target>.artifacts.localhost/`
/// swaps the iframe content but leaves the parent SPA URL on the wrong
/// artifact (wrong floating-pill, wrong comments). Redirecting to the
/// parent's SPA URL renders the SPA *inside* the iframe. PostMessage out
/// is the only clean way to bubble navigation up.
///
/// Returns plain `text/html`; no probe/annotator/scrub passes — the body
/// is one script, none of the v0.3 G3 leakage vectors apply.
///
/// The link's `#fragment` never reaches the server (the runtime's
/// `location.replace` carries it onto the trampoline URL client-side), so
/// this is the only place it can be recovered: the script reads
/// `location.hash` and forwards it as the OPTIONAL `sec` field on the
/// `open-artifact` payload — omitted when there is no fragment.
fn trampoline_response(
    kb_name: &KbName,
    target_id: &str,
    target_rel: &str,
    origin_cfg: &crate::state::OriginConfig,
) -> Response<Body> {
    let body = trampoline_body(kb_name, target_id, target_rel, origin_cfg);
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(
        "X-Kb-Trampoline",
        HeaderValue::from_str(target_id).unwrap_or(HeaderValue::from_static("?")),
    );
    with_artifact_csp(resp, origin_cfg)
}

/// The trampoline's HTML body — split out from `trampoline_response` so the
/// inline tests can assert on the script the way `runtime_js` is asserted on.
fn trampoline_body(
    kb_name: &KbName,
    target_id: &str,
    target_rel: &str,
    origin_cfg: &crate::state::OriginConfig,
) -> String {
    // Every value is encoded for an inline script: a file name may hold
    // `</script>` or `<!--`.
    let kb_json = script_literal(kb_name.as_str());
    let id_json = script_literal(target_id);
    // Track U — the parent SPA navigates to the path-based permalink
    // `/a/<kb>/<path>`, so carry the target's source-relative path too.
    let path_json = script_literal(target_rel);
    // postMessage targetOrigin: `'*'` for default-dev `parent_origin`,
    // the configured origin in production.
    let target_json = script_literal(postmessage_target(origin_cfg));
    // Dev default: post to the immediate parent's real origin when the
    // browser reports it (`ancestorOrigins`), '*' only as the fallback.
    let send_expr = if postmessage_target(origin_cfg) == "*" {
        "(location.ancestorOrigins&&location.ancestorOrigins.length?location.ancestorOrigins[0]:\"*\")"
            .to_string()
    } else {
        target_json.clone()
    };
    // SPA origin for the top-level branch (empty in dev → derive from
    // location). Shared with the per-page bounce in `serve`.
    let spa_json = script_literal(spa_origin_lit(origin_cfg));
    // Match the parent SPA's neutral background so the iframe doesn't
    // flash white during the parent-route re-mount. When loaded as a
    // top-level tab (ctrl/⌘/middle-click on a cross-folder link) there is
    // no parent SPA to receive the postMessage, so redirect to the kb
    // wrapper instead; when framed, postMessage out as before.
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>opening…</title>\
         <style>html,body{{background:#0d0d10;margin:0;height:100%;}}</style>\
         <script>(function(){{\
           var KB={kb_json},REL={path_json};\
           if(window.top===window.self){{\
             var SPA={spa_json}||(location.protocol+'//'+location.host.replace(/^[^.]+\\.artifacts\\./,''));\
             location.replace(SPA+'/a/'+encodeURIComponent(KB)+'/'+REL.split('/').map(encodeURIComponent).join('/'));\
           }}else{{\
             var M={{kind:\"open-artifact\",kb:KB,id:{id_json},path:REL}};\
             var SEC=(location.hash||'').slice(1);\
             if(SEC)M.sec=SEC;\
             parent.postMessage(M,{send_expr});\
           }}\
         }})();</script>"
    )
}

/// Heuristic: a real artifact id is 12 lowercase-hex chars
/// (sha256-prefix-12 per `kb_core::ids` — v0.7.1 note: a hash of the
/// source-relative *path*, not the content). Anything else (e.g. the
/// test corpus's `kitchen-sink`) is treated as a legacy file stem.
fn looks_like_artifact_id(id: &str) -> bool {
    id.len() == 12 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// Resolve an artifact id to the file path stored alongside it in
/// lance. Used when the SPA loads `/a/{kb}/{id}` → iframe at
/// `<id>.artifacts.localhost` and the id doesn't match any source
/// filename.
async fn resolve_by_id(
    ctx: &crate::state::KbContext,
    id: &str,
    source_root: &Path,
) -> Option<PathBuf> {
    let row = ctx.storage.get_by_id(id.to_string()).await.ok().flatten()?;
    let candidate = PathBuf::from(&row.path);
    let resolved = candidate.canonicalize().ok()?;
    if !resolved.starts_with(source_root) {
        return None;
    }
    Some(resolved)
}

/// True when `rel` goes through a dotfile or a dot-directory that `own_dir`
/// is not already inside. Both are relative to the corpus root.
fn reaches_hidden(rel: &Path, own_dir: &Path) -> bool {
    let shared = rel
        .components()
        .zip(own_dir.components())
        .take_while(|(a, b)| a == b)
        .count();
    rel.components().skip(shared).any(|c| match c {
        Component::Normal(name) => name.as_encoded_bytes().starts_with(b"."),
        _ => false,
    })
}

/// May the host of the artifact `entry` serve this canonical path? An
/// artifact host has no authentication and runs untrusted script on the same
/// origin, so it serves its document and the assets beside it, never the rest
/// of the directory: nothing the operator removed with `kb exclude`, and
/// nothing under a hidden name (`.git/`, `.env`). A refusal must look like a
/// missing file.
///
/// The indexer reads dot-directories, so an artifact may live in one
/// (`.plans/a.html`). Its own document and its own directory's ordinary files
/// are served; only a hidden name beyond that directory is refused. `entry` is
/// `None` for a file-stem host, whose document sits at the corpus root.
///
/// All paths are canonical, so a link with an ordinary name does not get
/// around it. kb's own dot-directories (`.review/`, `.attachments/`) live in
/// the state directory and are served by `/api` routes, never from here.
fn is_servable(path: &Path, entry: Option<&Path>, ctx: &crate::state::KbContext) -> bool {
    let root = ctx.source_path.as_path();
    if ctx.ingest.gate().is_excluded(path, root) {
        return false;
    }
    if entry == Some(path) {
        return true;
    }
    let own_dir = entry.and_then(Path::parent).unwrap_or(root);
    match (path.strip_prefix(root), own_dir.strip_prefix(root)) {
        (Ok(rel), Ok(own)) => !reaches_hidden(rel, own),
        _ => false,
    }
}

/// True when `p` is a stored file-upload original (`*.kbblob`, any case).
fn is_kbblob(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(kb_core::filestore::BLOB_EXT))
}

/// Find which kb owns a BARE `artifact_id` (a raw label — 12-hex id or
/// legacy file stem) and resolve it to a file path. The pre-v2
/// `resolve_artifact_kb` in full, kept as its own function so the v2
/// `Qualified` branch can fall back into it (see `resolve_artifact_kb`).
///
/// The daemon walks all configured kbs in `KbHandles.kbs` (`BTreeMap`,
/// alphabetical) and stops at the first one that claims the id/stem. Two
/// shapes are recognised:
///
/// - **Artifact ids** (12 ascii-hex chars — a hash of the source-
///   relative path): the kb's storage owns the id iff `get_by_id`
///   returns a row pointing at a file inside its source root.
/// - **Legacy file-stem ids** (e.g. `kitchen-sink` for the test
///   corpus): the kb owns the id iff `<source_root>/<id>.html` exists.
///
/// Returns `(ctx, root_resolved)`. `root_resolved` is `Some` only on
/// the path-id branch — the serve loop uses it for `asset_base`
/// derivation; for file-stem ids the caller falls back to
/// `<source_root>/<id>.html` at request time.
async fn resolve_bare<'a>(
    state: &'a crate::state::KbHandles,
    artifact_id: &str,
) -> Option<(&'a crate::state::KbContext, Option<PathBuf>)> {
    // `ctx.source_path` is already canonical (invariant #27), so use it
    // directly as the source root instead of a per-kb `canonicalize()`
    // syscall per request. The per-request existence checks below
    // (`resolve_by_id`'s row-path canonicalize, and the `<id>.html`
    // candidate canonicalize) necessarily stay — they resolve a specific
    // file that must exist.
    if looks_like_artifact_id(artifact_id) {
        for ctx in state.kbs.values() {
            if let Some(resolved) = resolve_by_id(ctx, artifact_id, &ctx.source_path).await {
                return Some((ctx, Some(resolved)));
            }
        }
        None
    } else {
        for ctx in state.kbs.values() {
            let candidate = ctx.source_path.join(format!("{artifact_id}.html"));
            if candidate.canonicalize().is_ok() {
                return Some((ctx, None));
            }
        }
        None
    }
}

/// Find which kb owns a parsed [`ArtifactHostId`] and resolve it to a file
/// path — the ARTIFACT HOST GRAMMAR v2 entry point for `serve`.
///
/// - **`Bare`** — delegates to [`resolve_bare`] unchanged (pre-v2
///   behaviour, byte-identical).
/// - **`Qualified { kb_enc, id }`** — walks `state.kbs` (`BTreeMap`,
///   alphabetical) for the FIRST kb whose name encodes
///   (`kb_core::iframe::encode_kb_name`) to `kb_enc` AND whose storage
///   resolves `id` (both conditions on the SAME kb — a name match whose
///   storage doesn't own the id keeps walking, it isn't an early return).
///   A miss (no kb encodes to `kb_enc`, or none of the name-matches own
///   the id) falls back to treating the reconstructed FULL label
///   (`{kb_enc}--{id}`) as a bare id through [`resolve_bare`] — honest:
///   this will normally 404, but preserves the pathological case of a
///   legacy file-stem id that happens to contain `--`.
///
/// Returns `(ctx, root_resolved, artifact_id)` — `artifact_id` is the
/// label the REST of `serve` should use downstream (headers, the
/// comments-payload lookup, the `<id>.html` fallback join): the plain
/// hex id on the `Qualified` (and its fallback) path, the bare label
/// unchanged on the `Bare` path.
async fn resolve_artifact_kb<'a>(
    state: &'a crate::state::KbHandles,
    host_id: &ArtifactHostId,
) -> Option<(&'a crate::state::KbContext, Option<PathBuf>, String)> {
    match host_id {
        ArtifactHostId::Bare(label) => resolve_bare(state, label)
            .await
            .map(|(ctx, root)| (ctx, root, label.clone())),
        ArtifactHostId::Qualified { kb_enc, id } => {
            for (name, ctx) in state.kbs.iter() {
                if &kb_core::iframe::encode_kb_name(name.as_str()) != kb_enc {
                    continue;
                }
                if let Some(resolved) = resolve_by_id(ctx, id, &ctx.source_path).await {
                    return Some((ctx, Some(resolved), id.clone()));
                }
            }
            let legacy_label = format!("{kb_enc}--{id}");
            resolve_bare(state, &legacy_label)
                .await
                .map(|(ctx, root)| (ctx, root, legacy_label))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::OriginConfig;

    /// The page is read and rendered on a blocking thread. The source is a
    /// named pipe, which blocks its reader until something writes to it, and
    /// the writer waits for this (single) worker to do other work first. A
    /// render on the worker leaves the writer waiting until it gives up.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_source_does_not_hold_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("page.html");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());

        let (worker_ran, wait) = std::sync::mpsc::channel::<()>();
        let to = pipe.clone();
        let writer = std::thread::spawn(move || {
            let ran = wait.recv_timeout(std::time::Duration::from_secs(10));
            std::fs::write(to, "<html><body><p>slow page</p></body></html>").unwrap();
            ran.is_ok()
        });
        let render = tokio::spawn(render_off_worker(RenderInput {
            source: RenderSource::File(pipe),
            is_md: false,
            raw: false,
            non_loopback: false,
            outbound: None,
            kb_name: KbName::new("smoke").unwrap(),
        }));
        tokio::task::yield_now().await;
        let _ = worker_ran.send(());

        let Ok(html) = render.await.unwrap() else {
            panic!("the page is readable");
        };
        assert!(html.contains("slow page") && html.contains(RUNTIME_PATH));
        assert!(writer.join().unwrap(), "the render held the only worker");
    }

    #[test]
    fn is_kbblob_matches_only_the_final_extension() {
        assert!(is_kbblob(Path::new("a/x.pdf.kbblob")));
        assert!(is_kbblob(Path::new("a/x.KBBLOB")));
        assert!(!is_kbblob(Path::new("a/x.kbblob.html")));
        assert!(!is_kbblob(Path::new("a/x.pdf")));
        assert!(!is_kbblob(Path::new("a/kbblob")));
    }

    #[test]
    fn hidden_names_are_judged_from_the_artifacts_own_directory() {
        for (own, refused, served) in [
            (
                "",
                &[".env", ".git/config", "a/.secret/x.css", "a/b/.x.html"][..],
                &[
                    "",
                    "index.html",
                    "_assets/style.css",
                    "a.b/c.min.css",
                    "../a.css",
                ][..],
            ),
            (
                "notes",
                &[
                    ".env",
                    ".git/config",
                    "notes/.secret/x.css",
                    ".plans/a.html",
                ][..],
                &["notes/x.css", "_assets/style.css"][..],
            ),
            (
                ".plans",
                &[
                    ".plans/.env",
                    ".env",
                    ".git/config",
                    ".plans2/x.css",
                    "a/.plans/x.css",
                ][..],
                &[".plans/style.css", ".plans/img/x.png", "_assets/style.css"][..],
            ),
            (
                ".plans/deep",
                &[".plans/.env", ".plans/deep/.env"][..],
                &[".plans/shared.css", ".plans/deep/x.css"][..],
            ),
        ] {
            for rel in refused {
                assert!(
                    reaches_hidden(Path::new(rel), Path::new(own)),
                    "{own:?} must not reach {rel:?}"
                );
            }
            for rel in served {
                assert!(
                    !reaches_hidden(Path::new(rel), Path::new(own)),
                    "{own:?} must reach {rel:?}"
                );
            }
        }
    }

    /// 36 distinct characters: over the entropy layer's threshold, and no
    /// secrets rule names it.
    const HIGH_ENTROPY: &str = "abcdefghijklmnopqrstuvwxyz0123456789";

    fn outbound_rules(strip_kb_prompt: bool, pattern: &str) -> OutboundCache {
        OutboundCache {
            strip_kb_prompt,
            rules: vec![kb_core::scrub::CompiledRule {
                regex: Regex::new(pattern).unwrap(),
                replacement: "[gone]".to_string(),
            }],
        }
    }

    fn capture(title: &str, jsonl: &str) -> String {
        let esc = jsonl
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            "<!DOCTYPE html><html><head><title>{title}</title>\
             <meta name=\"kb-category\" content=\"memory-session\"></head>\
             <body><pre>{esc}</pre></body></html>"
        )
    }

    #[test]
    fn outbound_html_forces_the_transcript_floor_without_an_outbound_section() {
        let line =
            format!(r#"{{"text":"blob {HIGH_ENTROPY} and api_key=0123456789abcdef in <b> & co"}}"#);
        // The title ends in an env-style secret, right before `</title>`.
        let page = capture("run API_TOKEN=hunter2", &line);
        let out = outbound_html(&page, None);
        assert!(!out.contains(HIGH_ENTROPY), "{out}");
        assert!(!out.contains("0123456789abcdef"), "{out}");
        assert!(!out.contains("hunter2"), "{out}");
        assert!(out.contains("[redacted:high-entropy]"), "{out}");
        // The page is still a capture, and its transcript still parses.
        assert!(out.contains("API_TOKEN=[masked]</title>"), "{out}");
        let jsonl = kb_core::sessions::recover_jsonl_from_capture(&out).expect("a <pre>");
        let v: serde_json::Value = serde_json::from_str(&jsonl).expect("valid JSON line");
        assert!(v["text"].as_str().unwrap().ends_with("in <b> & co"), "{v}");
        assert!(kb_core::session_render::render_if_session(&out, "smoke").is_some());
    }

    #[test]
    fn outbound_html_leaves_other_documents_to_the_outbound_rules() {
        let page = format!("<html><body><p>{HIGH_ENTROPY} Acme</p></body></html>");
        assert!(matches!(outbound_html(&page, None), Cow::Borrowed(s) if s == page));
        let rules = outbound_rules(false, "Acme");
        assert_eq!(
            outbound_html(&page, Some(&rules)),
            page.replace("Acme", "[gone]")
        );
    }

    #[test]
    fn outbound_source_keeps_markdown_and_cuts_a_real_prompt() {
        let rules = outbound_rules(true, "Acme");
        // `<script>` in a code span would open a raw-text element for an
        // HTML parser and hide the template from it.
        let md = "# T\n\nUse `<script>` with *care*, Acme.\n\n\
                  <template id=\"kb-prompt\">\nSECRET <template>inner</template> TAIL\n</template>\n\nend\n";
        let out = outbound_source(md, true, Some(&rules));
        assert_eq!(
            out,
            "# T\n\nUse `<script>` with *care*, [gone].\n\n\n\nend\n"
        );
        // Without the strip setting only the redactions run.
        let out = outbound_source(md, true, Some(&outbound_rules(false, "Acme"))).into_owned();
        assert!(out.contains("SECRET") && !out.contains("Acme"), "{out}");
        // A template that is only quoted in code is not a prompt.
        let quoted = "Put it in `<template id=\"kb-prompt\">` please.\n\nMore text.\n";
        assert_eq!(outbound_source(quoted, true, Some(&rules)), quoted);
        // An unclosed one is cut to the end.
        let open = "text\n\n<template id='kb-prompt'>\nSECRET\n";
        assert_eq!(outbound_source(open, true, Some(&rules)), "text\n\n");
        // No outbound section: nothing to do.
        assert!(matches!(outbound_source(md, true, None), Cow::Borrowed(_)));
    }

    #[test]
    fn trampoline_values_cannot_leave_the_script() {
        let kb = KbName::new("canon").unwrap();
        for parent in ["https://kb.example.com", ""] {
            let body = trampoline_body(
                &kb,
                "abc123abc123",
                "a/<!--<script></script><b>.html",
                &origin_with_parent(parent),
            );
            let start = body.find("<script>").unwrap() + "<script>".len();
            let script = &body[start..start + body[start..].find("</script>").unwrap()];
            assert!(!script.contains('<'), "{script}");
            assert!(script.contains(r"a/\u003c!--\u003cscript>"), "{script}");
            assert!(script.ends_with("})();"), "{script}");
        }
    }

    fn origin_with_parent(parent: &str) -> OriginConfig {
        OriginConfig {
            parent_origin: parent.to_string(),
            ..OriginConfig::default()
        }
    }

    #[test]
    fn wants_raw_parses_query_flag() {
        let p = |q: &str| wants_raw(&q.parse::<Uri>().unwrap());
        assert!(p("/a.html?raw=1"));
        assert!(p("/a.html?raw=true"));
        assert!(p("/a.html?cm=on&raw=1"));
        assert!(!p("/a.html"));
        assert!(!p("/a.html?raw=0"));
        assert!(!p("/a.html?raw"));
        // Must not collide with the annotator flag.
        assert!(!p("/a.html?cm=1"));
    }

    /// The `?cm=on` payload is inlined into an HTML body served by the
    /// UNAUTHENTICATED artifact-subdomain handler, so a private note must
    /// never survive into `window.__KB_COMMENTS`. This is the one place the
    /// guard is a bare `retain`, hence a direct test of the extracted
    /// helper: the public body is kept (the annotator would otherwise lose
    /// a comment the reader can see) and the private one is gone entirely,
    /// not blanked.
    #[test]
    fn annotator_payload_drops_private_comments() {
        let kb_name = KbName::new("smoke").expect("valid kb name");
        let mut file = kb_core::review::ReviewFile::empty_skeleton(&kb_name, "aaaaaaaaaaaa", "t");
        for (body, private) in [("public body", false), ("PRIVATE NOTE BODY", true)] {
            file.add_comment(kb_core::review::NewComment {
                file: "aaaaaaaaaaaa".to_string(),
                file_label: "main".to_string(),
                anchor: kb_core::review::Anchor::File,
                author: kb_core::review::Author::Claude,
                body: body.to_string(),
                choices: Vec::new(),
                attachments: Vec::new(),
                user: None,
                tags: Vec::new(),
                private,
            });
        }

        let payload = serde_json::json!({ "file": file.into_public_view().0 });
        let rendered = payload.to_string();
        assert!(rendered.contains("public body"), "{rendered}");
        assert!(
            !rendered.contains("PRIVATE NOTE BODY"),
            "a private note reached the unauthenticated annotator payload: {rendered}"
        );
    }

    /// O1 — the `?cm=on` payload is inlined into a body served by the
    /// UNAUTHENTICATED artifact-subdomain handler, so its `etag` is a
    /// validator for the FILTERED document and nothing else. While it was
    /// the disk-revision token, every private note's create and edit moved
    /// a value that anyone able to resolve `<id>.artifacts.localhost`
    /// could read — an existence oracle for notes, with no credential and
    /// no content, dating each one to the write.
    #[test]
    fn annotator_payload_etag_ignores_private_notes() {
        let kb_name = KbName::new("smoke").expect("valid kb name");
        let id = "aaaaaaaaaaaa";
        let add = |file: &mut ReviewFile, body: &str, private: bool| {
            file.add_comment(kb_core::review::NewComment {
                file: id.to_string(),
                file_label: "main".to_string(),
                anchor: kb_core::review::Anchor::File,
                author: kb_core::review::Author::Claude,
                body: body.to_string(),
                choices: Vec::new(),
                attachments: Vec::new(),
                user: None,
                tags: Vec::new(),
                private,
            });
        };
        let etag = |file: Option<ReviewFile>| -> Option<String> {
            comments_payload(&kb_name, id, file).expect("payload serialises")["etag"]
                .as_str()
                .map(str::to_string)
        };

        let mut file = ReviewFile::empty_skeleton(&kb_name, id, "t");
        add(&mut file, "public body", false);
        let e0 = etag(Some(file.clone())).expect("a sidecar-backed payload has an etag");

        add(&mut file, "PRIVATE NOTE BODY", true);
        assert_eq!(
            Some(e0.clone()),
            etag(Some(file.clone())),
            "O1: a private note moved the unauthenticated payload's etag"
        );

        file.comments[0].body = "edited".into();
        assert_ne!(
            Some(e0),
            etag(Some(file)),
            "a public comment's edit must still move it"
        );

        // No review file on disk: the skeleton is injected, and the field
        // stays null exactly as before (its `generated_at` is `Utc::now()`,
        // so a token over it would change on every page render).
        assert!(etag(None).is_none());
    }

    /// v0.44 P2 (A2-5): the first private note on an artifact with no public
    /// comment must not change a single byte of the unauthenticated payload.
    /// Before the fix the absent case sent `etag: null`, title "" and a
    /// fresh `generatedAt` while the notes-only sidecar sent a string etag,
    /// the real title and a fixed timestamp — a poller could date the note.
    #[test]
    fn first_private_note_leaves_the_unauthenticated_payload_unchanged() {
        let kb_name = KbName::new("smoke").expect("valid kb name");
        let id = "aaaaaaaaaaaa";
        let absent = comments_payload(&kb_name, id, None).expect("payload serialises");

        let mut file = ReviewFile::empty_skeleton(&kb_name, id, "A Real Title");
        file.add_comment(kb_core::review::NewComment {
            file: id.to_string(),
            file_label: "main".to_string(),
            anchor: kb_core::review::Anchor::File,
            author: kb_core::review::Author::You,
            body: "PRIVATE NOTE BODY".to_string(),
            choices: Vec::new(),
            attachments: Vec::new(),
            user: Some("alice".to_string()),
            tags: Vec::new(),
            private: true,
        });
        let notes_only = comments_payload(&kb_name, id, Some(file)).expect("payload serialises");
        assert_eq!(
            absent.to_string(),
            notes_only.to_string(),
            "a notes-only sidecar must render exactly like no sidecar"
        );
        assert!(notes_only["etag"].is_null());
        // And the absent payload is deterministic, so the equality above is
        // not a coincidence of two `Utc::now()` calls in the same second.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(
            absent.to_string(),
            comments_payload(&kb_name, id, None)
                .expect("payload serialises")
                .to_string()
        );
    }

    #[test]
    fn default_dev_parent_origin_keeps_postmessage_permissive() {
        let cfg = origin_with_parent(kb_core::config::ServerSection::DEFAULT_PARENT_ORIGIN);
        assert_eq!(postmessage_target(&cfg), "*");
        // A1.f7: dev still frames only from loopback, never "anyone".
        assert_eq!(
            artifact_csp_header(&cfg).unwrap().to_str().unwrap(),
            DEV_FRAME_ANCESTORS
        );
        // Probe script falls back to TARGET = "*" when default-dev.
        let js = probe_js(postmessage_target(&cfg));
        assert!(js.contains("const TARGET = \"*\""));
    }

    /// A1.f7: in the dev default no injected script posts to a bare `'*'`
    /// when the browser can name the parent, and the framing policy is
    /// never absent. Fails on the previous `, TARGET)` posts / missing CSP.
    #[test]
    fn dev_default_never_posts_to_star_when_the_parent_is_known() {
        let js = runtime_js("*");
        assert!(js.contains("location.ancestorOrigins[0]"));
        assert!(
            !js.contains("}, TARGET);"),
            "a postMessage still uses the raw configured target"
        );
        assert!(js.contains("}, SEND);"));
        let probe = probe_js("*");
        assert!(probe.contains("}, SEND);") && !probe.contains("}, TARGET);"));
        let cfg = origin_with_parent(kb_core::config::ServerSection::DEFAULT_PARENT_ORIGIN);
        let kb = KbName::new("canon").unwrap();
        let tramp = trampoline_body(&kb, "abc123abc123", "a/b.html", &cfg);
        assert!(tramp.contains("location.ancestorOrigins"));
        assert!(!tramp.contains("parent.postMessage(M,\"*\")"));
        let csp = artifact_csp_header(&cfg).unwrap();
        let csp = csp.to_str().unwrap();
        assert!(csp.starts_with("frame-ancestors "));
        assert!(!csp.contains(" * ") && !csp.contains("https:"), "{csp}");
    }

    /// A configured parent keeps the exact, ancestor-free form.
    #[test]
    fn configured_parent_trampoline_posts_to_the_exact_origin_only() {
        let cfg = origin_with_parent("https://kb.example.com");
        let kb = KbName::new("canon").unwrap();
        let tramp = trampoline_body(&kb, "abc123abc123", "a/b.html", &cfg);
        assert!(!tramp.contains("ancestorOrigins"));
    }

    #[test]
    fn empty_parent_origin_also_permissive() {
        let cfg = origin_with_parent("");
        assert_eq!(postmessage_target(&cfg), "*");
        assert!(artifact_csp_header(&cfg).is_some());
    }

    #[test]
    fn configured_parent_origin_locks_down_postmessage_and_csp() {
        let cfg = origin_with_parent("https://kb.example.com");
        assert_eq!(postmessage_target(&cfg), "https://kb.example.com");
        let csp = artifact_csp_header(&cfg).expect("CSP set for production parent");
        assert_eq!(
            csp.to_str().unwrap(),
            "frame-ancestors https://kb.example.com;"
        );
        let js = probe_js(postmessage_target(&cfg));
        assert!(js.contains("const TARGET = \"https://kb.example.com\""));
    }

    #[test]
    fn runtime_intercepts_links_with_replace_not_push() {
        // A1 back-button fix: the runtime must intercept link clicks and
        // navigate via location.replace (so the cross-artifact trampoline
        // trip can't pollute joint session history), while leaving
        // same-page #hash links to scroll natively.
        let js = runtime_js("*");
        assert!(js.contains("addEventListener('click'"));
        assert!(js.contains("location.replace"));
        assert!(js.contains("url.hash"));
        // It must NOT hijack modified / new-tab clicks.
        assert!(js.contains("e.metaKey"));
        assert!(js.contains("url.origin !== location.origin"));
    }

    #[test]
    fn runtime_flashes_section_on_scroll_to_id() {
        // RLs1 — `?sec=` deep links and reading-list trail hops ask for a
        // one-shot arrival highlight via `flash: true`; the runtime
        // honours it with the Web Animations API (guarded — a missing
        // el.animate degrades to scroll-only).
        let js = runtime_js("*");
        assert!(js.contains("data.flash"));
        assert!(js.contains("el.animate"));
    }

    #[test]
    fn runtime_captures_reading_dwell_and_active_time() {
        let js = runtime_js("*");
        // per-section dwell beacon + section-change accrual
        assert!(js.contains("kb:reading"));
        assert!(js.contains("snapshotReading"));
        assert!(js.contains("onSectionChange"));
        // stopwatch-with-pause: idle + hidden-tab exclusion
        assert!(js.contains("visibilitychange"));
        assert!(js.contains("R_IDLE_MS"));
        // seed-on-open resume restore
        assert!(js.contains("kb:reading-seed"));
    }

    #[test]
    fn runtime_snapshots_scroll_before_navigating_away() {
        // The debounced kb:scroll can be up to 500ms stale; both
        // navigating branches of the interceptor must post the snapshot
        // synchronously BEFORE they hand the page over, so the parent's
        // last-known offset (and the server's history row) records the
        // true leave-point.
        //
        // Both index probes below anchor on the CALL `location.replace(` —
        // never the bare identifier, which any prose comment in the
        // interceptor would also match and silently invert the ordering
        // assertion (it did, once).
        let js = runtime_js("*");
        let post = js.find("kind: 'kb:scroll'").expect("scroll payload");
        let replace = js.find("location.replace(").expect("replace kept");
        assert!(post < replace, "kb:scroll payload must precede the nav");
        let click = js
            .find("addEventListener('click'")
            .expect("click interceptor");
        let tail = &js[click..];
        let snap = tail.find("snapshot();").expect("pre-nav snapshot call");
        let tail_replace = tail.find("location.replace(").expect("replace kept");
        assert!(snap < tail_replace, "snapshot() must precede replace");
        // …and a final flush when the page goes away.
        assert!(
            js.contains("addEventListener('pagehide', function() { snapshot(); clearHover(); }")
        );
    }

    #[test]
    fn runtime_relays_artifact_shaped_cross_origin_links() {
        // Artifact siblings live on their own subdomain; left native they
        // navigate the iframe out from under the SPA. The host suffix is
        // derived from location.host at runtime (#7 — never hardcoded).
        let js = runtime_js("*");
        assert!(js.contains("kb:link-open"));
        assert!(js.contains("location.host.indexOf('.')"));
        assert!(js.contains("url.host.slice(d) === HOST_REM"));
        assert!(js.contains("isArtifactSubdomain(url) || isSpaPermalink(url)"));
        // SPA permalinks relay whenever the parent's origin is known: the
        // configured one, else ancestorOrigins, else the referrer unless it
        // is the artifact's own origin. Only an unknown parent keeps native
        // behaviour.
        assert!(js.contains("var PARENT = SEND;"));
        assert!(js.contains("if (PARENT === '*' && window.parent !== window) {"));
        assert!(js.contains("var ref = new URL(document.referrer).origin;"));
        assert!(js.contains("if (ref !== location.origin) PARENT = ref;"));
        assert!(js.contains("return PARENT !== '*' && url.origin === PARENT;"));
        // The referrer is a hint for that test only, never where a message goes.
        assert_eq!(js.matches("document.referrer").count(), 1);
        assert!(!js.contains(", PARENT)"));
        // A same-document link (bare '#hash' / the page itself) is excluded
        // BEFORE the shape test, so an artifact served at a path that looks
        // like `/a/<kb>/<rel>` keeps native hash scrolling.
        let same = js.find("var samePage").expect("samePage guard");
        let relay = js
            .find("!samePage && (isArtifactSubdomain(url)")
            .expect("relay branch");
        assert!(same < relay, "samePage must be computed before the relay");
    }

    #[test]
    fn runtime_relays_link_hover_and_clear() {
        let js = runtime_js("*");
        assert!(js.contains("kb:link-hover"));
        assert!(js.contains("kb:link-clear"));
        assert!(js.contains("addEventListener('mouseover'"));
        assert!(js.contains("addEventListener('mouseout'"));
        // rect (iframe-viewport coords) + trimmed, capped anchor text
        assert!(js.contains("getBoundingClientRect"));
        assert!(js.contains("rect: { x: r.left, y: r.top, w: r.width, h: r.height }"));
        assert!(js.contains("text.slice(0, 120)"));
        // a scroll while a hover is live clears it once (hoverA is the guard)
        assert!(js.contains("if (hoverA) clearHover();"));
    }

    #[test]
    fn trampoline_forwards_fragment_as_sec() {
        // location.replace keeps the '#frag' client-side (the server never
        // sees it), so the trampoline script is the only place it can be
        // recovered — read from location.hash, attached OPTIONALLY.
        let kb = KbName::new("canon").unwrap();
        let body = trampoline_body(
            &kb,
            "abc123abc123",
            "a/b.html",
            &origin_with_parent("https://kb.example.com"),
        );
        assert!(body.contains("location.hash"));
        assert!(body.contains("M.sec=SEC"));
        assert!(body.contains("if(SEC)"), "sec omitted when no fragment");
        // The existing payload shape is untouched.
        assert!(body.contains(r#"kind:"open-artifact""#));
        assert!(body.contains("abc123abc123"));
        assert!(body.contains("parent.postMessage(M,\"https://kb.example.com\")"));
    }

    // --- READ1: reading-mode layer -------------------------------------

    /// The text of the runtime between two anchors, so a pin reads only the
    /// branch it names.
    fn runtime_between(from: &str, to: &str) -> String {
        let js = runtime_js("*");
        let a = js.find(from).unwrap_or_else(|| panic!("missing {from}"));
        let b = js[a..].find(to).unwrap_or_else(|| panic!("missing {to}")) + a;
        js[a..b].to_string()
    }

    #[test]
    fn runtime_carries_the_reading_layer_vocabulary() {
        let js = runtime_js("*");
        for needle in [
            "kb:read",
            "kb:read-state",
            "kb:read-ready",
            "kb-read-style",
            "data-kb-read",
            "/_kb/reading.css",
            "meta[name=\"kb-reading\"][content=\"off\"]",
            "'author'",
            "'media'",
            "'short'",
            "'load'",
            "'house'",
            "kb-md-prose",
            "main.ses-flow",
            "buildToc();",
            "emitActive();",
        ] {
            assert!(js.contains(needle), "runtime lost {needle}");
        }
        assert!(
            !js.contains("</"),
            "the runtime must stay inline-script-safe (no closing tag)"
        );
    }

    #[test]
    fn runtime_read_fetch_continuation_drops_when_a_newer_request_arrived() {
        let branch = runtime_between(
            "function onReadMessage",
            "window.addEventListener('message', onReadMessage)",
        );
        // Every message takes a token before any branch; the async
        // continuation applies only while its token is still the latest and
        // re-captures the scroll pin just before applying.
        let token = branch.find("var seq = ++READ_SEQ;").expect("token");
        let off = branch.find("readOff(pin)").expect("off branch");
        assert!(token < off, "token must be taken before the off branch");
        assert!(branch.contains("if (seq !== READ_SEQ) return;"));
        assert!(branch.contains("readOn(scheme, readTopBlock())"));
        assert!(branch.contains("if (seq === READ_SEQ) readAck('unsuitable', 'load')"));
    }

    #[test]
    fn runtime_read_branch_is_source_checked_and_never_reads_css_from_the_message() {
        let branch = runtime_between(
            "function onReadMessage",
            "window.addEventListener('message', onReadMessage)",
        );
        assert!(branch.contains("ev.source !== window.parent"), "{branch}");
        assert!(branch.contains("TARGET !== '*' && ev.origin !== TARGET"));
        assert!(branch.contains("data.scheme === 'dark' ? 'dark' : 'light'"));
        assert!(branch.contains("!!data.on"));
        // The whole read layer, not just the handler: no parent string
        // reaches a style or markup sink.
        let layer = runtime_between("// --- READ1", "// Link-peek relay");
        for bad in [
            "data.css",
            "textContent = data",
            "innerHTML",
            "insertAdjacentHTML",
            "outerHTML",
            "data.href",
            "data.url",
        ] {
            assert!(!layer.contains(bad), "read layer uses {bad}");
        }
        // The only thing read off the message is kind/on/scheme.
        let reads: Vec<&str> = layer.matches("data.").collect();
        assert_eq!(reads.len(), 3, "unexpected message reads: {reads:?}");
        // Fetched once and cached.
        assert!(layer.contains("if (READ_CSS !== null) { readOn(scheme, pin); return; }"));
    }

    #[test]
    fn runtime_announces_read_ready_once_at_load() {
        let tail = runtime_between("function readReady", "// Link-peek relay");
        assert!(tail.contains("kind: 'kb:read-ready'"));
        assert!(tail.contains("document.readyState === 'loading'"));
        assert!(tail.contains("addEventListener('DOMContentLoaded', readReady)"));
        assert!(tail.contains("}, SEND)"));
        assert_eq!(runtime_js("*").matches("kb:read-ready").count(), 1);
    }

    #[test]
    fn runtime_acks_on_at_ready_for_a_page_styled_at_serve_time() {
        let tail = runtime_between("function readReady", "// Link-peek relay");
        let ready = tail.find("kind: 'kb:read-ready'").expect("ready post");
        let ack = tail
            .find("if (READ_SERVED && document.getElementById(READ_STYLE_ID) && !readOptedOut()) readAck('on');")
            .expect("served-page ack");
        assert!(
            ready < ack,
            "the ack must follow the ready, which resets parent state"
        );
    }

    #[test]
    fn runtime_key_lane_forwards_a_closed_list_of_bare_reader_keys() {
        let lane = runtime_between("var FWD_KEYS", "function readReady");
        assert!(
            lane.contains("var FWD_KEYS = ['r', 'o', 'b', '[', ']', 'n', 'p', 'u', 'x'];"),
            "{lane}"
        );
        for guard in [
            "FWD_KEYS.indexOf(e.key) < 0",
            "e.ctrlKey || e.metaKey || e.altKey || e.shiftKey",
            "e.isComposing || e.defaultPrevented",
            "tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT'",
            "t.isContentEditable",
            "e.key === 'r' && readOptedOut()",
            "{ passive: true }",
        ] {
            assert!(lane.contains(guard), "key lane lost {guard}");
        }
        assert!(!lane.contains("preventDefault"));
        assert!(!lane.contains("stopPropagation"));
        // The posted key is the pressed one, drawn from the list - one post.
        assert_eq!(lane.matches("kb:key").count(), 1);
        assert!(lane.contains("{ kind: 'kb:key', key: e.key }"));
    }

    #[test]
    fn runtime_bails_house_pages_and_never_double_styles() {
        let un = runtime_between("function readHouse", "function readTopBlock");
        assert!(un.contains("b.classList.contains('kb-md-prose')"));
        assert!(un.contains("document.querySelector('main.ses-flow')"));
        assert!(un.contains("if (readHouse()) return 'house';"));
        // The author's opt-out still outranks it.
        assert!(un.find("return 'author'").unwrap() < un.find("return 'house'").unwrap());
        // A page the daemon already styled takes the idempotent branch (the
        // style element exists) before any suitability check runs.
        let msg = runtime_between(
            "function onReadMessage",
            "window.addEventListener('message', onReadMessage)",
        );
        assert!(
            msg.find("document.getElementById(READ_STYLE_ID)").unwrap()
                < msg.find("readUnsuitable()").unwrap()
        );
        // A serve-time-styled page is remembered at startup and skips the
        // suitability check on re-enable (off-then-on must always work).
        let js = runtime_between("var READ_SERVED", "function readHouse");
        assert!(js.contains("getAttribute('data-kb-read') === 'auto'"));
        assert!(msg.contains("READ_SERVED ? (readOptedOut() ? 'author' : '') : readUnsuitable()"));
        // A Markdown page follows the SPA scheme without gaining a sheet.
        assert!(msg.contains("why === 'house' && document.body.classList.contains('kb-md-prose')"));
    }

    #[test]
    fn runtime_stays_under_its_size_budget() {
        let n = runtime_js("*").len();
        assert!(n < 32 * 1024, "runtime grew to {n} bytes");
    }

    #[test]
    fn reading_css_is_scoped_inert_and_small() {
        assert!(READING_CSS.len() < 4096, "{} bytes", READING_CSS.len());
        let compact: String = READING_CSS.split_whitespace().collect::<Vec<_>>().join("");
        for bad in [
            "display:none",
            "visibility",
            "@import",
            "url(",
            "@font-face",
        ] {
            assert!(!compact.contains(bad), "reading.css contains {bad}");
        }
        let lower = READING_CSS.to_lowercase();
        assert!(!lower.contains("template") && !lower.contains("kb-prompt"));
        // No nested at-rules: the sheet is flat rules only (no @media, no
        // @supports), so every `}` closes exactly one top-level rule and the
        // per-rule scoping check below is sound. Fonts and the dark palette
        // for a serve-time page are appended elsewhere, never in this file.
        assert!(!READING_CSS.contains('@'), "reading.css has an at-rule");
        let mut depth = 0i32;
        for ch in READING_CSS.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            assert!((0..=1).contains(&depth), "nested block in reading.css");
        }
        assert_eq!(depth, 0, "unbalanced braces");
        let mut rules = 0;
        for rule in READING_CSS.split('}') {
            let rule = rule.trim();
            if rule.is_empty() {
                continue;
            }
            rules += 1;
            let selectors = rule.split('{').next().unwrap();
            // Split on top-level commas only; `:is(a, b)` keeps its own.
            let mut groups = vec![String::new()];
            let mut depth = 0i32;
            for ch in selectors.chars() {
                match ch {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    ',' if depth == 0 => {
                        groups.push(String::new());
                        continue;
                    }
                    _ => {}
                }
                groups.last_mut().unwrap().push(ch);
            }
            for sel in &groups {
                assert!(
                    sel.trim().starts_with("html[data-kb-read]"),
                    "unscoped selector {sel:?}"
                );
            }
        }
        assert!(rules >= 8, "only {rules} rules parsed");
        // dark differs from light by variables only.
        let dark = READING_CSS
            .split('}')
            .find(|r| {
                r.trim()
                    .starts_with("html[data-kb-read][data-kb-read=\"dark\"]")
            })
            .expect("dark block");
        for decl in dark.split('{').nth(1).unwrap().split(';') {
            let d = decl.trim();
            assert!(
                d.is_empty() || d.starts_with("--kb-read-") || d.starts_with("color-scheme"),
                "{d}"
            );
        }
    }

    // --- READ1b: one house voice ----------------------------------------

    /// `name: value;` out of the first block whose selector starts with `sel`.
    fn decl(css: &str, sel: &str, name: &str) -> String {
        let start = css.find(sel).unwrap_or_else(|| panic!("no block {sel}"));
        let rest = &css[start..];
        let block = &rest[rest.find('{').unwrap() + 1..];
        let block = &block[..block.find('}').unwrap()];
        for d in block.split(';') {
            if let Some((k, v)) = d.split_once(':') {
                if k.trim() == name {
                    return v.trim().to_string();
                }
            }
        }
        panic!("no {name} in {sel}");
    }

    #[test]
    fn markdown_and_reading_sheets_share_one_voice() {
        let md = kb_core::markdown::PROSE_CSS;
        let rd = READING_CSS;
        // Serif stack, size, leading, measure: identical strings in both.
        let serif = decl(md, ":root", "--md-font-serif");
        assert!(
            rd.matches(serif.as_str()).count() >= 2,
            "serif stack {serif}"
        );
        assert!(serif.starts_with("\"Source Serif 4\""));
        let mono = decl(md, ":root", "--md-font-mono");
        assert!(rd.contains(mono.as_str()), "mono stack {mono}");
        let size = decl(rd, "html[data-kb-read] body", "font-size");
        assert_eq!(size, "clamp(17px, 1.1vw + 14px, 20px)");
        assert_eq!(decl(md, "body.kb-md-prose", "font-size"), size);
        let lh = decl(rd, "html[data-kb-read] body", "line-height");
        assert_eq!(decl(md, "body.kb-md-prose", "line-height"), lh);
        let measure = decl(rd, "html[data-kb-read] body", "max-width");
        assert_eq!(decl(md, ".kb-md-doc", "max-width"), measure);
        assert!(measure.starts_with("min(68ch,"));
        // Palettes: light and dark, token by token.
        let pairs = [
            ("--kb-read-bg", "--md-bg"),
            ("--kb-read-fg", "--md-ink"),
            ("--kb-read-muted", "--md-ink-soft"),
            ("--kb-read-link", "--md-link"),
            ("--kb-read-code-bg", "--md-code-bg"),
        ];
        for (r, m) in pairs {
            assert_eq!(
                decl(rd, "html[data-kb-read] {", r),
                decl(md, ":root {", m),
                "light {r} vs {m}"
            );
            let dark = decl(rd, "html[data-kb-read][data-kb-read=\"dark\"]", r);
            assert_eq!(
                decl(md, ":root[data-kb-read=\"dark\"]", m),
                dark,
                "dark {r} vs {m}"
            );
            assert_eq!(
                decl(md, ":root:not([data-kb-read=\"light\"])", m),
                dark,
                "prefers-dark {r} vs {m}"
            );
        }
    }

    #[test]
    fn markdown_sheet_is_dark_on_both_keys() {
        let md = kb_core::markdown::PROSE_CSS;
        assert!(md.contains("@media (prefers-color-scheme: dark)"));
        assert!(md.contains(":root[data-kb-read=\"dark\"]"));
        // The OS-dark block yields to an explicit light pin from the SPA.
        assert!(md.contains(":root:not([data-kb-read=\"light\"])"));
    }

    #[test]
    fn served_reading_css_appends_the_house_fonts_and_nothing_remote() {
        let css = reading_css_served();
        assert!(css.starts_with("html[data-kb-read]"));
        assert!(css.contains("@font-face"));
        assert!(css.contains("font-display: swap"));
        let urls: Vec<&str> = css.split("url(").skip(1).collect();
        assert!(urls.len() >= 8, "{} font urls", urls.len());
        for u in urls {
            assert!(u.starts_with(FONTS_PATH_PREFIX), "non-house url: {u}");
            let name = u[FONTS_PATH_PREFIX.len()..].split(')').next().unwrap();
            assert!(house_font_name_ok(name), "{name}");
        }
        assert!(!css.contains("@import") && !css.contains("http"));
    }

    #[test]
    fn inline_house_css_rekeys_only_the_dark_palette_for_auto() {
        let inline = house_inline_css();
        assert!(inline.starts_with(reading_css_served()));
        let tail = &inline[reading_css_served().len()..];
        assert!(tail.contains("@media (prefers-color-scheme: dark)"));
        assert!(tail.contains("html[data-kb-read=\"auto\"]"));
        for token in [
            "--kb-read-bg: #16181c",
            "--kb-read-link: #a9cbff",
            "color-scheme: dark",
        ] {
            assert!(tail.contains(token), "auto-dark lost {token}: {tail}");
        }
    }

    #[test]
    fn house_font_names_cannot_leave_the_fonts_directory() {
        assert!(house_font_name_ok("SourceSerif4-400-normal-latin.woff2"));
        assert!(house_font_name_ok(
            "JetBrainsMono-400-normal-latin-ext.woff2"
        ));
        for bad in [
            "",
            "../etc/passwd",
            "SourceSerif4-../x.woff2",
            "SourceSerif4-400/x.woff2",
            "InterTight-400-normal-latin.woff2",
            "SourceSerif4-400-normal-latin.woff",
            "SourceSerif4-400-normal-latin.woff2/",
            "SourceSerif4-4%2e%2e.woff2",
        ] {
            assert!(!house_font_name_ok(bad), "{bad}");
        }
    }

    #[test]
    fn forwarded_key_list_matches_the_spa_whitelist() {
        let js = runtime_js("*");
        let a = js.find("var FWD_KEYS = [").unwrap() + "var FWD_KEYS = [".len();
        // `]` is itself in the list, so read to the closing `];`.
        let end = js[a..].find("];").unwrap();
        let runtime_keys: Vec<String> = js[a..a + end]
            .split(',')
            .map(|k| k.trim().trim_matches('\'').to_string())
            .collect();
        let ts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/src/lib/artifactKeys.ts"
        ))
        .expect("web whitelist source");
        let b = ts.find("FORWARDED_KEYS: readonly string[] = [").unwrap();
        let block = &ts[b..b + ts[b..].find("];").unwrap()];
        let spa_keys: Vec<String> = block
            .lines()
            .skip(1)
            .map(|l| l.trim().trim_end_matches(',').trim_matches('"').to_string())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(runtime_keys, spa_keys);
        assert_eq!(runtime_keys.len(), 9);
    }

    // --- IDEA6: the citation is the door ---------------------------------

    // invariant:20 runtime-doors-spliced
    #[test]
    fn runtime_splices_code_doors() {
        let js = runtime_js("*");
        assert!(js.contains(DOORS_JS));
        assert_eq!(js.matches("kbInstallCodeDoors(TARGET);").count(), 1);
        // Installed inside the IIFE, after the link relay, before it closes.
        assert!(js.find("kbInstallCodeDoors(TARGET);") > js.find("addEventListener('click'"));
        assert!(js.trim_end().ends_with("})();"));
    }

    // invariant:20 runtime-doors-attribute-only
    #[test]
    fn code_doors_block_is_attribute_only() {
        let code: String = DOORS_JS
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for bad in [
            "createElement",
            "appendChild",
            "insertBefore",
            "replaceChild",
            "replaceWith",
            "removeChild",
            ".remove(",
            "innerHTML",
            "outerHTML",
            "insertAdjacent",
            "textContent =",
            "postMessage(",
            "location.",
        ] {
            assert!(!code.contains(bad), "doors block uses {bad}");
        }
    }

    // invariant:20 runtime-doors-guard-inbound
    #[test]
    fn code_doors_guard_inbound_messages() {
        let d = DOORS_JS;
        assert!(d.contains("ev.source !== window.parent"));
        assert!(d.contains("TARGET !== '*' && ev.origin !== TARGET"));
        assert!(d.contains("u.protocol !== 'http:' && u.protocol !== 'https:'"));
        assert!(d.contains("'noopener,noreferrer'"));
        assert!(d.contains("data.kind !== 'kb:coderefs'"));
    }

    // invariant:20 runtime-doors-golden
    #[test]
    fn code_doors_golden_matches_extractor() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("runtime_doors.golden.json")).expect("golden json");
        assert_eq!(golden["schema"], "kb-coderef-doors-golden/1");
        let cases = golden["cases"].as_array().expect("cases");
        assert!(cases.len() >= 5);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let body = case["body"].as_str().unwrap();
            let e = kb_core::coderefs::extract(&format!("<html><body>{body}</body></html>"));
            let got: Vec<(u64, String, bool)> = e
                .refs
                .iter()
                .map(|r| (u64::from(r.ordinal), r.raw_text.clone(), r.declared))
                .collect();
            let want: Vec<(u64, String, bool)> = case["refs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    (
                        r["ordinal"].as_u64().unwrap(),
                        r["raw"].as_str().unwrap().to_string(),
                        r["declared"].as_bool().unwrap(),
                    )
                })
                .collect();
            assert_eq!(got, want, "case {name}");
        }
    }
}
