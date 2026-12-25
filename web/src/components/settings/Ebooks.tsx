import { useId, useState } from "react";
import type { EbookKept } from "../../api/generated/EbookKept";
import type { EbookProblem } from "../../api/generated/EbookProblem";
import { reasonOf, useEbooks, useForgetEbook, useKeepChange } from "../../hooks/useEbooks";
import { timeAgo } from "../../lib/time";
import { toast } from "../../lib/toast";
import { useConfirm } from "../ConfirmProvider";

// Ebooks tab: the books that were sent to Folio. The tab exists only when a
// Folio is configured (`routes/settings.tsx`).
export default function Ebooks() {
  const { data } = useEbooks({ onOpen: true });
  if (!data) return null;
  return (
    <section className="settings__section" aria-label="ebooks">
      <h2 className="settings__h2">Ebooks</h2>
      <p className="settings__hint">
        The books you sent to Folio. One that keeps itself up to date is sent again when its text
        has changed and has then been left alone for a quarter of an hour.
      </p>
      {data.lost && (
        <div className="settings__error kb-ebooks__lost" role="alert">
          {data.lost}
        </div>
      )}
      {data.books.length === 0 ? (
        <p className="settings__hint">
          No book yet. “Make an ebook” is in the menu of every document, folder and reading list.
        </p>
      ) : (
        <ul className="kb-ebooks">
          {data.books.map((b) => (
            <Book key={b.key} book={b} />
          ))}
        </ul>
      )}
      {data.notes ? (
        <p className="settings__hint">
          What you underline and write in these books comes back as comments on the documents.
        </p>
      ) : (
        <p className="settings__hint">
          What you underline and write in these books stays in Folio. To have it here as comments,
          set <code>notes_for</code> under <code>[ebook]</code> in the configuration.
        </p>
      )}
    </section>
  );
}

/// What a person can do about it, after the daemon's own words.
function nextStep(problem: EbookProblem, keep: boolean): string {
  if (!keep) return "To send it again, make the ebook once more.";
  return problem.person
    ? "Once that is put right, make the ebook once more; kb also tries when its text changes."
    : "Nothing to do: kb tries again by itself.";
}

function Book({ book }: { book: EbookKept }) {
  const titleId = useId();
  const confirm = useConfirm();
  const forget = useForgetEbook();
  const { changing, change } = useKeepChange();
  const [forgetting, setForgetting] = useState(false);

  const facts = [
    book.kb,
    book.source_label,
    `last sent ${timeAgo(book.last_sent)}`,
    book.notes > 0 && (book.notes === 1 ? "1 note came back" : `${book.notes} notes came back`),
  ].filter(Boolean);

  const onForget = async () => {
    const ok = await confirm({
      title: "Forget this book?",
      body: `kb no longer sends “${book.title}” by itself and brings no more notes back from it. The book stays in Folio, and the comments already here stay too.`,
      confirmLabel: "Forget",
    });
    if (!ok) return;
    setForgetting(true);
    try {
      await forget(book.key);
    } catch (e) {
      toast.err(`forget the book failed: ${reasonOf(e)}`);
      setForgetting(false);
    }
  };

  return (
    <li className="kb-ebooks__book" aria-labelledby={titleId}>
      <h3 id={titleId} className="settings__h3">
        {book.title}
      </h3>
      <p className="settings__hint" title={new Date(book.last_sent * 1000).toLocaleString()}>
        {facts.join(" · ")}
      </p>
      {book.problem && (
        <div className={`kb-ebooks__problem${book.problem.person ? " is-person" : ""}`}>
          <p>
            {book.problem.text} <span>({timeAgo(book.problem.since)})</span>
          </p>
          <p>{nextStep(book.problem, book.keep)}</p>
        </div>
      )}
      <div className="kb-ebooks__acts">
        <label className="kb-ebooks__keep">
          <input
            type="checkbox"
            aria-describedby={titleId}
            checked={changing ?? book.keep}
            onChange={(e) => {
              if (changing === null) void change(book.key, e.target.checked);
            }}
          />
          Keep it up to date
        </label>
        <a
          className="kb-ebooks__open"
          href={book.url}
          target="_blank"
          rel="noopener noreferrer"
          aria-describedby={titleId}
        >
          Open in Folio
        </a>
        <button
          type="button"
          className="settings__btn settings__btn--sm settings__btn--danger"
          aria-describedby={titleId}
          disabled={forgetting}
          onClick={() => void onForget()}
        >
          Forget
        </button>
      </div>
    </li>
  );
}
