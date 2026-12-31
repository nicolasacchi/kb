// New project, from a repository: its address, or one of the person's own by typing. What will be made stands under
// it before anything is fetched. The check and the start are the dialog's (hub/LaunchDialog.tsx).

import { useId, type ReactElement, type ReactNode } from "react";
import { shownFolder } from "../starts/startsModel";
import { wantedPart } from "./cloneWords";
import type { FromRepo } from "./useFromRepo";
import "../starts/newProject.css";
import "./fromRepo.css";

export const LATEST = "Only the latest version, without what was before it";

export interface FromRepoFormProps {
  of: FromRepo;
  /** Next was pressed: what is missing is said from then on. */
  touched: boolean;
  /** The choice of the tool. */
  children: ReactNode;
  onNext: () => void;
  onBack: () => void;
  /** Start in the folder that is there. */
  onOpen: (folder: string) => void;
}

export function FromRepoForm({ of: r, touched, children, onNext, onBack, onOpen }: FromRepoFormProps): ReactElement {
  const id = useId();
  const text = { type: "text", autoCapitalize: "off", autoCorrect: "off", autoComplete: "off", spellCheck: false } as const;
  const { look } = r;
  const part = look === undefined ? null : wantedPart(look);
  // What the host said of the address is said at once; what is only missing, after Next.
  const issue = touched || (look !== undefined && look.state !== "ready") ? r.issue : null;
  const latest = (
    <label className="kb-launch__check">
      <input type="checkbox" data-testid="launch-repo-latest" checked={r.latest} onChange={(e) => r.setLatest(e.target.checked)} />
      <span>{LATEST}</span>
    </label>
  );
  return (
    <form
      className="kb-launch__form"
      data-testid="launch-repo-form"
      onSubmit={(e) => {
        e.preventDefault();
        onNext();
      }}
    >
      <label className="kb-launch__field">
        <span>Address of the repository</span>
        <input
          {...text}
          inputMode="url"
          data-testid="launch-repo-address"
          placeholder="https://github.com/owner/name"
          value={r.address}
          aria-invalid={issue !== null}
          aria-describedby={`${id}-folder`}
          onChange={(e) => r.setAddress(e.target.value)}
        />
      </label>
      {r.hadPassword && (
        <p role="status" className="kb-newproj__note" data-testid="launch-repo-password">
          The password was taken out. kb uses the login of the machine it runs on.
        </p>
      )}
      {r.offered.length > 0 && (
        <ul className="kb-fromrepo__mine" aria-label="Your repositories" data-testid="launch-repo-mine">
          {r.offered.map((m) => (
            <li key={m.name}>
              <button type="button" className="kb-launch__btn" data-testid="launch-repo-pick" onClick={() => r.setAddress(m.name)}>
                <bdi>{m.name}</bdi>
                {m.private && <small> private</small>}
              </button>
            </li>
          ))}
        </ul>
      )}
      {look?.there !== undefined && (
        <div className="kb-fromrepo__there" data-testid="launch-repo-there">
          <p>
            You have it already: <code>{shownFolder(look.there)}</code>
          </p>
          <button type="button" className="kb-launch__btn" data-testid="launch-repo-open" onClick={() => onOpen(look.there ?? "")}>
            Open it
          </button>
        </div>
      )}
      {look?.taken !== undefined && look.name !== undefined && (
        <p role="status" className="kb-newproj__note" data-testid="launch-repo-taken">
          The name {look.taken} is taken. The new folder is called {look.name}.
        </p>
      )}
      <div className="kb-newproj__folder">
        <p id={`${id}-folder`} className="kb-newproj__path" data-testid="launch-repo-folder">
          {look?.folder === undefined ? (
            "It gets a new folder with its name."
          ) : (
            <>
              New folder: <code>{shownFolder(look.folder)}</code>
              {part !== null && <span data-testid="launch-repo-part"> ({part})</span>}
            </>
          )}
        </p>
        <button type="button" className="kb-newproj__quiet" data-testid="launch-repo-change" aria-expanded={r.changing} onClick={() => r.setChanging(!r.changing)}>
          Change
        </button>
      </div>
      {r.changing && (
        <>
          <label className="kb-launch__field">
            <span>Folder</span>
            <input {...text} data-testid="launch-repo-name" value={r.name} onChange={(e) => r.setName(e.target.value)} />
          </label>
          <label className="kb-launch__field">
            <span>Goes in</span>
            <input {...text} inputMode="url" data-testid="launch-repo-place" value={r.shownPlace} onChange={(e) => r.setPlace(e.target.value)} />
          </label>
          <label className="kb-launch__check">
            <input type="checkbox" data-testid="launch-repo-modules" checked={r.modules} onChange={(e) => r.setModules(e.target.checked)} />
            <span>Also the repositories inside it</span>
          </label>
        </>
      )}
      {r.large && !r.changing && <p className="kb-newproj__note">This one is large.</p>}
      {(r.large || r.changing) && latest}
      {issue !== null && (
        <p role="alert" className="kb-launch__err" data-testid="launch-repo-issue">
          {issue}
        </p>
      )}
      {children}
      <div className="kb-launch__actions">
        <button type="button" className="kb-launch__btn" data-testid="launch-form-back" onClick={onBack}>
          Back
        </button>
        <button type="submit" className="kb-launch__btn kb-launch__btn--go" data-testid="launch-review">
          Next
        </button>
      </div>
    </form>
  );
}
