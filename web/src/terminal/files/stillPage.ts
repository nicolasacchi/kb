// A web page from a file, drawn so that it can do nothing. Anybody can have written it, so three walls stand before
// kb. A script would have to pass the first two:
//
// 1. The frame (`StillPage` in review/SeeFileLayer.tsx) has `sandbox=""`: no scripts, no forms, no windows, no way to
//    move kb's page, and an origin of its own, so kb's address, storage and login are out of its reach.
// 2. The policy put first into the document loads nothing: only styles and pictures that are inside the file.
// 3. What could still leave the frame by a press is taken out: a link would open its address in the frame, which
//    neither of the two forbids. A link to a place in the page goes too: it would add steps to the browser's Back.
//
// The page never becomes a part of kb's own document: it is read into one that runs and loads nothing, and handed to
// the frame as text.

/** `default-src 'none'` covers scripts, frames, requests, objects and workers. */
export const STILL_POLICY = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; media-src data:; form-action 'none'";

/** Not drawn at all. A template is also where an artifact keeps its prompt, and where a hidden tree could wait. */
const GONE = "script, template, base, link, meta[http-equiv], iframe, frame, frameset, object, embed, portal, fencedframe";
const MATHML = "http://www.w3.org/1998/Math/MathML";

const isLink = (el: Element): boolean => el.localName === "a" || el.localName === "area" || el.namespaceURI === MATHML;

/** One reading of it. `took`: something was taken out. */
function strip(html: string): { page: string; took: boolean } {
  const doc = new DOMParser().parseFromString(html, "text/html");
  let took = false;
  for (const el of [...doc.querySelectorAll(GONE)]) {
    // Our own policy, on a second reading.
    if (el !== doc.head.firstElementChild || el.getAttribute("content") !== STILL_POLICY) took = true;
    el.remove();
  }
  for (const el of doc.querySelectorAll("*")) {
    // An animation can give a link its address back.
    if (/^(?:animate|set)$/i.test(el.localName) && /href/i.test(el.getAttribute("attributeName") ?? "")) {
      el.remove();
      took = true;
      continue;
    }
    for (const { name, value } of [...el.attributes]) {
      if (!/^(?:xlink:)?href$/i.test(name)) continue;
      // `<use href="#icon">` and a picture inside the file are parts of the drawing.
      if (isLink(el) || !/^\s*(?:#|data:image\/)/i.test(value)) {
        el.removeAttribute(name);
        took = true;
      }
    }
  }
  const policy = doc.createElement("meta");
  policy.setAttribute("http-equiv", "Content-Security-Policy");
  policy.setAttribute("content", STILL_POLICY);
  doc.head.prepend(policy);
  // Without the doctype an old page keeps its old way of measuring.
  return { page: `${doc.doctype === null ? "" : "<!doctype html>"}${doc.documentElement.outerHTML}`, took };
}

/** So often a page is read before it is given up. An honest one needs two. */
const READINGS = 6;
const REFUSED = "<!doctype html><p>This page cannot be drawn here. Open Source to read it.</p>";

/**
 * The text of the frame's document. The frame reads that text once more, and a page can be written so that what is
 * only words in one reading is a link in the next (a form in a form, MathML around a style). So the very text the
 * frame gets has been read here before, and nothing was found in it to take out.
 */
export function stillPage(html: string): string {
  let { page } = strip(html);
  for (let i = 1; i < READINGS; i += 1) {
    const again = strip(page);
    if (!again.took) return page;
    page = again.page;
  }
  return strip(REFUSED).page;
}
