// BPH-S3 — test builders for the pause wire facts, shaped as the daemon's ts-rs types are (explicit nulls).
import type { TermEnded } from "../../api/generated/TermEnded";
import type { TermResume } from "../../api/generated/TermResume";

export const resumeOf = (o: Partial<TermResume> = {}): TermResume => ({
  available: true,
  unavailable: null,
  harness: "claude",
  cwd: "/w/a",
  renderer: null,
  resume_sid: "sid-1",
  ...o,
});

export const endedOf = (o: Partial<TermEnded> = {}): TermEnded => ({
  reason: "paused_memory",
  by: "policy",
  at_unix: 1_000_000,
  exit_status: null,
  forced: null,
  memory: null,
  freed_bytes_est: null,
  idle_secs: null,
  capture_flushed: null,
  dirty_cwd: null,
  resume: resumeOf(),
  ...o,
});
