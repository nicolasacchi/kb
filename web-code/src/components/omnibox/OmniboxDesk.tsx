import { Keycap } from "@kb/ui/Keycap";
import { Icon } from "../iconSet";

// DK-CODE-B - the desktop-only parts of the Omnibox: the head's leading icon and repo chip, the footer
// key legend and the empty-state prefix legend. Omnibox.tsx renders these only when `!isMobile`; the phone
// keeps its own markup byte for byte.

/// The leading Search icon and, when the box is scoped to a repo, a non-interactive repo chip.
export function OmniboxHeadLead({ repo, commandMode }: { repo?: string; commandMode: boolean }) {
  return (
    <>
      <span className="kbc-omnibox__lead" aria-hidden="true">
        <Icon.Search aria-hidden />
      </span>
      {repo && !commandMode && (
        <span className="kbc-omnibox__repo" title={`Searching in ${repo}`}>
          {repo}
        </span>
      )}
    </>
  );
}

/// The footer legend: arrow and enter icons beside keycaps. The words stay ("row", "section", "open"/"run",
/// "close") so the legend reads without the icons.
export function OmniboxKeys({ commandMode }: { commandMode: boolean }) {
  return (
    <>
      <span className="kbc-omnibox__keygroup">
        <Icon.ArrowUp aria-hidden />
        <Icon.ArrowDown aria-hidden /> row
      </span>
      {!commandMode && (
        <span className="kbc-omnibox__keygroup">
          <Keycap text="Tab" /> section
        </span>
      )}
      <span className="kbc-omnibox__keygroup">
        <Icon.Enter aria-hidden /> {commandMode ? "run" : "open"}
      </span>
      <span className="kbc-omnibox__keygroup">
        <Keycap text="Esc" /> close
      </span>
    </>
  );
}

/// The empty-state prefix legend (`>` `@` `#` `/` `~`), each prefix a keycap.
export function OmniboxLegend({ prefix }: { prefix: string }) {
  return (
    <span className="kbc-omnibox__legend">
      <Keycap text={prefix} /> commands · <Keycap text="@" /> symbols · <Keycap text="#" /> files ·{" "}
      <Keycap text="/" /> text · <Keycap text="~" /> sessions
    </span>
  );
}
