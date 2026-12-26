// Settings > Terminal: what every new session is told, everywhere and per project.

import { useId, useState, type FormEvent, type ReactElement } from "react";
import { TOO_OLD } from "./LaunchRules";
import { RuleText } from "./RuleText";
import { textOf } from "./rules";
import { useTermRules } from "./useRules";
import "./rules.css";

export default function RulesSection(): ReactElement | null {
  const headingId = useId();
  const { data, isError } = useTermRules();
  const [name, setName] = useState("");
  // A project that was named here and has no saved text yet.
  const [added, setAdded] = useState<readonly string[]>([]);
  const wanted = name.trim();
  const usable = wanted !== "" && !wanted.includes("/");
  const projects = [...new Set([...(data?.projects ?? []).map((p) => p.project), ...added])].sort();

  const add = (e: FormEvent): void => {
    e.preventDefault();
    if (!usable) return;
    setAdded([...added, wanted]);
    setName("");
  };

  return (
    <section aria-labelledby={headingId} data-testid="settings-rules">
      <h3 id={headingId} className="settings__h3">Rules for new sessions</h3>
      <p className="muted">
        What you would write at the start of every session, written once. Claude and omp get it as standing instructions when a
        terminal starts or goes on again; nothing is typed into it. A session that runs already is not told.
      </p>
      {isError ? <p role="alert">The rules could not be read.</p> : null}
      {data !== undefined ? (
        <div className="kb-rules">
          {data.runner_takes === false ? <p role="alert" className="kb-rules__bad">{TOO_OLD}</p> : null}
          <RuleText
            project={null}
            saved={data.everywhere}
            label="Everywhere"
            placeholder="Answer in Italian. Check twice before you say that something is done."
          />
          {projects.map((p) => (
            <RuleText key={p} project={p} saved={textOf(data, p)} label={`In ${p}`} placeholder="Tests run in CI only." />
          ))}
          <form className="kb-rules__foot" onSubmit={add}>
            <label>
              A project, by the name of its folder{" "}
              <input
                type="text"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                data-testid="settings-rules-project"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
            <button type="submit" className="kb-rules__btn" data-testid="settings-rules-add" disabled={!usable}>
              Add
            </button>
          </form>
        </div>
      ) : null}
    </section>
  );
}
