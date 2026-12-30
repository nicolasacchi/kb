import { Fragment } from "react";
import { Icon } from "@kb/ui/icons";

// The path of the open folder: `All folders > ideas > jira-to-github-projects`. The first clears the folder, each
// folder before the last opens that folder; the last is where you are, not a link.

type Props = {
  /// Active folder path, e.g. "ideas/jira-to-github-projects".
  path: string;
  /// Navigate to `folder`, or `null` to clear the folder filter.
  onNavigate: (folder: string | null) => void;
};

export default function FolderBreadcrumb({ path, onNavigate }: Props) {
  const segments = path.split("/").filter(Boolean);
  return (
    <nav className="gallery-crumbs" aria-label="folder">
      <button type="button" className="gallery-crumb" onClick={() => onNavigate(null)}>
        All folders
      </button>
      {segments.map((seg, i) => {
        const here = segments.slice(0, i + 1).join("/");
        return (
          <Fragment key={here}>
            <span className="gallery-crumb-sep" aria-hidden="true">
              <Icon.Chevron />
            </span>
            {i === segments.length - 1 ? (
              <span className="gallery-h1-accent" title={path} aria-current="page">
                {seg}
              </span>
            ) : (
              <button type="button" className="gallery-crumb" onClick={() => onNavigate(here)}>
                {seg}
              </button>
            )}
          </Fragment>
        );
      })}
    </nav>
  );
}
