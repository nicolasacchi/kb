// TERMNOTIFY - the opt-in control for browser notifications. Self-contained: it
// reads and writes only the notify pref, takes no props, and is mounted by
// whichever unit owns terminal settings. The permission prompt is requested
// from the click itself and the pref is stored only when it is granted.
// NOTIFYWIRE: where a system notification cannot work (no Notification API, or
// Android Chrome whose constructor throws and no service worker exists) the
// control is a disabled switch with one honest sentence and never writes.

import { useEffect, useState, type ChangeEvent, type ReactElement } from "react";
import { getNotifyPref, setNotifyPref } from "./notifyPref";
import { UNSUPPORTED_CAPTION, findSwRegistration, notifySupport } from "./notifySupport";

export function NotifyToggle(): ReactElement {
  const support = notifySupport();
  const [swReady, setSwReady] = useState(false);
  useEffect(() => {
    if (support !== "needs-sw") return undefined;
    let live = true;
    void findSwRegistration().then((r) => {
      if (live && r !== null) setSwReady(true);
    });
    return () => {
      live = false;
    };
  }, [support]);
  const usable = support === "ok" || (support === "needs-sw" && swReady);
  // `on` is DERIVED at render from the stored pref (and `usable`, applied below), so it
  // is right the moment the async support probe resolves; state holds only the result
  // of the operator's own click.
  const [clicked, setOn] = useState<boolean | null>(null);
  const on = clicked ?? getNotifyPref();
  const [denied, setDenied] = useState(
    () => support !== "unsupported" && Notification.permission === "denied",
  );

  const onChange = (e: ChangeEvent<HTMLInputElement>) => {
    if (!usable) return;
    if (!e.target.checked) {
      setNotifyPref(false);
      setOn(false);
      return;
    }
    // No await before the call: the request must run inside the user gesture.
    const p = Notification.requestPermission();
    void Promise.resolve(p).then(
      (res) => {
        if (res === "granted") {
          setNotifyPref(true);
          setOn(true);
          setDenied(false);
        } else {
          setNotifyPref(false);
          setOn(false);
          setDenied(res === "denied");
        }
      },
      () => {
        setNotifyPref(false);
        setOn(false);
      },
    );
  };

  return (
    <label className="kb-term-notify">
      <input type="checkbox" checked={usable && on} disabled={!usable} onChange={onChange} />{" "}
      Notify me when another terminal needs me
      {!usable && (
        <span className="kb-term-notify__cap" data-testid="notify-unsupported">
          {" "}
          {UNSUPPORTED_CAPTION}
        </span>
      )}
      {usable && denied && <span className="kb-term-notify__cap"> (blocked by the browser)</span>}
    </label>
  );
}

export default NotifyToggle;
