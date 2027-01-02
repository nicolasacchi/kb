// Settings > Terminal: where the links of the installed app open on an Android phone (`linksOut.ts`).

import type { ReactElement } from "react";
import { otherBrowser, setLinksOut, useLinksOut } from "../linksOut";

export default function LinksOutSetting(): ReactElement | null {
  const on = useLinksOut();
  const to = otherBrowser();
  if (to === null) return null;
  return (
    <>
      <label>
        <input type="checkbox" data-testid="settings-links-out" checked={on} onChange={(e) => setLinksOut(e.target.checked)} /> In the app on this
        phone, open links in {to.name}
      </label>
      <p className="muted" data-testid="settings-links-out-caption">
        Otherwise a link opens over the app and hides the terminal until you go back: the browser of the app does that, and
        kb cannot change it. In {to.name} it has its own place among the open apps. {to.name} must be installed, and for links
        to kb itself you log in there once. This browser may ask before it opens {to.name}; after a
        Cancel, links open over the app for an hour.
      </p>
    </>
  );
}
