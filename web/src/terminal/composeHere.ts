// While a terminal is shown as its conversation alone, nobody sees its prompt. What another part of the page
// (a saved command, a queued prompt, a file's path, a memory) would leave there without Enter goes into the
// message the reader is writing instead, and what needs the screen opens the terminal first.
//
// One entry per terminal, set by the conversation while it is on the page (`convfirst/ConvPanel.tsx`), read by
// `phone/driveApi.ts` and `commands/palette/sendEntry.ts`. In memory only.

export interface ComposeHere {
  /** Add `text` to the message being written. */
  insert(text: string): void;
  /** Send `text` as the composer's Send would; the message being written stays. */
  send(text: string): void;
  /** Show the terminal; `why` is said to the reader. */
  openTerminal(why: string): void;
  /** Why nothing is written on the prompt now (the agent asks something), or null. */
  refuses(): string | null;
  /** `count` files were written on the prompt nobody sees: `label` names them until the next message goes. */
  attached(label: string, count: number): void;
}

const composers = new Map<string, ComposeHere>();

/** Terminal `termId` is shown without its terminal from now on. Returns what ends that. */
export function composeHere(termId: string, here: ComposeHere): () => void {
  composers.set(termId, here);
  return () => {
    if (composers.get(termId) === here) composers.delete(termId);
  };
}

/** The composer that stands for the terminal's prompt; null while the terminal itself can be seen, or nothing is. */
export function composerOf(termId: string): ComposeHere | null {
  return composers.get(termId) ?? null;
}
