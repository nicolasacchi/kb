// BROWSEROOT — the Files tab's "Location" switcher: the project folder,
// what is attached to the terminal and (only when the operator configured `[terminal.files]
// browse_roots`) one button per extra root, labelled with its basename. With
// no extra roots it renders exactly the two buttons the tab always had, so the
// default DOM is unchanged. A root is an index and a basename: the browser
// never learns an absolute path of an extra root. Labels are DATA (rendered
// through `displayName`, never as HTML).

import type { ReactElement, ReactNode } from "react";
import type { BrowseRootLabel } from "../../api/generated/BrowseRootLabel";
import { displayName } from "./displayName";
import { browseRoot, type FilesRoot } from "./filesApi";

export function rootLabel(root: FilesRoot, labels: readonly BrowseRootLabel[]): string {
  if (root === "cwd") return "Project folder";
  if (root === "up") return "Attached here";
  const index = Number(root.slice("browse:".length));
  const found = labels.find((l) => l.index === index);
  return found ? found.label : `Location ${index + 1}`;
}

export function RootSwitcher({
  root,
  labels,
  onSwitch,
  children,
}: {
  root: FilesRoot;
  labels: readonly BrowseRootLabel[];
  onSwitch: (r: FilesRoot) => void;
  /** The trailing controls of the group (Refresh). */
  children?: ReactNode;
}): ReactElement {
  return (
    <div className="kb-filesrail__tools" role="group" aria-label="Location">
      <button type="button" className="kb-filesrail__btn" data-testid="files-root-cwd" aria-pressed={root === "cwd"} onClick={() => onSwitch("cwd")}>
        Project folder
      </button>
      <button type="button" className="kb-filesrail__btn" data-testid="files-root-up" aria-pressed={root === "up"} onClick={() => onSwitch("up")}>
        Attached here
      </button>
      {labels.map((l) => (
        <button
          key={l.index}
          type="button"
          className="kb-filesrail__btn"
          data-testid={`files-root-browse-${l.index}`}
          aria-pressed={root === browseRoot(l.index)}
          onClick={() => onSwitch(browseRoot(l.index))}
        >
          {displayName(l.label)}
        </button>
      ))}
      {children}
    </div>
  );
}
