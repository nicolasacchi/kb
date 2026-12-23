// Which terminals had their conversation open when they left the screen. Switching terminals remounts
// the whole panel, so the open state of the reader lives here, for this page load only: nothing is
// stored. The reading place is `ConvView`'s own (by terminal id too).

const open = new Set<string>();

/** The conversation of this terminal was open when the terminal was last on screen. */
export function readerWasOpen(termId: string): boolean {
  return open.has(termId);
}

/** Say it opened (true) or that the reader closed it (false). An unmount says nothing. */
export function rememberReader(termId: string, isOpen: boolean): void {
  if (isOpen) open.add(termId);
  else open.delete(termId);
}
