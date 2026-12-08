// SHAREFILES — the "Upload a file" entry. A button plus a hidden
// `<input type=file multiple>` with NO `accept` (any type). The picked files go
// into the in-memory hand-off and the browser moves to /send-file, the confirm
// page. Hidden entirely when the terminal tier is not admitted: no dead button.
//
// Why this exists instead of the OS share sheet: a share_target POST is a
// browser navigation that cannot carry the terminal intent header, and receiving
// it without a service worker (#24) would need a second, weaker upload door.

import { useRef, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { useNavigate } from "react-router-dom";
import { useIdentity } from "../../hooks/useArtifactHost";
import { setHandoff } from "./handoff";
import "./sendFile.css";

export const SEND_FILE_PATH = "/send-file";

export function UploadEntry({
  onNavigate,
  variant = "row",
  term,
}: {
  /** Called just before navigating (the capture sheet closes itself here). */
  onNavigate?: () => void;
  /** `icon` (PHUIHUB, the phone hub header): the same button as an icon-only 44 px control. */
  variant?: "row" | "compact" | "icon";
  /** Preselect this terminal on the confirm page. */
  term?: string;
}): ReactElement | null {
  const identity = useIdentity();
  const navigate = useNavigate();
  const input = useRef<HTMLInputElement | null>(null);
  if (identity?.terminal_admitted !== true) return null;
  return (
    <div className={`kb-sendfile-entry kb-sendfile-entry--${variant}`} data-testid="upload-entry">
      <input
        ref={input}
        type="file"
        multiple
        className="kb-sendfile-entry__input"
        data-testid="upload-entry-input"
        aria-label="Choose files to upload to a terminal"
        tabIndex={-1}
        onChange={(e) => {
          const files = Array.from(e.target.files ?? []);
          e.target.value = "";
          if (files.length === 0) return;
          setHandoff(files);
          onNavigate?.();
          navigate(term ? `${SEND_FILE_PATH}?term=${encodeURIComponent(term)}` : SEND_FILE_PATH);
        }}
      />
      <button
        type="button"
        className="kb-sendfile-entry__btn"
        data-testid="upload-entry-btn"
        {...(variant === "icon" ? { "aria-label": "Upload a file", title: "Upload a file" } : {})}
        onClick={() => input.current?.click()}
      >
        {variant === "icon" ? <Icon.Upload aria-hidden="true" /> : "Upload a file"}
      </button>
      {variant === "row" ? (
        <p className="kb-sendfile-entry__hint">Any file, kept in kb through a terminal. You choose which terminal next.</p>
      ) : null}
    </div>
  );
}
