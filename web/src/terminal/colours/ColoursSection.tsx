// Settings > Terminal: the colours terminals are drawn in, in this browser. Light or dark is one choice and the
// style of each is another (termStyles.ts says why), so both lists are always there, each with what it looks like.

import { memo, useId, useMemo, type ReactElement } from "react";
import { KBC_THEMES } from "@kb/ui/themes/registry.gen";
import {
  TERMINAL_STYLES,
  isKindMode,
  setTerminalColours,
  styleThemeId,
  xtermTheme,
  type KindMode,
  type TerminalKind,
  type TerminalStyle,
} from "../termStyles";
import { usePageTheme, useTerminalColours } from "../useTerminalLook";
import "./colours.css";

const MODES: readonly { value: KindMode; label: string }[] = [
  { value: "app", label: "Same as the app" },
  { value: "light", label: "Always light" },
  { value: "dark", label: "Always dark" },
  { value: "system", label: "Follow the system" },
];
const STYLES: readonly TerminalStyle[] = ["app", ...TERMINAL_STYLES];
const HUES = ["red", "yellow", "green", "cyan", "blue", "magenta"] as const;

/** A few words of a terminal in a theme. `page` is only there to draw it again when the page's own theme changes. */
const Sample = memo(function Sample({ themeId, page }: { themeId: string | null; page: string }): ReactElement {
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const t = useMemo(() => xtermTheme(themeId), [themeId, page]);
  return (
    <span className="kb-colours__sample" style={{ background: t.background, color: t.foreground }} aria-hidden="true">
      <span>
        $ git diff <span style={{ background: t.selectionBackground, color: t.selectionForeground }}>notes</span>
      </span>
      <span style={{ color: t.red }}>- old line</span>
      <span style={{ color: t.green }}>+ new line</span>
      <span>
        {HUES.map((h) => (
          <span key={h} style={{ color: t[h] }}>
            {"\u25a0 "}
          </span>
        ))}
        <span style={{ color: t.brightBlack }}>dim</span>
      </span>
    </span>
  );
});

function Styles({ kind, value, page }: { kind: TerminalKind; value: TerminalStyle; page: string }): ReactElement {
  const name = useId();
  return (
    <fieldset className="kb-colours__set" data-testid={`settings-term-${kind}`}>
      <legend>{kind === "light" ? "Light style" : "Dark style"}</legend>
      <div className="kb-colours__list">
        {STYLES.map((style) => {
          const themeId = styleThemeId(style, kind);
          return (
            <label key={style} className="kb-colours__style">
              <Sample themeId={themeId} page={page} />
              <span>
                <input
                  type="radio"
                  name={name}
                  value={style}
                  checked={value === style}
                  onChange={() => setTerminalColours(kind === "light" ? { light: style } : { dark: style })}
                />{" "}
                {style === "app" ? "Same as the app" : KBC_THEMES.find((t) => t.id === themeId)?.name}
              </span>
            </label>
          );
        })}
      </div>
    </fieldset>
  );
}

export default function ColoursSection(): ReactElement {
  const headingId = useId();
  const colours = useTerminalColours();
  const page = usePageTheme();
  return (
    <section aria-labelledby={headingId} data-testid="settings-term-colours">
      <h3 id={headingId} className="settings__h3">Colours</h3>
      <p>
        <label>
          Light or dark{" "}
          <select
            data-testid="settings-term-kind"
            value={colours.mode}
            onChange={(e) => {
              if (isKindMode(e.target.value)) setTerminalColours({ mode: e.target.value });
            }}
          >
            {MODES.map((m) => (
              <option key={m.value} value={m.value}>
                {m.label}
              </option>
            ))}
          </select>
        </label>
      </p>
      <p className="muted">
        For this browser. One terminal can be changed alone: Colours in its More menu. When the theme changes here, Claude
        and omp in the terminals on screen change with it. One you open later keeps its kind and offers the change. A
        program that cannot follow keeps its colours, and the terminal says so; so does a Claude session continued from
        Past sessions, until it restarts.
      </p>
      <p>
        <label>
          <input
            type="checkbox"
            data-testid="settings-term-own-theme"
            checked={!colours.ownTheme}
            onChange={(e) => setTerminalColours({ ownTheme: e.target.checked ? undefined : true })}
          />{" "}
          Let kb choose light or dark for Claude and omp
        </label>
      </p>
      <p className="muted">
        For terminals you start or resume from here. It holds for that one session and is not written to their own
        settings. Off, each stays on the theme you set in it, and only the ground of its terminal follows the choice above.
        Needs a terminal runner that knows light and dark.
      </p>
      <Styles kind="light" value={colours.light} page={page} />
      <Styles kind="dark" value={colours.dark} page={page} />
    </section>
  );
}
