import { useCallback, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, fetchEbooks, forgetEbook, setEbookKeep } from "../api/client";
import type { EbookPreview } from "../api/generated/EbookPreview";
import type { EbooksKept } from "../api/generated/EbooksKept";
import { ebookKey } from "../lib/ebookSource";
import { toast } from "../lib/toast";

// The books that were sent to Folio (`["ebooks"]`). `ebook.sent` and
// `ebook.failed` refresh them through the bridge. A PATCH or a DELETE emits no
// event, so the two writes here put their result into the cache themselves.

const KEY = ["ebooks"] as const;

/// What went wrong, in the server's own words when it sent some.
export function reasonOf(e: unknown): string {
  if (e instanceof ApiError && e.problem?.detail) return e.problem.detail;
  return e instanceof Error ? e.message : String(e);
}

/// `onOpen`: read again at every mount, for the notes that came back since; no
/// event of a book tells of them.
export function useEbooks({ onOpen = false } = {}) {
  return useQuery({
    queryKey: KEY,
    queryFn: ({ signal }) => fetchEbooks(signal),
    refetchOnMount: onOpen ? "always" : true,
  });
}

export type KeepChange = {
  /** What was asked for and not answered yet. */
  changing: boolean | null;
  /** Resolves to the reason when it was refused. */
  change: (key: string, keep: boolean) => Promise<string | null>;
};

/// "Keep it up to date" of a book that was sent before.
export function useKeepChange(): KeepChange {
  const queryClient = useQueryClient();
  const [changing, setChanging] = useState<boolean | null>(null);
  const change = useCallback(
    async (key: string, keep: boolean) => {
      setChanging(keep);
      try {
        await setEbookKeep(key, keep);
        queryClient.setQueryData<EbooksKept>(
          KEY,
          (prev) =>
            prev && {
              ...prev,
              books: prev.books.map((b) => (b.key === key ? { ...b, keep } : b)),
            },
        );
        queryClient.setQueriesData<EbookPreview>({ queryKey: ["ebook"] }, (prev) =>
          prev && ebookKey(prev.plan) === key ? { ...prev, keep } : prev,
        );
        // The daemon may also have dropped the book's problem.
        void queryClient.invalidateQueries({ queryKey: KEY });
        return null;
      } catch (e) {
        const why = reasonOf(e);
        toast.err(`keep it up to date failed: ${why}`);
        return why;
      } finally {
        setChanging(null);
      }
    },
    [queryClient],
  );
  return { changing, change };
}

/// kb forgets a book; Folio keeps it.
export function useForgetEbook(): (key: string) => Promise<void> {
  const queryClient = useQueryClient();
  return useCallback(
    async (key: string) => {
      await forgetEbook(key);
      queryClient.setQueryData<EbooksKept>(
        KEY,
        (prev) => prev && { ...prev, books: prev.books.filter((b) => b.key !== key) },
      );
    },
    [queryClient],
  );
}
