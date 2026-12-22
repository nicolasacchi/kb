// GSPA2 — the Preview of a drop's body: the app's own react-markdown pipeline, switched down to what an unknown
// author's text may be allowed to do. This is the ONE place a guest-written string reaches a Markdown renderer.
//
//   - no `rehype-raw`: raw HTML in the text is shown as text (react-markdown turns a raw node into a text node),
//     so there is no element a drop can add;
//   - images are off: an image is shown as its alt text and its address, never fetched;
//   - every link is inert: the text of the link followed by its full address, as text, not clickable;
//   - headings are plain bold lines, so a drop cannot add a heading to the page's own outline;
//   - the source goes through `cleanBody` first, so a control, bidi or invisible character is a visible escape.
//
// The file lives in its own folder because `guests.source.test.ts` guards the folder above it with "no Markdown
// renderer here"; `preview.source.test.ts` guards this one.

import type { ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import type { Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { cleanBody, cleanText } from "../../../lib/guestBoard";

// The address is only ever printed as text, so it is shown as the author wrote it (react-markdown's default would
// blank a `javascript:` address, which hides exactly what the operator should see).
const showAddress = (url: string): string => url;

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
      <ReactMarkdown remarkPlugins={[remarkGfm]} urlTransform={showAddress} components={components}>
        {cleanBody(source)}
      </ReactMarkdown>
    </div>
  );
}

export default GuestPreview;
