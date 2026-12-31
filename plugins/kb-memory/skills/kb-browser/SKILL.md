---
name: kb-browser
description: Work with the browser of this kb terminal, which the person can watch and take over. Use when a page needs the person (a login, a one-time code, a captcha, a payment, a consent), when a browser command answers that the person is using the browser, or when you go on after they gave it back. Only in a terminal of kb that has PLAYWRIGHT_MCP_CDP_ENDPOINT set.
---

# The kb browser

In a terminal of kb your browser tools may already be connected to one hidden
browser that kb runs for this terminal. You use it as always. The person can open
it in kb at any time, on the computer or on the phone, see the page, take it over
and give it back.

**Is it there?** `test -n "$PLAYWRIGHT_MCP_CDP_ENDPOINT" && echo yes`. Without it
there is no kb browser: do what you do otherwise. Never print the value: who has it
can use the browser.

## When to ask the person

Ask when the page wants something that is theirs: a login, a one-time code, a
captcha, a payment, terms to accept in their name. Do not ask for what you can do
yourself. **Never ask for a password or a code in the terminal**, and never type one
that they did not give you for this.

1. Open the page where they should act, and stay on it.
2. Ask with your question tool (`AskUserQuestion` in Claude Code, `ask` in omp),
   and say **kb browser** in the question. With these words kb shows them a
   button that opens the browser. For example: *Please log in to the shop in the
   kb browser, then answer Done.* Offer the answers *Done* and *I cannot*.
3. Ask once and wait for the answer. Do not use the browser meanwhile.

If they say that they see no button, kb may have the view switched off: ask them how
they want to go on.

## When they have it

Your connection ends in the middle of a call, or a call answers *The person is using
this browser now*. That is no fault. Do not try again in a loop, do not start another
browser, and do not go around it with `curl` or another tool. Say that you wait, and
ask them to tell you when they are done.

## When they gave it back

Look at the page first: it may be loaded anew, or another one than before.
Password and code fields are empty now. Never look for what was typed.

- **Claude Code**: the Playwright tools connect by themselves. Take a new snapshot;
  the old element references are gone.
- **omp**: the old tab is closed for you. `await browser.targets()` lists the pages,
  `await browser.open({ target: "<id>" })` opens the same one again. The message that
  sent you away named the id.

They are logged in now, and you act in their name. Do only what you were asked to. Ask
again before you buy, send, publish or delete something.

## Limits

The browser is closed after an hour without use, unless the person drove it. It ends
with the terminal. Logins go with it, unless the person chose to keep them for this
project. If a call says that the browser cannot start, tell the person what it said.
