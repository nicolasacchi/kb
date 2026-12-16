// DISP43 - the operator's standing permission rules: the list (scope, tool, field, match, effect, time left, uses,
// Revoke) and the create form. A rule answers a Claude permission request at once, so every rule is the operator's own
// explicit gesture: nothing here posts until "Create rule" is clicked, a pre-filled form from a permission card is a
// DRAFT, and a rule lives at most 24 hours. There is no glob: exact or prefix only. Operator-only: with the terminal
// tier not admitted the controls render disabled with the page's read-only caption.

import { useEffect, useRef, useState } from "react";
import { createRule, type DispatchRule, type RuleEffect, type RuleMatch, type RuleScopeKind, type RuleTool } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import {
  EMPTY_RULE_FORM,
  RULE_TOOL_FIELDS,
  ruleBody,
  ruleLeftText,
  type RuleForm,
} from "../../lib/dispatchBoard";

export interface RulesProps {
  rules: DispatchRule[];
  canAct: boolean;
  actions: DispatchActions;
  /** A form pre-filled from a permission card ("Always allow this for..."): shown open, never posted by itself. */
  draft: RuleForm | null;
  /** The draft form was closed: `created` is true after a successful Create rule, false for Cancel. */
  onDraftDone: (created: boolean) => void;
  onRevoke: (rule: DispatchRule) => void;
  now?: number;
}

const TOOLS = Object.keys(RULE_TOOL_FIELDS) as RuleTool[];

function scopeText(r: DispatchRule): string {
  return `${r.scope.kind} ${r.scope.value}`;
}

export function Rules({ rules, canAct, actions, draft, onDraftDone, onRevoke, now = Date.now() }: RulesProps) {
  const [open, setOpen] = useState(false);
  const [form, setForm] = useState<RuleForm>(EMPTY_RULE_FORM);
  // True while the open form was filled in from a permission card (it carries the status note).
  const [fromDraft, setFromDraft] = useState(false);
  // Bumped on every draft that arrives, so a second tap with an identical draft still moves the user again.
  const [arrival, setArrival] = useState(0);
  const formRef = useRef<HTMLFormElement>(null);
  const scopeRef = useRef<HTMLSelectElement>(null);
  // A pre-filled draft opens the form with its values; it posts nothing.
  useEffect(() => {
    if (draft) {
      setForm(draft);
      setOpen(true);
      setFromDraft(true);
      setArrival((n) => n + 1);
    }
  }, [draft]);
  // DISPRULEUI: the form opens far from the card that asked for it, so bring its top (the note and the first field; the whole form can be taller than a phone) into view, put focus on its first
  // field and let the status note announce it. Smooth scroll unless the user asked for reduced motion.
  useEffect(() => {
    if (arrival === 0) return;
    const reduced =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
        : false;
    formRef.current?.scrollIntoView?.({ block: "start", behavior: reduced ? "auto" : "smooth" });
    scopeRef.current?.focus({ preventScroll: true });
  }, [arrival]);

  const nowSecs = Math.floor(now / 1000);
  // DISPCLEAN: the state is derived from `expires_at` and the ticking clock, not read from the last fetch: a rule at
  // or past its expiry is expired NOW (no Revoke, not counted) without waiting for a refetch.
  const stateOf = (r: DispatchRule): DispatchRule["state"] =>
    r.state === "active" && r.expires_at <= nowSecs ? "expired" : r.state;
  const activeCount = rules.filter((r) => stateOf(r) === "active").length;
  const built = ruleBody(form);
  const busy = actions.busy("rule:create");
  const err = actions.error("rule:create");
  const set = <K extends keyof RuleForm>(k: K, v: RuleForm[K]) => setForm((f) => ({ ...f, [k]: v }));
  const close = (created: boolean) => {
    setOpen(false);
    setFromDraft(false);
    setForm(EMPTY_RULE_FORM);
    onDraftDone(created);
  };
  // DISPINT: `busy` is state and lags one render; a second tap in the same tick must not post a second rule.
  const posting = useRef(false);
  const submit = () => {
    if (!built.ok || posting.current) return;
    posting.current = true;
    const body = built.body;
    void actions
      .run("rule:create", async () => {
        await createRule(body);
        close(true);
      })
      .finally(() => {
        posting.current = false;
      });
  };

  return (
    <section className="kb-dispatch__rules" aria-labelledby="kb-dispatch-rules-h" data-testid="dispatch-rules">
      <h2 id="kb-dispatch-rules-h" className="kb-dispatch__h2">
        Standing rules <span className="kb-dispatch__count">{activeCount}</span>
      </h2>
      <p className="kb-dispatch__hint">
        A rule answers a permission request at once, without a card. Each lives at most 24 hours, matches the exact
        command or a prefix (never a pattern), and a deny rule always wins. Runs of spaces and tabs count as one, but a
        quoted, env-prefixed or path variant of a command is a different command and is not matched: a deny rule is a
        convenience, not a guard. Pause and hands-off still come first.
      </p>
      {rules.length === 0 ? (
        <p className="kb-dispatch__quiet" data-testid="dispatch-rules-empty">
          No standing rules.
        </p>
      ) : (
        <ul className="kb-dispatch__rule-list" data-testid="dispatch-rule-list">
          {rules.map((r) => {
            const state = stateOf(r);
            const left = state === "active" ? r.expires_at - nowSecs : 0;
            const key = `rule:revoke:${r.id}`;
            const rerr = actions.error(key);
            return (
              <li
                key={r.id}
                className={`kb-dispatch__rule${state === "active" ? "" : " is-ended"}`}
                data-testid="dispatch-rule-row"
                data-rule-id={r.id}
                data-state={state}
              >
                <span className="kb-dispatch__id">{r.id}</span>
                <span className={`kb-dispatch__chip kb-dispatch__chip--${r.effect}`} data-testid="dispatch-rule-effect">
                  {r.effect}
                </span>
                <span data-testid="dispatch-rule-tool">
                  {r.tool} {r.arg_field}
                </span>
                <span data-testid="dispatch-rule-match">{r.match}</span>
                <code className="kb-dispatch__rule-pattern" data-testid="dispatch-rule-pattern">
                  {r.pattern}
                </code>
                <span data-testid="dispatch-rule-scope">{scopeText(r)}</span>
                <span className="kb-dispatch__left" data-testid="dispatch-rule-left">
                  {state === "active" ? `${ruleLeftText(left)} left` : state}
                </span>
                <span className="kb-dispatch__hint" data-testid="dispatch-rule-uses">
                  used {r.use_count}
                </span>
                {r.note && (
                  <span className="kb-dispatch__hint" data-testid="dispatch-rule-note">
                    {r.note}
                  </span>
                )}
                {state === "active" && (
                  <button
                    type="button"
                    className="kb-dispatch__btn kb-dispatch__btn--quiet"
                    data-testid="dispatch-rule-revoke"
                    aria-label={`Revoke rule ${r.id}`}
                    disabled={!canAct || actions.busy(key)}
                    onClick={() => onRevoke(r)}
                  >
                    Revoke
                  </button>
                )}
                {rerr && (
                  <span className="kb-dispatch__err" role="alert">
                    {rerr}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {!open ? (
        <div className="kb-dispatch__btns">
          <button
            type="button"
            className="kb-dispatch__btn"
            data-testid="dispatch-rule-new"
            disabled={!canAct}
            onClick={() => setOpen(true)}
          >
            New rule
          </button>
        </div>
      ) : (
        <form
          ref={formRef}
          className="kb-dispatch__rule-form"
          data-testid="dispatch-rule-form"
          aria-label="Create a standing rule"
          onSubmit={(e) => {
            e.preventDefault();
          }}
        >
          {fromDraft && (
            <p className="kb-dispatch__hint kb-dispatch__rule-note" role="status" data-testid="dispatch-rule-draft-note">
              Rule form filled in from the permission request. Review it, then Create rule.
            </p>
          )}
          <label className="kb-dispatch__hint">
            Scope
            <select
              ref={scopeRef}
              className="kb-dispatch__rule-input"
              aria-label="Rule scope kind"
              data-testid="dispatch-rule-scope-kind"
              value={form.scopeKind}
              disabled={!canAct || busy}
              onChange={(e) => set("scopeKind", e.target.value as RuleScopeKind)}
            >
              <option value="session">session</option>
              <option value="harness">harness</option>
              <option value="project">project (folder name)</option>
            </select>
          </label>
          <label className="kb-dispatch__hint">
            Scope value
            <input
              type="text"
              className="kb-dispatch__rule-input"
              aria-label="Rule scope value"
              data-testid="dispatch-rule-scope-value"
              value={form.scopeValue}
              disabled={!canAct || busy}
              onChange={(e) => set("scopeValue", e.target.value)}
            />
          </label>
          <label className="kb-dispatch__hint">
            Tool
            <select
              className="kb-dispatch__rule-input"
              aria-label="Rule tool"
              data-testid="dispatch-rule-tool-select"
              value={form.tool}
              disabled={!canAct || busy}
              onChange={(e) => set("tool", e.target.value as RuleTool)}
            >
              {TOOLS.map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>
          </label>
          <span className="kb-dispatch__hint" data-testid="dispatch-rule-field">
            Matches the {RULE_TOOL_FIELDS[form.tool] === "command" ? "command" : "file path"}
          </span>
          <label className="kb-dispatch__hint">
            Match
            <select
              className="kb-dispatch__rule-input"
              aria-label="Rule match"
              data-testid="dispatch-rule-match-select"
              value={form.match}
              disabled={!canAct || busy}
              onChange={(e) => set("match", e.target.value as RuleMatch)}
            >
              <option value="exact">exact</option>
              <option value="prefix">prefix</option>
            </select>
          </label>
          <label className="kb-dispatch__hint">
            Effect
            <select
              className="kb-dispatch__rule-input"
              aria-label="Rule effect"
              data-testid="dispatch-rule-effect-select"
              value={form.effect}
              disabled={!canAct || busy}
              onChange={(e) => set("effect", e.target.value as RuleEffect)}
            >
              <option value="allow">allow</option>
              <option value="deny">deny</option>
            </select>
          </label>
          <label className="kb-dispatch__hint">
            {RULE_TOOL_FIELDS[form.tool] === "command" ? "Command" : "Path"}
            <input
              type="text"
              className="kb-dispatch__rule-input"
              aria-label="Rule pattern"
              data-testid="dispatch-rule-pattern-input"
              value={form.pattern}
              disabled={!canAct || busy}
              onChange={(e) => set("pattern", e.target.value)}
            />
          </label>
          <label className="kb-dispatch__hint">
            Lives for (hours, 1 to 24)
            <input
              type="number"
              className="kb-dispatch__rule-input"
              aria-label="Rule lifetime in hours"
              data-testid="dispatch-rule-hours"
              min={1}
              max={24}
              step={1}
              value={form.hours}
              disabled={!canAct || busy}
              onChange={(e) => set("hours", e.target.value)}
            />
          </label>
          <label className="kb-dispatch__hint">
            Note (a deny shows it to the model)
            <input
              type="text"
              className="kb-dispatch__rule-input"
              aria-label="Rule note"
              data-testid="dispatch-rule-note-input"
              maxLength={200}
              value={form.note}
              disabled={!canAct || busy}
              onChange={(e) => set("note", e.target.value)}
            />
          </label>
          {form.match === "prefix" && form.tool === "Bash" && (
            <p className="kb-dispatch__hint">
              A command prefix only covers a plain remainder: a command with ; &amp; | ` $ ( ) &lt; &gt; or a newline
              after it still asks you.
            </p>
          )}
          {!built.ok && (
            <p className="kb-dispatch__hint" data-testid="dispatch-rule-why">
              {built.why}
            </p>
          )}
          <div className="kb-dispatch__btns">
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--approve"
              data-testid="dispatch-rule-create"
              disabled={!canAct || busy || !built.ok}
              onClick={submit}
            >
              Create rule
            </button>
            <button
              type="button"
              className="kb-dispatch__btn"
              data-testid="dispatch-rule-cancel"
              disabled={busy}
              onClick={() => close(false)}
            >
              Cancel
            </button>
          </div>
          {err && (
            <p className="kb-dispatch__err" role="alert" data-testid="dispatch-rule-error">
              {err}
            </p>
          )}
        </form>
      )}
    </section>
  );
}

export default Rules;
