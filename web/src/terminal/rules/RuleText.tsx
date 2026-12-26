// One text of the rules, with its own Save. What was typed and not saved stays while the list is read again.

import { useId, useState, type ReactElement } from "react";
import { TermsApiError } from "../../api/terms";
import { problemDetail } from "../hub/hubActions";
import { MAX_RULES_BYTES } from "./rules";
import { useSaveRules } from "./useRules";
import "./rules.css";

export const CHANGED_ELSEWHERE = "These rules changed on another device meanwhile. Saving again replaces what is there now.";

export function RuleText({
  project,
  saved,
  label,
  placeholder,
}: {
  /** Null: the rules of every session. */
  project: string | null;
  saved: string;
  label: string;
  placeholder?: string;
}): ReactElement {
  const id = useId();
  const save = useSaveRules();
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ text: string; bad: boolean } | null>(null);
  const text = draft ?? saved;
  const changed = text.trim() !== saved;
  const over = new TextEncoder().encode(text.trim()).length - MAX_RULES_BYTES;

  const press = (): void => {
    setBusy(true);
    setSaid(null);
    save(project, text)
      .then(
        () => {
          setDraft(null);
          setSaid({ text: text.trim() === "" ? "Taken away." : "Saved. New sessions get it.", bad: false });
        },
        (e: unknown) => {
          if (e instanceof TermsApiError && e.status === 412) return setSaid({ text: CHANGED_ELSEWHERE, bad: true });
          const why = e instanceof Error ? problemDetail(e.message) : String(e);
          setSaid({ text: `Not saved: ${why}`, bad: true });
        },
      )
      .finally(() => setBusy(false));
  };

  const testid = `rules-${project ?? "everywhere"}`;
  return (
    <div className="kb-rules__one" data-testid={testid}>
      <label htmlFor={id}>{label}</label>
      <textarea
        id={id}
        rows={3}
        spellCheck={false}
        value={text}
        placeholder={placeholder}
        onChange={(e) => {
          setDraft(e.target.value);
          setSaid(null);
        }}
      />
      <div className="kb-rules__foot">
        <button
          type="button"
          className="kb-rules__btn"
          data-testid={`${testid}-save`}
          disabled={busy || !changed || over > 0}
          onClick={press}
        >
          {busy ? "Saving…" : "Save"}
        </button>
        <span role="status" className={said?.bad === true || over > 0 ? "kb-rules__bad" : undefined}>
          {over > 0 ? `${over} bytes too long` : (said?.text ?? (changed ? "Not saved yet" : ""))}
        </span>
      </div>
    </div>
  );
}
