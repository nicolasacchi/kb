/** A non-2xx answer (or a client-side refusal, status 0) from a Drive call. */
export class DriveError extends Error {
  readonly status: number;
  /** problem+json `type` (e.g. `urn:kb:errors:terminal-conflict`), or null. */
  readonly type: string | null;
  /** The problem `detail`, verbatim (what the runner said), or the status line. */
  readonly detail: string;
  constructor(status: number, type: string | null, detail: string) {
    super(detail);
    this.name = "DriveError";
    this.status = status;
    this.type = type;
    this.detail = detail;
  }
}
