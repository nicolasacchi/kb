// What the runner asks a page, in a script world of its own: the page and the
// agent's scripts do not see it. `OP` is replaced with one of the names below.
(() => {
  const roots = [];
  for (const more = [document]; more.length; ) {
    const root = more.pop();
    roots.push(root);
    for (const e of root.querySelectorAll("*")) if (e.shadowRoot) more.push(e.shadowRoot);
  }
  const all = (css) => roots.flatMap((root) => [...root.querySelectorAll(css)]);
  const said = (e) => `${e.autocomplete || ""} ${e.name || ""} ${e.id || ""}`;
  const CODE = /one-time-code|one.?time|verification.?code|security.?code|passcode|(^|[^a-z])(otp|totp|2fa|mfa)([^a-z]|$)/i;
  const isCode = (e) => e.localName === "input" && CODE.test(said(e));
  const isPassword = (e) => e.type === "password" || /password/i.test(e.autocomplete || "");
  // A password stays one after "show password" made a text field of it.
  const secrets = (globalThis.kbSecrets ??= new Set());
  for (const e of all("input")) if (isPassword(e) || isCode(e)) secrets.add(e);

  const ops = {
    // The field with the focus, and whether a password field is there.
    probe() {
      let e = document.activeElement;
      while (e?.shadowRoot?.activeElement) e = e.shadowRoot.activeElement;
      const out = { login: all("input[type=password]").some((p) => p.offsetParent !== null), focus: document.hasFocus() };
      const kinds = { search: "text", text: "text", email: "email", tel: "tel", number: "number", url: "url", password: "password" };
      if (!e || e.disabled || e.readOnly) return out;
      if (e.localName === "select") {
        out.kind = "choice";
        out.choices = [...e.options].slice(0, 200).map((o) => o.label.trim().slice(0, 100));
        out.chosen = e.selectedIndex;
      } else if (e.localName === "input") {
        out.kind = secrets.has(e) ? (isCode(e) && e.type !== "password" ? "code" : "password") : kinds[e.type];
      } else if (e.localName === "textarea" || e.isContentEditable) out.kind = "text";
      return out;
    },
    // Whether loading the page anew could lose something.
    filled() {
      return (
        all("textarea").some((e) => e.value !== e.defaultValue) ||
        all("input").some((e) =>
          /^(checkbox|radio)$/.test(e.type)
            ? e.checked !== e.defaultChecked
            : !/^(hidden|submit|button|image|reset|range|color)$/.test(e.type) && e.value !== e.defaultValue,
        ) ||
        all("select").some((e) => {
          const own = [...e.options].findIndex((o) => o.defaultSelected);
          return !e.multiple && e.selectedIndex > 0 && e.selectedIndex !== own;
        })
      );
    },
    // Empty every secret field. Says how many held something.
    empty() {
      let n = 0;
      for (const e of secrets) {
        if (!e.value && !e.getAttribute("value")) continue;
        n++;
        e.removeAttribute("value");
        e.value = "";
        for (const type of ["input", "change"]) e.dispatchEvent(new Event(type, { bubbles: true }));
      }
      return n;
    },
    // Take the entry `ARG` of the list with the focus.
    choose() {
      let e = document.activeElement;
      while (e?.shadowRoot?.activeElement) e = e.shadowRoot.activeElement;
      if (e?.localName !== "select" || !e.options[ARG] || e.options[ARG].disabled) return false;
      e.selectedIndex = ARG;
      for (const type of ["input", "change"]) e.dispatchEvent(new Event(type, { bubbles: true }));
      return true;
    },
  };
  return ops.OP();
})()
