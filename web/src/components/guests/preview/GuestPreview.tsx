// GSPA2 — the Preview of a drop's body: the app's own react-markdown pipeline, switched down to what an unknown
// author's text may be allowed to do. This is the ONE place a guest-written string reaches a Markdown renderer.
//
//   - no `rehype-raw`: raw HTML in the text is shown as text (react-markdown turns a raw node into a text node),
//     so there is no element a drop can add;
//   - images are off: an image is shown as its alt text and its address, never fetched;
//   - every link is inert: the text of the link followed by its full address, as text, not clickable;
//   - headings are plain bold lines, so a drop cannot add a heading to the page's own outline;
//   - the source goes through `cleanBody` first, so a control, bidi or invisible character is a visible escape,
//     after its line ends are normalised (a CRLF body would otherwise print a `\u{d}` at every line);
//   - no element carries a property that came from the text: a small rehype step keeps only what the components
//     below read, so a footnote label (an `id`), a code fence's info word (a class name) or a data attribute never
//     becomes an attribute of the page.
//
// The file lives in its own folder because `guests.source.test.ts` guards the folder above it with "no Markdown
// renderer here"; `guests.drops.source.test.ts` guards this one. `PreviewPane` is the door: it refuses a text
// that is too large to draw and catches a renderer that throws.

import type { ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import type { Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { cleanBody, cleanText } from "../../../lib/guestBoard";

// The address is only ever printed as text, so it is shown as the author wrote it (react-markdown's default would
// blank a `javascript:` address, which hides exactly what the operator should see).
const showAddress = (url: string): string => url;

// The properties a component below reads (or that mean something to the table): everything else is dropped.
const KEPT = new Set(["href", "src", "alt", "checked", "type", "align"]);

interface HastNode {
  type?: string;
  properties?: Record<string, unknown>;
  children?: HastNode[];
}

/**
 * A rehype step: every element keeps only the properties in `KEPT`. Iterative, so the depth of the tree (which a
 * guest chooses) cannot overflow the stack here.
 */
export function keepNeededProperties() {
  return (tree: HastNode): void => {
    const stack: HastNode[] = [tree];
    for (let n = stack.pop(); n !== undefined; n = stack.pop()) {
      if (n.properties !== undefined) {
        for (const name of Object.keys(n.properties)) {
          if (!KEPT.has(name)) delete n.properties[name];
        }
      }
      if (n.children !== undefined) for (const c of n.children) stack.push(c);
    }
  };
}

function Heading({ children }: { children?: ReactNode }) {
  return (
    <p className="kb-guests__preview-h">
      <strong>{children}</strong>
    </p>
  );
}

const components: Components = {
  a({ href, children }) {
    return (
      <span className="kb-guests__inert-link" data-testid="guests-preview-link">
        {children} <span className="kb-guests__addr">({cleanText(href ?? "")})</span>
      </span>
    );
  },
  img({ src, alt }) {
    return (
      <span className="kb-guests__inert-image" data-testid="guests-preview-image">
        [image: {cleanText(alt ?? "")} ({cleanText(typeof src === "string" ? src : "")})]
      </span>
    );
  },
  // A task-list box is an input: shown as a character instead.
  input({ checked }) {
    return <span>{checked ? "[x]" : "[ ]"}</span>;
  },
  h1: Heading,
  h2: Heading,
  h3: Heading,
  h4: Heading,
  h5: Heading,
  h6: Heading,
};

export function GuestPreview({ source }: { source: string }) {
  return (
    <div className="kb-guests__preview" data-testid="guests-preview">
      <ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={[keepNeededProperties]} urlTransform={showAddress} components={components}>
        {cleanBody(source.replace(/\r\n?/g, "\n"))}
      </ReactMarkdown>
    </div>
  );
}

export default GuestPreview;
