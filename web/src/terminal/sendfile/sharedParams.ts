// SHAREFILE — the query the server's share-target redirect leaves on
// /send-file: `?shared=ok&n=<count>&k=<artifact id>...[&of=<total>][&skipped=too-large]` or
// `?shared=refused&reason=<code>`. Only closed codes and artifact ids ride
// the URL (never a name or a path). Pure and total: anything malformed is
// `null`, so a hand-edited URL shows the ordinary page.

export const SHARE_REASONS = ["not-admitted", "not-configured", "too-large", "quota", "failed"] as const;
export type Reason = (typeof SHARE_REASONS)[number];

export type SharedParams = { state: "ok"; ids: string[]; of: number | null; skipped: "too-large" | null } | { state: "refused"; reason: Reason } | null;

/** An artifact id is a short token; anything else is not an id. */
const ID_RE = /^[A-Za-z0-9_-]{1,64}$/;
/** More ids than one share can carry (the server caps a request at 50 files). */
export const MAX_SHARED_IDS = 50;

export function parseSharedParams(search: string): SharedParams {
  let p: URLSearchParams;
  try {
    p = new URLSearchParams(search);
  } catch {
    return null;
  }
  const state = p.get("shared");
  if (state === "refused") {
    const reason = p.get("reason");
    return reason !== null && (SHARE_REASONS as readonly string[]).includes(reason) ? { state: "refused", reason: reason as Reason } : null;
  }
  if (state === "ok") {
    const ids: string[] = [];
    for (const k of p.getAll("k")) {
      if (ID_RE.test(k) && !ids.includes(k)) ids.push(k);
    }
    const ofRaw = p.get("of");
    const ofN = ofRaw !== null && /^[0-9]{1,3}$/.test(ofRaw) ? Number(ofRaw) : null;
    const of = ofN !== null && ofN > ids.length && ofN <= MAX_SHARED_IDS ? ofN : null;
    return ids.length > 0 && ids.length <= MAX_SHARED_IDS ? { state: "ok", ids, of, skipped: p.get("skipped") === "too-large" ? "too-large" : null } : null;
  }
  return null;
}

/** The params this page owns; dropped from the URL once read. */
export const SHARED_PARAM_NAMES = ["shared", "reason", "n", "k", "of", "skipped"] as const;

/** `href` with the share params removed (pure; the caller applies it with `history.replaceState`). */
export function withoutSharedParams(href: string): string {
  const url = new URL(href);
  for (const n of SHARED_PARAM_NAMES) url.searchParams.delete(n);
  return url.toString();
}

/** One human sentence per refusal reason; no terminal wording beyond "not available". */
export function refusalSentence(reason: Reason): string {
  switch (reason) {
    case "not-admitted":
      return "Terminal file transfer is not available here, so the shared file was not kept.";
    case "not-configured":
      return "This server has no files corpus set up for terminals, so the shared file was not kept.";
    case "too-large":
      return "A shared file is over the 32 MiB limit, so nothing was kept.";
    case "quota":
      return "The files corpus is full, so the shared file was not kept.";
    case "failed":
      return "Keeping the shared file failed, so it was not kept. Try sharing it again.";
  }
}
