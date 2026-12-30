// `/memory?view=how`: what an agent would get for a message, and how weak a memory may be. Everything technical about
// memory lives behind this one door.

import { useState } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { PageHeader } from "@kb/ui/PageHeader";
import type { DecayPolicy } from "../../api/client";
import { useMemoryPolicy } from "../../hooks/useMemoryPolicy";
import AgentEyeSimulator from "../AgentEyeSimulator";

const POLICIES: { id: DecayPolicy; label: string; what: string }[] = [
  { id: "strict", label: "Strict", what: "Leaves out more: importance 0.20 or less." },
  { id: "balanced", label: "Balanced", what: "Leaves out the weakest: importance 0.15 or less." },
  { id: "loose", label: "Never", what: "Leaves out nothing." },
];

export default function MemoryHow() {
  const { policy, error, flip } = useMemoryPolicy();
  const [flipError, setFlipError] = useState<string | null>(null);
  const choose = async (next: DecayPolicy) => {
    setFlipError(null);
    try {
      await flip(next);
    } catch (e) {
      setFlipError(String(e));
    }
  };
  return (
    <div className="kb-mempage" data-testid="memory-how">
      <Link className="kb-memhow__back" to="/memory">
        <Icon.ArrowLeft aria-hidden="true" /> Memory
      </Link>
      <PageHeader size="title" title="How memory works" />
      <AgentEyeSimulator />
      <fieldset className="kb-memhow__policy" data-testid="memory-policy">
        <legend>Leave weak memories out</legend>
        <p className="kb-memdlg__hint">A pinned memory is never left out.</p>
        {POLICIES.map((p) => (
          <label key={p.id} className="kb-memhow__choice">
            <input type="radio" name="memory-policy" checked={policy === p.id} onChange={() => void choose(p.id)} />
            <span>
              <b>{p.label}</b>
              <span className="kb-memhow__what">{p.what}</span>
            </span>
          </label>
        ))}
        {(error || flipError) && (
          <p className="kb-memdlg__error" role="alert">
            {flipError ?? error}
          </p>
        )}
      </fieldset>
    </div>
  );
}
