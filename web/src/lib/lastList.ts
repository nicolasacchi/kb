// The reading list that was looked at last in this browser: the one whose next document the page Lists offers first.
// Only the two ids, never a title; nothing of it goes to the daemon.

const KEY = "kb:lists.last";

export function rememberList(kb: string, id: string): void {
  try {
    localStorage.setItem(KEY, `${kb}/${id}`);
  } catch {
    // No storage: the first list with something left is offered.
  }
}

export function isLastList(list: { kb: string; id: string }): boolean {
  try {
    return localStorage.getItem(KEY) === `${list.kb}/${list.id}`;
  } catch {
    return false;
  }
}
