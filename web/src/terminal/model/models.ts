// Changing the model of a running agent: which names are offered, and the line that asks for one.
//
// Nothing on the host tells the page which models there are. Offered are the names Claude Code and omp both take for
// a family, those kb has seen the tool run on, and what was typed here before; anything else can be typed.

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { SessionRow } from "../../api/generated/SessionRow";

/**
 * Claude Code switches at once with `/model <name>` and keeps it for new sessions; omp's `/switch <name>` is for its
 * session alone (`/model` there may open the picker of roles).
 */
const SWITCH: Readonly<Record<string, { command: string; note: string }>> = {
  claude: {
    command: "/model",
    note: "New Claude sessions start on it too. When the conversation is still warm, Claude asks in the terminal to confirm.",
  },
  omp: { command: "/switch", note: "For this session only. The answer that is being written goes on." },
};

const swap = (harness: string) => (Object.prototype.hasOwnProperty.call(SWITCH, harness) ? SWITCH[harness] : undefined);

/** Whether the model of a session in `harness` can be changed with one line. */
export const canSwitch = (harness: string): boolean => swap(harness) !== undefined;

/** What the change does beyond it, for the dialog. */
export const switchNote = (harness: string): string => swap(harness)?.note ?? "";

/** A model's name as both tools take it: `opus`, `claude-opus-5-6`, `openai-codex/gpt-6-luna:high`, `sonnet[1m]`. */
const NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._:/@[\]-]{0,119}$/;

export const isModelName = (name: string): boolean => NAME_RE.test(name);

/** The line that asks for `name`, or null when it is no name or the tool has no such command. */
export function switchLine(harness: string, name: string): string | null {
  const s = swap(harness);
  return s === undefined || !isModelName(name) ? null : `${s.command} ${name}`;
}

const FAMILIES: readonly string[] = ["fable", "opus", "sonnet", "haiku"];

/** `anthropic/claude-opus-5-6` and `claude-opus-5-6` are one model. */
const bare = (name: string): string => name.slice(name.lastIndexOf("/") + 1).toLowerCase();

/** The model with its provider, when the session names one. */
export function fullName(status: { model?: string; provider?: string } | undefined): string | undefined {
  if (status?.model === undefined) return undefined;
  return status.provider === undefined || status.model.includes("/") ? status.model : `${status.provider}/${status.model}`;
}

/** Whether a new session of `harness` can start on a chosen model (`takes_model` in terminal/wire.rs). */
export const startsOnModel = (harness: string): boolean => ["claude", "codex", "grok", "omp"].includes(harness);

/** What can be pressed: the families, the names used here before, then what kb saw `harness` run on, newest first. */
export function modelChoices(
  harness: string,
  used: readonly string[],
  live: readonly Pick<LiveStatusRow, "harness" | "status">[],
  past: readonly Pick<SessionRow, "harness" | "model">[],
  most = 14,
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  const add = (name: string | undefined): void => {
    if (name === undefined || !isModelName(name) || seen.has(bare(name)) || out.length >= most) return;
    seen.add(bare(name));
    out.push(name);
  };
  [...(canSwitch(harness) ? FAMILIES : []), ...used].forEach(add);
  // Claude's full names pin a version, which the families do not: whoever wants one types it.
  if (harness === "claude") return out;
  live.filter((r) => r.harness === harness).forEach((r) => add(fullName(r.status)));
  past.filter((r) => r.harness === harness).forEach((r) => add(r.model));
  return out;
}

/** Which of `choices` is `current`, as the session reports it: the model by its name, else its family. */
export function currentChoice(choices: readonly string[], current: string | undefined): string | undefined {
  if (current === undefined) return undefined;
  const now = bare(current);
  return choices.find((c) => bare(c) === now) ?? choices.find((c) => FAMILIES.includes(c) && now.includes(c));
}

const USED_KEY = "kb-term-models-used";
const MOST_USED = 6;

function readUsed(): Record<string, unknown> {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(USED_KEY) ?? "{}");
    return typeof v === "object" && v !== null ? (v as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

/** The names asked for in this browser, newest first. */
export function usedModels(harness: string): string[] {
  const list = readUsed()[harness];
  return Array.isArray(list) ? list.filter((n): n is string => typeof n === "string" && isModelName(n)).slice(0, MOST_USED) : [];
}

export function rememberModel(harness: string, name: string): void {
  if (FAMILIES.includes(name)) return;
  const next = [name, ...usedModels(harness).filter((n) => n !== name)].slice(0, MOST_USED);
  try {
    localStorage.setItem(USED_KEY, JSON.stringify({ ...readUsed(), [harness]: next }));
  } catch {
    // A browser that keeps nothing only forgets it.
  }
}
