import { useSearchParams } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { collapsedKey } from "../lib/frontpageKeys";
import "../styles/libraryPlaceholders.css";

// What the Library shows until its data is there: quiet shapes with the sizes of the real thing, so nothing jumps
// when the content arrives. app.tsx draws them while the route's code loads, the Library and the Front Page while
// their first request runs. Nothing here fetches.

const CARDS = 12;

/** Cards (or index rows) that have not arrived yet. */
export function CardPlaceholders({ list = false }: { list?: boolean }) {
  if (list) return <LoadingRows rows={16} rowHeight="32px" label="Loading artifacts" />;
  return (
    <div className="kb-wait kb-wait__cards" role="status" aria-label="Loading artifacts">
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

/** The whole opening band, for the moment before the knowledge base is even known. */
export function FrontPagePlaceholder({ kb }: { kb: string | null }) {
  let collapsed = false;
  try {
    collapsed = localStorage.getItem(collapsedKey(kb)) === "1";
  } catch {
    // storage denied: the band opens
  }
  return (
    <div className="kb-fp">
      <div className="kb-fp__mast kb-wait__mast" />
      {!collapsed && (
        <div className="kb-fp__page">
          <div className="kb-fp__main">
            <StoryPlaceholder />
          </div>
        </div>
      )}
    </div>
  );
}

/** Any of these in the address and the Library opens without its Front Page (see `showsFrontPage`). */
const FILTERS = ["folder", "tags", "caps", "q", "category", "read", "since", "from", "to", "sort", "ids", "index"];

/** The route's own placeholder: the bar, the band where there will be one, and the cards. */
export function LibraryPlaceholder() {
  const [params] = useSearchParams();
  const view = params.get("view");
  const cards = view === null || view === "grid";
  return (
    <div className="gallery" aria-busy="true">
      <div className="kb-wait kb-wait__bar" />
      {(cards || view === "list") && (
        <>
          {!FILTERS.some((k) => params.has(k)) && <FrontPagePlaceholder kb={params.get("kb")} />}
          <CardPlaceholders list={!cards} />
        </>
      )}
    </div>
  );
}
