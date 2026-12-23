// BPH-A1 - the visible fallbacks for app-wide chrome regions. Plain markup and plain
// `<a href>` links only: no router hooks, no queries, nothing that can throw for the same
// reason the region just did. A link reloads the page, which is exactly what a degraded
// shell needs.

export function DegradedHeader() {
  return (
    <header className="kb-degraded kb-degraded--header" role="banner" data-testid="degraded-header">
      <a className="kb-degraded__home" href="/">
        kb
      </a>
      <span className="kb-degraded__msg">The header failed to load. Reload to retry.</span>
    </header>
  );
}

export function DegradedTabBar() {
  return (
    <nav className="kb-degraded kb-degraded--tabbar" aria-label="Primary" data-testid="degraded-tabbar">
      <a href="/">Home</a>
      <a href="/search">Search</a>
      <a href="/terminals">Terminals</a>
      <a href="/settings">Settings</a>
    </nav>
  );
}

export function DegradedSheet({ open, onClose }: { open: boolean; onClose: () => void }) {
  if (!open) return null;
  return (
    <div className="kb-degraded kb-degraded--sheet" role="dialog" aria-label="Navigation" data-testid="degraded-sheet">
      <p className="kb-degraded__msg">The menu failed to load. These links still work.</p>
      <a href="/">Home</a>
      <a href="/search">Search</a>
      <a href="/terminals">Terminals</a>
      <a href="/settings">Settings</a>
      <button type="button" onClick={onClose}>
        Close
      </button>
    </div>
  );
}
