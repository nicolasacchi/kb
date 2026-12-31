// What is under the picture while the person drives: kb's own text field, and the keys a phone does not have.
//
// The field is a real one, so the phone's keyboard, accents, suggestions and paste work. What was typed goes at once;
// while a letter is being put together (an accent, a word of a phone's keyboard) it goes when it is whole, or when
// anything else is done. The field is dots when the page's is; it has no name, no form and no history, and it is
// emptied whenever the focus in the page moves on, so nothing of one field is ever shown in another.

import { useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactElement, type Ref } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import type { TermBrowserField } from "../../api/generated/TermBrowserField";
import type { TermBrowserKey } from "../../api/generated/TermBrowserKey";
import { useTapPress } from "../phone/useTapPress";
import { changeOf, keyOf, letters } from "./typed";
import { fieldLook } from "./words";

export interface TypeHandle {
  /** Send what is still being put together, and begin anew: the focus in the page is about to move. */
  moveOn: () => void;
  focus: () => void;
}

export interface TypeBarProps {
  field: TermBrowserField | null;
  /** Another field may have the focus by now, on a page with a login. */
  unsure: boolean;
  phone: boolean;
  send: (events: readonly TermBrowserEvent[]) => void;
  /** F6: out of the page, to the buttons of the view. */
  onLeave: () => void;
  handle: Ref<TypeHandle>;
}

const press = (key: TermBrowserKey): TermBrowserEvent => ({ kind: "key", key });
/** After these the focus can be somewhere else. */
const MOVE_ON: ReadonlySet<TermBrowserKey> = new Set(["enter", "tab", "back_tab", "escape", "back", "reload", "up", "down"]);

export function TypeBar({ field, unsure, phone, send, onLeave, handle }: TypeBarProps): ReactElement {
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLSelectElement>(null);
  const [text, setText] = useState("");
  const sent = useRef("");
  const composing = useRef(false);
  const hintId = useId();
  const tap = useTapPress();
  const look = fieldLook(field, unsure, phone);
  const choice = field?.kind === "choice" ? field : null;

  const commit = (now: string): void => {
    const was = sent.current;
    sent.current = now;
    send(changeOf(was, now));
  };
  const moveOn = (): void => {
    if (input.current !== null) commit(input.current.value);
    sent.current = "";
    setText("");
  };
  const focus = (): void => (list.current ?? input.current)?.focus({ preventScroll: true });
  useImperativeHandle(handle, () => ({ moveOn, focus }));

  // What was typed under dots is never shown in letters, whoever changed the field.
  const [dots, setDots] = useState(look.masked);
  const gone = dots && !look.masked;
  useLayoutEffect(() => {
    if (gone) {
      sent.current = "";
      setText("");
    }
    setDots(look.masked);
  }, [gone, look.masked]);

  // The list takes the place of the field, and back: the keyboard stays where it was.
  const had = useRef(false);
  useEffect(() => {
    if (had.current && document.activeElement === document.body) focus();
  }, [choice === null]);
  const keep = { onFocus: () => void (had.current = true), onBlur: () => void (had.current = false) };

  const key = (k: TermBrowserKey): void => {
    if (MOVE_ON.has(k)) moveOn();
    send([press(k)]);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>): void => {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "F6") {
      e.preventDefault();
      e.stopPropagation();
      return onLeave();
    }
    const k = keyOf(e, choice !== null || text === "");
    // The list of kb takes its own arrows and Enter.
    if (k === null || (choice !== null && k !== "tab" && k !== "back_tab" && k !== "escape" && k !== "back")) return;
    e.preventDefault();
    e.stopPropagation();
    key(k);
  };
  const onPaste = (e: ClipboardEvent<HTMLInputElement>): void => {
    const pasted = e.clipboardData.getData("text/plain").replace(/\r\n?/g, "\n");
    // A field of one line would lose the line ends: such a text goes as it is.
    if (!pasted.includes("\n")) return;
    e.preventDefault();
    moveOn();
    send([{ kind: "text", text: pasted }]);
  };
  const back = (): void => {
    const now = input.current?.value ?? "";
    if (now === "") return key("backspace");
    const less = letters(now).slice(0, -1).join("");
    setText(less);
    commit(less);
  };

  const keys: readonly { id: string; label: string; icon: ReactElement; act: () => void }[] = [
    { id: "back", label: "Page before", icon: <Icon.ArrowLeft />, act: () => key("back") },
    ...(phone
      ? [
          { id: "tab", label: "Next field", icon: <Icon.Tab />, act: () => key("tab") },
          { id: "backspace", label: "Backspace", icon: <Icon.Backspace />, act: back },
          { id: "enter", label: "Enter", icon: <Icon.Enter />, act: () => key("enter") },
        ]
      : []),
  ];

  return (
    <div className="kb-brws__type" role="group" aria-label="Type into the page">
      {choice !== null ? (
        <select
          ref={list}
          className="kb-brws__field"
          data-testid="browser-choice"
          aria-label="Choose from the list of the page"
          value={choice.chosen ?? ""}
          onChange={(e) => send([{ kind: "choose", index: Number(e.target.value) }])}
          onKeyDown={onKeyDown}
          {...keep}
        >
          {choice.chosen === null ? <option value="">Choose</option> : null}
          {choice.choices.map((c, i) => (
            <option key={i} value={i}>
              {c}
            </option>
          ))}
        </select>
      ) : (
        <input
          ref={input}
          className="kb-brws__field"
          data-testid="browser-field"
          data-masked={look.masked ? "1" : "0"}
          type={look.masked ? "password" : "text"}
          inputMode={look.inputMode}
          enterKeyHint="go"
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          // Password managers read these: this field is not where a login of kb is.
          data-1p-ignore=""
          data-lpignore="true"
          data-bwignore="true"
          data-form-type="other"
          aria-label={look.label}
          aria-describedby={phone ? undefined : hintId}
          placeholder={look.label}
          value={gone ? "" : text}
          onChange={(e) => {
            setText(e.target.value);
            if (!composing.current) commit(e.target.value);
          }}
          onCompositionStart={() => void (composing.current = true)}
          onCompositionEnd={(e) => {
            composing.current = false;
            commit(e.currentTarget.value);
          }}
          onPaste={onPaste}
          onKeyDown={onKeyDown}
          {...keep}
        />
      )}
      {keys.map((k) => (
        <IconBtn key={k.id} className="kb-brws__key" label={k.label} icon={k.icon} testId={`browser-key-${k.id}`} {...tap(k.id, k.act)} />
      ))}
      {phone ? null : (
        <p className="kb-brws__hint" id={hintId}>
          Tab and Esc go to the page. <kbd>F6</kbd> goes to the buttons.
        </p>
      )}
    </div>
  );
}
