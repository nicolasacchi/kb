// KNOW2 - what the owner says about a memory, and the reads that go with it. Every call throws the server's words
// (`KnowledgeWriteError`), so a refused press can say why.

import { currentDaemonBase } from "../../../api/base";
import type { MemoryRead } from "../../../api/generated/MemoryRead";
import type { MemoryVerdict } from "../../../api/generated/MemoryVerdict";
import type { MemoryVerdictKind } from "../../../api/generated/MemoryVerdictKind";
import type { MemoryVerdictsResponse } from "../../../api/generated/MemoryVerdictsResponse";
import type { SetAsideResponse } from "../../../api/generated/SetAsideResponse";
import { failure, KnowledgeWriteError } from "./knowledgeWrite";

/** The server lists no more than this at once. */
export const ASIDE_MAX = 200;

async function ask<T>(path: string, init: RequestInit = {}): Promise<T> {
  const body = init.body === undefined ? undefined : { "Content-Type": "application/json" };
  const r = await fetch(`${currentDaemonBase()}${path}`, { ...init, headers: { Accept: "application/json", "X-Requested-By": "kb-spa", ...body } });
  if (!r.ok) throw await failure(r);
  return (await r.json()) as T;
}

const memory = (kb: string, id: string): string => `/api/kb/${encodeURIComponent(kb)}/memories/${encodeURIComponent(id)}`;

export const readMemory = (kb: string, id: string, signal?: AbortSignal): Promise<MemoryRead> => ask(memory(kb, id), { signal });

/** `note` undefined keeps the one that is there, "" removes it. `project` only with `not_here`. */
export async function putVerdict(kb: string, id: string, verdict: MemoryVerdictKind, more: { project?: string; note?: string } = {}): Promise<MemoryVerdict[]> {
  return (await ask<MemoryVerdictsResponse>(`${memory(kb, id)}/verdict`, { method: "PUT", body: JSON.stringify({ verdict, ...more }) })).verdicts;
}

export async function takeVerdict(kb: string, id: string, verdict: MemoryVerdictKind, project?: string): Promise<MemoryVerdict[]> {
  const q = new URLSearchParams({ verdict, ...(project === undefined ? {} : { project }) });
  return (await ask<MemoryVerdictsResponse>(`${memory(kb, id)}/verdict?${q.toString()}`, { method: "DELETE" })).verdicts;
}

/** What is set aside: for `project`, or for anybody when it is not known. */
export function listAside(project: string | null, limit: number, signal?: AbortSignal): Promise<SetAsideResponse> {
  const q = new URLSearchParams({ limit: String(limit), ...(project === null ? {} : { project }) });
  return ask(`/api/memory/verdicts?${q.toString()}`, { signal });
}

/** Undo of a correction: the new memory `id` is forgotten and the old one stands again as it was. */
export const undoCorrection = (kb: string, id: string): Promise<unknown> => ask(`${memory(kb, id)}/replaces`, { method: "DELETE" });

/** Undo of a memory that was saved a moment ago. */
export const undoSave = (kb: string, id: string): Promise<unknown> => ask(`/api/kb/${encodeURIComponent(kb)}/artifacts/${encodeURIComponent(id)}`, { method: "DELETE" });

const WAITS_MS = [300, 700, 1500, 3000, 5000];

/** kb knows a memory it has just written only when it has read the file: until then it answers 404. */
export async function onceIndexed<T>(call: () => Promise<T>, waits: readonly number[] = WAITS_MS): Promise<T> {
  for (const wait of waits) {
    try {
      return await call();
    } catch (e) {
      if (!(e instanceof KnowledgeWriteError) || e.status !== 404) throw e;
      await new Promise((go) => setTimeout(go, wait));
    }
  }
  return call();
}

export const isGone = (e: unknown): boolean => e instanceof KnowledgeWriteError && e.status === 404;
