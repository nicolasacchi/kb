// What to say when a file cannot be shown, and what can be done about it.
// Pure: the reader, its second pane and the document lens say the same words.

/// `no-repo` and `no-file` are answers: asking again changes nothing. `refused`
/// is the server saying no to this request. `failed` may work next time.
export type FileProblem = "no-repo" | "no-file" | "refused" | "failed";

export function fileProblem(error: unknown): FileProblem {
  const status = (error as { status?: unknown } | null)?.status;
  if (typeof status !== "number") return "failed";
  if (status === 404) {
    const message = error instanceof Error ? error.message : "";
    return /no such repo/i.test(message) ? "no-repo" : "no-file";
  }
  return status >= 400 && status < 500 ? "refused" : "failed";
}

export interface FileStateText {
  title: string;
  reason: string;
}

/// `ref` is the commit or branch the file was asked for at; none means the
/// working tree.
export function fileProblemText(
  problem: FileProblem,
  at: { repo: string; path: string; ref?: string },
  message: string,
): FileStateText {
  switch (problem) {
    case "no-repo":
      return {
        title: "Repo not found",
        reason: `There is no repo named ${at.repo} here.`,
      };
    case "no-file":
      return {
        title: "File not found",
        reason: at.ref
          ? `${at.path} does not exist at ${at.ref}.`
          : `${at.path} is not in the working tree. It may have been moved, renamed or deleted.`,
      };
    case "refused":
      return { title: "This file cannot be shown", reason: message };
    case "failed":
      return { title: "The file did not load", reason: message };
  }
}

export function fileName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}
