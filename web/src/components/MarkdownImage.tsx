import { createContext, useContext } from "react";
import type { ComponentPropsWithoutRef, ReactNode } from "react";

// How Markdown that agents can write (comments, slate posts, notes) shows an
// image. An `<img>` is fetched the moment it renders, so one on another host
// tells that host the reader's address and carries whatever the author put in
// the URL. Only a same-origin image is loaded; any other is a link the reader
// may choose to open. The Conversation view keeps the same rule
// (terminal/convview/ConvMarkdown.tsx never renders an `<img>`).

const InLinkContext = createContext(false);

/** Wrap a Markdown link's children: anchors cannot nest, so an image in a link label is plain text. */
export function LinkLabel({ children }: { children?: ReactNode }) {
  return <InLinkContext.Provider value={true}>{children}</InLinkContext.Provider>;
}

function resolveSrc(src: string): URL | null {
  try {
    return new URL(src, window.location.href);
  } catch {
    return null;
  }
}

/** Module-level on purpose: an inline override would remount every image on each render. */
export default function MarkdownImage({
  // react-markdown passes the hast node; it must not reach the DOM element.
  node: _node,
  ...img
}: ComponentPropsWithoutRef<"img"> & { node?: unknown }) {
  const inLink = useContext(InLinkContext);
  // Empty when react-markdown refused the scheme (`data:`, `javascript:`).
  const src = typeof img.src === "string" ? img.src : "";
  const url = src ? resolveSrc(src) : null;
  if (url && url.origin === window.location.origin) return <img {...img} />;
  const label = img.alt || src || "image";
  if (inLink || !url || !/^https?:$/.test(url.protocol)) return <span>{label}</span>;
  return (
    <a href={url.href} target="_blank" rel="noreferrer noopener" title={url.href}>
      {label}
    </a>
  );
}
