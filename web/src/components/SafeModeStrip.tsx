import { exitSafeMode, isAutoSafeMode } from "../lib/safeMode";

// BPH-A1 - the persistent "safe mode is on" strip, first row of the app shell while the
// flag is set. The exit button is the way out on an installed phone app (no address bar).
export default function SafeModeStrip() {
  return (
    <div className="kb-safestrip" role="status" data-testid="safe-mode-strip">
      <span>
        Safe mode: some live features are off{isAutoSafeMode() ? " (turned on after repeated crashes)" : ""}.
      </span>
      <button type="button" onClick={exitSafeMode}>
        Exit safe mode
      </button>
    </div>
  );
}
