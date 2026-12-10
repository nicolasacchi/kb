import { Fragment } from "react";
import { Icon } from "@kb/ui/icons";

// FolderBreadcrumb — renders the active folder path as a clickable trail:
// `recent › ideas › jira-to-github-projects`. `recent` clears the folder
// filter; each ancestor segment jumps to that folder; the last segment is the
// current location (not a link).
//
// Two homes: the phone's page header (the unicode ` › ` separator, unchanged)
// and, on desktop (DK-LIB-A), the Library ViewBar's lead (`bar`), where the
// separators are `Chevron` icons and the trail is one nav landmark that
// ellipsizes before it can wrap the bar.

type Props = {
  /// Active folder path, e.g. "ideas/jira-to-github-projects".
  path: string;
  /// Navigate to `folder`, or `null` to clear the folder filter.
  onNavigate: (folder: string | null) => void;
  /// Desktop ViewBar lead: icon separators inside a `nav`.
  bar?: boolean;
};

export default function FolderBreadcrumb({ path, onNavigate, bar }: Props) {
  const segments = path.split("/").filter(Boolean);
  const sep = (key: string) =>
    bar ? (
      <span key={key} className="gallery-crumb-sep" aria-hidden="true">
        <Icon.Chevron />
      </span>
    ) : (
      <span key={key} className="gallery-crumb-sep" aria-hidden="true">
        {" › "}
      </span>
    );
  const trail = (
    <>
      <button type="button" className="gallery-crumb" onClick={() => onNavigate(null)}>
        recent
      </button>
      {segments.map((seg, i) => {
        const isLast = i === segments.length - 1;
        const cumulative = segments.slice(0, i + 1).join("/");
        return (
          <Fragment key={cumulative}>
            {sep(`s-${cumulative}`)}
            {isLast ? (
              <span className="gallery-h1-accent" {...(bar ? { title: path } : {})}>
                {seg}
              </span>
            ) : (
              <button type="button" className="gallery-crumb" onClick={() => onNavigate(cumulative)}>
                {seg}
              </button>
            )}
          </Fragment>
        );
      })}
    </>
  );
  if (!bar) return trail;
  return (
    <nav className="gallery-crumbs" aria-label="folder">
      {trail}
    </nav>
  );
}
