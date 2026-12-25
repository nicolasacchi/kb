// How much room to keep for a diff that has not loaded yet.
//
// A file section that starts as one line and grows to hundreds pushes everything below it down. The counts
// the file list already carries are enough for a close guess, so the page is roughly its final height from
// the start.

export interface DiffRoomFile {
  status: string;
  additions: number;
  deletions: number;
}

/// Rows to reserve for one file. An added or deleted file is one run of changed lines. Any other file spreads
/// its changes over hunks, and each hunk brings its header and `context` lines on both sides.
export function estimateDiffRows(file: DiffRoomFile, context = 3): number {
  const changed = file.additions + file.deletions;
  if (changed === 0) return 1;
  if (/^[AD]/i.test(file.status)) return changed + 1;
  const hunks = Math.max(1, Math.round(Math.sqrt(changed)));
  return changed + hunks * (2 * context + 1);
}
