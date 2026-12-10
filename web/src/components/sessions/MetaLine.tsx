// DK-SESS-A - one quiet `·`-separated line under a bar (count, funnel, presence, project stats). `ui/` and `web/`
// had no MetaLine (kb-code's lives in web-code), so the sessions page carries this small local one. The separator
// is drawn by CSS between whatever children actually rendered (`desk/sessions.css`), so a child that renders
// nothing (the funnel before its data lands) never leaves a stray dot.

import type { ReactNode } from "react";

export function MetaLine({ children, testId }: { children: ReactNode; testId?: string }) {
  return (
    <div className="kb-ses__metaline" {...(testId ? { "data-testid": testId } : {})}>
      {children}
    </div>
  );
}
