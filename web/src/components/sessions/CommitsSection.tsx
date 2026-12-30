// The commits a session recorded. Hidden when none. The prop is the minimal
// shape (kind/sha/subject), so the session page passes the card's own rows.
export interface CommitRow {
  kind: string;
  sha?: string;
  subject?: string;
}

/// The section around it says "Commits" and the count.
export function CommitsSection({ commits }: { commits: readonly CommitRow[] }) {
  if (commits.length === 0) return null;
  return (
    <section className="kb-ses__ins-section">
      <ul className="kb-ses__ins-list kb-ses__commits">
        {commits.map((c, i) => (
          <li key={i} className="kb-ses__commit">
            {c.sha && <code className="kb-ses__commit-sha">{c.sha}</code>}
            <span className="kb-ses__commit-kind">{c.kind}</span>
            {c.subject && (
              <span className="kb-ses__commit-subject">{c.subject}</span>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}
