// What an opened row says, in this order: one sentence or a few in front, the words of the conversation, a line,
// the facts, and the doors. What is not known has no line; nothing says "unknown". Every text is a React text node.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";

export interface DetailBlock {
  key: string;
  title: string;
  text: string;
  /** The choices of a question. */
  items?: readonly string[];
  /** When it was said. */
  when?: string;
}

export interface DetailDoor {
  label: string;
  to: string;
  /** It cannot be opened yet: why. */
  off?: string;
}

export function RestartDetails({
  lead,
  blocks,
  facts,
  doors,
}: {
  lead?: { title: string; lines: readonly string[] };
  blocks: readonly DetailBlock[];
  facts: readonly (readonly [string, string | null])[];
  doors: readonly DetailDoor[];
}): ReactElement {
  return (
    <>
      {lead === undefined ? null : (
        <div className="kb-rrow__lead" data-testid="rrow-lead">
          <h4>{lead.title}</h4>
          {lead.lines.map((l) => (
            <p key={l}>{l}</p>
          ))}
        </div>
      )}
      {blocks.map((b) => (
        <div key={b.key} className="kb-rrow__block" data-testid={`rrow-${b.key}`}>
          <h4>
            {b.title}
            {b.when === undefined ? null : <span className="kb-rrow__when"> {b.when}</span>}
          </h4>
          {b.text === "" ? null : <p dir="auto">{b.text}</p>}
          {b.items === undefined || b.items.length === 0 ? null : (
            <ul>
              {b.items.map((i, n) => (
                <li key={n} dir="auto">
                  {i}
                </li>
              ))}
            </ul>
          )}
        </div>
      ))}
      <dl className="kb-rrow__facts">
        {facts.map(([k, v]) =>
          v === null ? null : (
            <div key={k}>
              <dt>{k}</dt>
              <dd dir="auto">{v}</dd>
            </div>
          ),
        )}
      </dl>
      <p className="kb-rrow__doors">
        {doors.map((d) =>
          d.off !== undefined ? (
            <span key={d.label} className="kb-rrow__off">
              {d.label} ({d.off})
            </span>
          ) : (
            <Link key={d.label} to={d.to}>
              {d.label}
            </Link>
          ),
        )}
      </p>
    </>
  );
}
