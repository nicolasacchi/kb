// SHAREFILES — the in-memory hand-off between the "Upload a file" entry (which
// owns the file picker) and the /send-file confirm page. A `File` cannot ride a
// URL, localStorage or the TanStack cache (#23), so the picked files live in
// plain module state: set by the entry, read by the page, cleared once the page
// has them. Nothing persists: a hard reload on /send-file finds it empty and the
// page says so ("No files selected").

let held: File[] = [];

/** Replace the held files (the entry calls this just before it navigates). */
export function setHandoff(files: readonly File[]): void {
  held = [...files];
}

/** The held files, without clearing (safe under StrictMode's double render). */
export function peekHandoff(): File[] {
  return [...held];
}

export function clearHandoff(): void {
  held = [];
}

/** Read and clear in one step: a hand-off is delivered at most once. */
export function takeHandoff(): File[] {
  const f = held;
  held = [];
  return f;
}
