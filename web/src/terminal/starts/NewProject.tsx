// New project: a name, and the folder that the host makes for it. What will be
// made stands under the name before anything is sent; `Change` shows the parts of
// it. The check and the start are the dialog's (hub/LaunchDialog.tsx).

import { useId, useState, type ReactElement, type ReactNode } from "react";
import { loadNewProjectPlace } from "../../api/prefs";
import type { TermFolder } from "./foldersApi";
import { folderIssue, joinFolder, placeIssue, plainFolder } from "./newFolder";
import { shownFolder } from "./startsModel";
import "./newProject.css";

export interface NewProjectState {
  name: string;
  setName: (name: string) => void;
  /** The folder's name: made from the project's, until it is typed. */
  folder: string;
  setFolder: (folder: string) => void;
  /** As it stands in its field: a space at the end while it is typed is no part of it. */
  shownName: string;
  /** The folder it goes in, as it is sent and as it is shown. */
  place: string;
  shownPlace: string;
  setPlace: (place: string) => void;
  /** Another place than the usual one was typed: it is kept for the next time. */
  placeTyped: boolean;
  git: boolean;
  setGit: (git: boolean) => void;
  /** The parts of the path are open to be changed. */
  changing: boolean;
  setChanging: (changing: boolean) => void;
  folderIssue: string | null;
  placeIssue: string | null;
  /** The path to read. */
  shown: string;
  /** What the host answered for exactly this; null as soon as it is another folder. */
  done: TermFolder | null;
  setDone: (done: TermFolder) => void;
  reset: () => void;
}

/** `usual`: where projects go when nobody chose (newFolder.ts). */
export function useNewProject(usual: string): NewProjectState {
  const [name, setName] = useState("");
  const [folderAs, setFolderAs] = useState<string | null>(null);
  const [chosen, setChosen] = useState(loadNewProjectPlace);
  // The usual place as it was at the first letter: a later answer does not move the folder.
  const [kept, setKept] = useState<string | null>(null);
  const [typed, setTyped] = useState<string | null>(null);
  const [git, setGit] = useState(true);
  const [changing, setChanging] = useState(false);
  const [done, setDone] = useState<TermFolder | null>(null);
  const folder = folderAs?.trim() ?? plainFolder(name);
  const usualPlace = chosen ?? kept ?? usual;
  const place = typed === null ? usualPlace : typed.trim();
  const shownPlace = typed ?? shownFolder(usualPlace);
  /** Another folder: what was said of the last one is over. */
  const other =
    <T,>(set: (v: T) => void) =>
    (v: T): void => {
      set(v);
      setDone(null);
    };
  return {
    name,
    setName: other((v: string) => {
      setKept(kept ?? usual);
      setName(v);
    }),
    folder,
    setFolder: other(setFolderAs),
    shownName: folderAs ?? folder,
    place,
    shownPlace,
    setPlace: other(setTyped),
    placeTyped: typed !== null,
    git,
    setGit: other(setGit),
    changing,
    setChanging,
    folderIssue: folderIssue(folder),
    placeIssue: placeIssue(place, folder),
    shown: joinFolder(shownFolder(place), folder),
    done,
    setDone,
    reset: () => {
      setName("");
      setFolderAs(null);
      setChosen(loadNewProjectPlace());
      setKept(null);
      setTyped(null);
      setGit(true);
      setChanging(false);
      setDone(null);
    },
  };
}

export interface NewProjectFormProps {
  of: NewProjectState;
  /** Next was pressed: what is wrong is said from then on. */
  touched: boolean;
  /** The choice of the tool. */
  children: ReactNode;
  onNext: () => void;
  onBack: () => void;
  onUseFolder: () => void;
  onFromRepo: () => void;
}

export function NewProjectForm({ of: p, touched, children, onNext, onBack, onUseFolder, onFromRepo }: NewProjectFormProps): ReactElement {
  const id = useId();
  const nameless = p.name.trim() === "" && p.folder === "";
  const issue = !touched ? null : nameless ? "Type a name first." : (p.folderIssue ?? p.placeIssue);
  const text = { type: "text", autoCapitalize: "off", autoCorrect: "off", autoComplete: "off", spellCheck: false } as const;
  return (
    <form
      className="kb-launch__form"
      data-testid="launch-name-form"
      onSubmit={(e) => {
        e.preventDefault();
        onNext();
      }}
    >
      <label className="kb-launch__field">
        <span>Name</span>
        <input
          {...text}
          autoCapitalize="sentences"
          data-testid="launch-name"
          placeholder="My garden"
          value={p.name}
          aria-invalid={issue !== null && nameless}
          aria-describedby={`${id}-folder`}
          onChange={(e) => p.setName(e.target.value)}
        />
      </label>
      <div className="kb-newproj__folder">
        <p id={`${id}-folder`} className="kb-newproj__path" data-testid="launch-name-folder">
          {p.folder === "" ? (
            "A folder is made with this name."
          ) : (
            <>
              New folder: <code>{p.shown}</code>
            </>
          )}
        </p>
        <button
          type="button"
          className="kb-newproj__quiet"
          data-testid="launch-name-change"
          aria-label="Change the folder"
          aria-expanded={p.changing}
          onClick={() => p.setChanging(!p.changing)}
        >
          Change
        </button>
      </div>
      {p.changing && (
        <>
          <label className="kb-launch__field">
            <span>Folder</span>
            <input {...text} data-testid="launch-folder-name" value={p.shownName} aria-invalid={touched && p.folderIssue !== null} onChange={(e) => p.setFolder(e.target.value)} />
          </label>
          <label className="kb-launch__field">
            <span>Goes in</span>
            <input
              {...text}
              inputMode="url"
              data-testid="launch-folder-place"
              value={p.shownPlace}
              aria-invalid={touched && p.placeIssue !== null}
              onChange={(e) => p.setPlace(e.target.value)}
            />
          </label>
        </>
      )}
      {issue !== null && (
        <p role="alert" className="kb-launch__err" data-testid="launch-name-issue">
          {issue}
        </p>
      )}
      <label className="kb-launch__check">
        <input type="checkbox" data-testid="launch-folder-git" checked={p.git} onChange={(e) => p.setGit(e.target.checked)} />
        <span>Keep a history of the changes (git)</span>
      </label>
      {children}
      <button type="button" className="kb-newproj__quiet kb-newproj__other" data-testid="launch-use-folder" onClick={onUseFolder}>
        Use a folder that is there
      </button>
      <button type="button" className="kb-newproj__quiet kb-newproj__other" data-testid="launch-from-repo" onClick={onFromRepo}>
        From a repository
      </button>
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

/** In the check: what became of the folder, when that is not simply what was asked for. */
export function FolderNote({ of: { done } }: { of: NewProjectState }): ReactElement | null {
  if (done === null) return null;
  const path = shownFolder(done.path);
  return (
    <p role="status" className="kb-newproj__note" data-testid="launch-folder-note">
      {!done.created
        ? `This folder is there already: ${path}. Nothing in it was changed.`
        : `The folder was made: ${path}.${done.git === "failed" ? " Its history could not be set up: git did not work." : ""}`}
    </p>
  );
}
