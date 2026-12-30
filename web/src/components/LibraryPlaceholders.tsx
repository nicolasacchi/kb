import { useSearchParams } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import "../styles/libraryPlaceholders.css";

// What the Library shows until its data is there: quiet shapes with the sizes of the real thing, so nothing jumps
// when the content arrives. app.tsx draws them while the route's code loads, the Library and its Front page while
// their first request runs. Nothing here fetches.

const CARDS = 12;

/** Cards (or index rows) that have not arrived yet. */
export function CardPlaceholders({ list = false }: { list?: boolean }) {
  if (list) return <LoadingRows rows={16} rowHeight="32px" label="Loading documents" />;
  return (
    <div className="kb-wait kb-wait__cards" role="status" aria-label="Loading documents">
      {Array.from({ length: CARDS }, (_, i) => (
        <span key={i} className="kb-wait__card" />
      ))}
    </div>
  );
}

/** The Front Page's story and its four features, without the masthead above them. */
export function StoryPlaceholder() {
  return (
    <div className="kb-wait kb-wait__story" role="status" aria-label="Loading the front page">
      <span className="kb-wait__line kb-wait__line--kicker" />
      <span className="kb-wait__line kb-wait__line--lead" />
      <span className="kb-wait__line kb-wait__line--text" />
      <span className="kb-wait__features">
        {Array.from({ length: 4 }, (_, i) => (
          <span key={i} className="kb-wait__feature">
            <span className="kb-wait__line kb-wait__line--kicker" />
            <span className="kb-wait__line kb-wait__line--title" />
            <span className="kb-wait__line kb-wait__line--text" />
          </span>
        ))}
      </span>
    </div>
  );
}

/** The route's own placeholder: the head of the page, then the rows or the cards. */
export function LibraryPlaceholder() {
  const [params] = useSearchParams();
  const view = params.get("view") ?? "docs";
  return (
    <div className="gallery kb-lib" data-view={view} aria-busy="true">
      <div className="kb-wait kb-wait__head">
        <span className="kb-wait__line kb-wait__line--name" />
        <span className="kb-wait__bar" />
        <span className="kb-wait__line kb-wait__line--tools" />
      </div>
      {view === "docs" && <LoadingRows rows={8} rowHeight="56px" label="Loading documents" />}
      {(view === "grid" || view === "list") && <CardPlaceholders list={view === "list"} />}
    </div>
  );
}
