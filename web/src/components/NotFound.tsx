import { Link, useLocation } from "react-router-dom";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../hooks/useDocumentTitle";

// The page for an address that leads nowhere: it names the address (a typo is seen at once) and offers the two places
// where the thing meant can be found.
export default function NotFound() {
  const { pathname } = useLocation();
  // The last word of the address is the best guess at what was wanted.
  const last = pathname.split("/").filter(Boolean).pop() ?? "";
  let words = last;
  try {
    words = decodeURIComponent(last);
  } catch {
    // a broken escape: search for it as it stands
  }
  words = words.replace(/\.(html?|md)$/i, "").replace(/[-_]+/g, " ").trim();
  useDocumentTitle("Page not found");
  return (
    <main id="main" className="body body--full kb-notfound">
      <StateCard
        kind="empty"
        headingLevel={1}
        title="There is no page here"
        reason={
          <>
            Nothing answers to <code className="kb-notfound__path">{pathname}</code>. It may have been moved, or the
            address has a typo.
          </>
        }
        renderLink={(href, children) => <Link to={href}>{children}</Link>}
        actions={[
          { key: "library", label: "Go to the Library", href: "/" },
          ...(words ? [{ key: "search", label: `Search for “${words}”`, href: `/search?q=${encodeURIComponent(words)}` }] : []),
        ]}
      />
    </main>
  );
}
