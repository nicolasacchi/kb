// The rules in the launcher's last step: which ones the session gets, whether this launch goes with them, and both
// texts to change. Nothing at all for a tool that takes none, or when the daemon has no such list.

import type { ReactElement } from "react";
import { RuleText } from "./RuleText";
import { projectOf, ruledOn, rulesFor, takesRules, textOf } from "./rules";
import { useMainFolder, useTermRules } from "./useRules";

export const TOO_OLD = "The terminal service on the host is too old to hand them over: this session starts without.";

export function LaunchRules({
  harness,
  cwd,
  on,
  onChange,
}: {
  harness: string;
  cwd: string;
  on: boolean;
  onChange: (on: boolean) => void;
}): ReactElement | null {
  const takes = takesRules(harness);
  const { data } = useTermRules(takes);
  // A folder without rules of its own may be a copy: its project's are asked for before anything is said.
  const main = useMainFolder(cwd, takes && data !== undefined && ruledOn(data, cwd) === null);
  if (!takes || data === undefined || main === undefined) return null;
  const names = rulesFor(data, cwd, main);
  const project = projectOf(data, cwd, main);
  return (
    <div className="kb-rules" data-testid="launch-rules">
      {names.length > 0 ? (
        <label className="kb-launch__check">
          <input type="checkbox" data-testid="launch-rules-on" checked={on} onChange={(e) => onChange(e.target.checked)} />
          <span>Start with my rules ({names.join(", ")})</span>
        </label>
      ) : null}
      {names.length > 0 && on && data.runner_takes === false ? (
        <p role="alert" className="kb-launch__err" data-testid="launch-rules-old">
          {TOO_OLD}
        </p>
      ) : null}
      <details>
        <summary data-testid="launch-rules-open">{names.length > 0 ? "See or change them" : "Add rules for every new session"}</summary>
        {project !== null ? (
          <RuleText key={project} project={project} saved={textOf(data, project)} label={`In ${project}`} />
        ) : null}
        <RuleText project={null} saved={data.everywhere} label="Everywhere" />
      </details>
    </div>
  );
}
