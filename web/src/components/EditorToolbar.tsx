import type { Command } from "@codemirror/view";
import type { ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import {
  toggleBold,
  toggleItalic,
  toggleStrike,
  toggleInlineCode,
  insertLink,
  toggleHeading,
  toggleQuote,
  toggleBulletList,
  toggleOrderedList,
  toggleTaskList,
  insertCodeBlock,
  insertTable,
  insertCallout,
} from "../editor/commands";

// Formatting toolbar for the markdown editor. Buttons dispatch CM6 commands via
// `run`; `active` (from the editor's current selection) drives aria-pressed.
//
// The full set is shown on EVERY surface — at narrow widths the row simply
// flex-wraps (styles/editor.css), so no feature is ever hidden in the 360px
// panel vs the modal. Each button preventDefaults mousedown so clicking never
// blurs the editor or collapses the selection before the command reads it.

const isMac =
  typeof navigator !== "undefined" && /Mac|iP(hone|ad|od)/.test(navigator.platform);
const mod = isMac ? "⌘" : "Ctrl";

type Btn = {
  key: string; // toolbar id + active-format key
  glyph: ReactNode;
  /// PH2-TOOLS-B: the phone toolbar draws this shared icon instead of the text glyph.
  icon?: ReactNode;
  label: string;
  hint?: string;
  cmd?: Command;
  className?: string;
  toggle?: boolean; // reflects aria-pressed from `active`
};

const GROUPS: Btn[][] = [
  [
    { key: "bold", glyph: "B", label: "Bold", hint: `${mod}B`, cmd: toggleBold, className: "cme__tb-b", toggle: true },
    { key: "italic", glyph: "I", label: "Italic", hint: `${mod}I`, cmd: toggleItalic, className: "cme__tb-i", toggle: true },
    { key: "strike", glyph: "S", label: "Strikethrough", hint: `${mod}⇧X`, cmd: toggleStrike, className: "cme__tb-s", toggle: true },
    { key: "code", glyph: "</>", label: "Inline code", hint: `${mod}E`, cmd: toggleInlineCode, toggle: true },
    { key: "link", glyph: <Icon.Link />, label: "Link", hint: `${mod}K`, cmd: insertLink },
  ],
  [
    { key: "heading", glyph: "H", label: "Heading", hint: `${mod}⌥2`, cmd: toggleHeading(2), toggle: true },
    { key: "quote", glyph: "❝", icon: <Icon.Quote />, label: "Quote", cmd: toggleQuote, toggle: true },
  ],
  [
    { key: "bullet", glyph: "•", icon: <Icon.ListBullet />, label: "Bullet list", cmd: toggleBulletList, toggle: true },
    { key: "ordered", glyph: "1.", icon: <Icon.ListOrdered />, label: "Numbered list", cmd: toggleOrderedList, toggle: true },
    { key: "task", glyph: "☑", icon: <Icon.Tasks />, label: "Task list", cmd: toggleTaskList, toggle: true },
  ],
  [
    { key: "codeblock", glyph: "⌗", icon: <Icon.Code />, label: "Code block", cmd: insertCodeBlock },
    { key: "table", glyph: "▦", icon: <Icon.Table />, label: "Table", cmd: insertTable },
    { key: "callout", glyph: "!", icon: <Icon.Callout />, label: "Callout", cmd: insertCallout },
  ],
];

type Props = {
  run: (cmd: Command) => void;
  active: Set<string>;
  onAttach?: () => void;
  disabled?: boolean;
  /// PH2-TOOLS-B: the phone composer's format row, one horizontally scrollable
  /// line of 44 px icon buttons. Only the phone composer passes it; every other
  /// caller (and desktop) renders the markup it always did. The Attach button is
  /// not part of it: the composer row's own paperclip owns that verb.
  phone?: boolean;
};

export default function EditorToolbar({ run, active, onAttach, disabled, phone }: Props) {
  if (phone) {
    return (
      <div
        className="cme__toolbar cme__toolbar--phone"
        role="toolbar"
        aria-label="formatting"
        aria-disabled={disabled}
      >
        {GROUPS.map((group, gi) => (
          <div className="cme__tb-group" key={gi}>
            {group.map((b) => (
              <IconBtn
                key={b.key}
                className={`cme__tb-btn ${b.className ?? ""} ${
                  b.toggle && active.has(b.key) ? "is-active" : ""
                }`}
                label={b.label}
                titleText={b.hint ? `${b.label} · ${b.hint}` : b.label}
                icon={<span aria-hidden="true">{b.icon ?? b.glyph}</span>}
                aria-pressed={b.toggle ? active.has(b.key) : undefined}
                disabled={disabled}
                // Keep the editor focus + selection alive for the command.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => b.cmd && run(b.cmd)}
              />
            ))}
          </div>
        ))}
      </div>
    );
  }
  return (
    <div className="cme__toolbar" role="toolbar" aria-label="formatting" aria-disabled={disabled}>
      {GROUPS.map((group, gi) => (
        <div className="cme__tb-group" key={gi}>
          {group.map((b) => (
            <button
              key={b.key}
              type="button"
              className={`cme__tb-btn ${b.className ?? ""} ${
                b.toggle && active.has(b.key) ? "is-active" : ""
              }`}
              title={b.hint ? `${b.label} · ${b.hint}` : b.label}
              aria-label={b.label}
              aria-pressed={b.toggle ? active.has(b.key) : undefined}
              disabled={disabled}
              // Keep the editor focus + selection alive for the command.
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => b.cmd && run(b.cmd)}
            >
              <span aria-hidden="true">{b.glyph}</span>
            </button>
          ))}
        </div>
      ))}
      {onAttach && (
        <div className="cme__tb-group">
          <button
            type="button"
            className="cme__tb-btn"
            title="Attach file or image"
            aria-label="Attach file or image"
            disabled={disabled}
            onMouseDown={(e) => e.preventDefault()}
            onClick={onAttach}
          >
            <span aria-hidden="true"><Icon.Paperclip /></span>
          </button>
        </div>
      )}
    </div>
  );
}
