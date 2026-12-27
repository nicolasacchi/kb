// "Save this launch" in the confirm view: a name, then one write. While a saved
// launch is edited it changes that one instead. An edit is of what the operator
// saw: when the entry was changed on another device meanwhile, the first press
// says so and saves nothing.

import { useEffect, useRef, useState, type FormEvent, type ReactElement } from "react";
import { TermsApiError } from "../../api/terms";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { firstPromptPresent, firstPromptText } from "../hub/firstPrompt";
import type { TermLaunch } from "./launchesApi";
import { MAX_NAME_CHARS } from "./SavedLaunchList";
import type { LaunchTarget } from "./startTerminal";
import { sameTimer, timerGap, timerIssue, type TermLaunchTimer } from "./timer";
import { TimerFields } from "./TimerFields";
import { CHANGED_ELSEWHERE, DELETED_ELSEWHERE, useLaunchActions, writeRefusal } from "./useLaunches";

const same = (a: TermLaunch, b: TermLaunch): boolean =>
  a.name === b.name &&
  a.harness === b.harness &&
  a.cwd === b.cwd &&
  a.renderer === b.renderer &&
  a.prompt === b.prompt &&
  a.model === b.model &&
  sameTimer(a.timer, b.timer);

function suggestedName(t: LaunchTarget): string {
  const folder = t.cwd.split("/").filter((p) => p !== "").pop() ?? "/";
  return `${folder}, ${launchHarnessLabel(t.harness)}`.slice(0, MAX_NAME_CHARS);
}

export function SaveLaunch({
  target,
  prompt,
  formId,
  onSaved,
  editing,
  onEditing,
}: {
  target: LaunchTarget;
  /** The first prompt as typed; the caller offers no saving while it has an issue. */
  prompt: string;
  /** The dialog's own button submits the form. */
  formId: string;
  onSaved: () => void;
  /** The saved launch in the form, as it was when it was loaded; null for a new one. */
  editing: TermLaunch | null;
  onEditing: (launch: TermLaunch | null) => void;
}): ReactElement {
  const acts = useLaunchActions();
  const [name, setName] = useState(() => editing?.name ?? suggestedName(target));
  const [timer, setTimer] = useState<TermLaunchTimer | null>(() => editing?.timer ?? null);
  const noTimer = timerIssue(target.harness, prompt);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    field.current?.focus();
    field.current?.select();
  }, []);

  const save = async (e: FormEvent): Promise<void> => {
    e.preventDefault();
    if (busy) return;
    setRefusal(null);
    const wanted = {
      name: name.trim(),
      harness: target.harness,
      cwd: target.cwd,
      renderer: target.renderer ?? "classic",
      prompt: firstPromptPresent(prompt) ? firstPromptText(prompt) : "",
    };
    if (wanted.name === "") {
      setRefusal("Enter a name.");
      return;
    }
    const gap = timer === null ? null : (noTimer ?? timerGap(timer));
    if (gap !== null) {
      setRefusal(gap);
      return;
    }
    const timed = timer === null ? {} : { timer };
    // An empty one takes the saved model away.
    const model = target.model === editing?.model ? {} : { model: target.model ?? "" };
    if (editing !== null) {
      const now = acts.current(editing.id);
      if (now === undefined || !same(now, editing)) {
        setRefusal(now === undefined ? `${DELETED_ELSEWHERE} Save again to add it as a new one.` : CHANGED_ELSEWHERE);
        onEditing(now ?? null);
        return;
      }
    }
    setBusy(true);
    try {
      const list =
        editing === null
          ? await acts.add({ ...wanted, ...timed, ...model })
          : await acts.patch(editing.id, {
              ...wanted,
              ...timed,
              ...model,
              ...(timer === null && editing.timer !== undefined ? { timer_off: true } : {}),
            });
      setSaved(wanted.name);
      onSaved();
      if (editing !== null) onEditing(list.items.find((l) => l.id === editing.id) ?? null);
    } catch (err) {
      setRefusal(writeRefusal(err));
      if (editing !== null && err instanceof TermsApiError && err.status === 404) onEditing(null);
    } finally {
      setBusy(false);
    }
  };

  if (saved !== null) {
    return (
      <p role="status" className="kb-launch__lead" data-testid="launch-save-done">
        Saved as <bdi>{saved}</bdi>, on every device.
      </p>
    );
  }
  return (
    <form id={formId} className="kb-saved__form" data-testid="launch-save-form" onSubmit={(e) => void save(e)}>
      <label className="kb-launch__field">
        <span>Name</span>
        <input
          ref={field}
          type="text"
          data-testid="launch-save-name"
          maxLength={MAX_NAME_CHARS}
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <TimerFields timer={timer} issue={noTimer} onChange={setTimer} />
      {refusal !== null && (
        <p role="alert" className="kb-launch__err" data-testid="launch-save-error">
          {refusal}
        </p>
      )}
    </form>
  );
}
