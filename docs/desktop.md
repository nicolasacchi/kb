# kb and your desktop

kb does not know which desktop you use, and names none. It gives a few plain
pieces, and a desktop puts them together. The recipes below are examples: copy
one, change it, or write your own for another desktop.

## The pieces

| Piece | What it gives |
|---|---|
| `kb sessions needs` | One status line: how many sessions wait for you |
| The address of a page | A project opens at `/terminals?project=<name>` |
| The notification of the browser | You turn it on in kb; your desktop shows it |

Two more are planned: a short address for each window (`/w/p/<project>`,
`/w/g/<group id>`), and a window title that begins with the project's name. Where
a recipe waits for them, it says **later**.

## The status line

```
$ kb sessions needs
2 wait for you, the longest since 14:05, 3 working
```

| Flag | What it does |
|---|---|
| `--json` | The same as one line of JSON, for a program |
| `--projects` | Also the names of the projects where somebody waits |
| `--follow` | Stays, and prints a new line when something changed |
| `--daemon URL` | Another kb |

| Exit code | Meaning |
|---|---|
| 0 | Nobody waits |
| 3 | Somebody waits |
| 1 | Nobody can say: kb does not answer, or it has just started and cannot know it yet |
| 2 | A wrong flag |

So a script can ask before the laptop goes to sleep:
`kb sessions needs && systemctl suspend`. That looks only at who waits: agents that
work are put to sleep too.

With `--follow` there is no such exit code: it ends only when you stop it or when
nobody reads its output any more.

The JSON (`kb-needs/1`, [protocols.md](protocols.md)):

```json
{"schema":"kb-needs/1","reached":true,"waiting":2,"working":3,"waiting_since":1767189900,"just_started":false,"not_known":0}
```

- `waiting`, `working` and `waiting_since` (Unix seconds) are `null` when
  `reached` is false. That is not zero: show it as "unknown".
- `waiting` is also `null` when kb knows of nobody who waits but cannot be sure.
  It is never 0 then.
- `not_known` is how many more sessions may wait, after a restart of kb. `null`:
  nobody can say, or an older kb.
- `just_started` is true while kb has not asked the sessions yet, some seconds after
  its start. With an older kb: for five minutes. The number can be too low then.
- With `--projects` there is also `projects`: `[{"project", "waiting",
  "waiting_since"}]`, the longest wait first. `project` is `null` for a session
  that runs in no project.

What it counts:

- **Waiting** is a session that asks you something: a permission, a question, a
  plan. A session that has only finished its turn does not count, or the number
  would never go away.
- **Working** is a turn in progress. One that has been silent for 45 minutes is in
  neither number.
- Claude Code and omp count alike, in a kb terminal or outside. A terminal you
  snoozed on the page still counts.
- After a restart kb asks the sessions again. What it cannot find out is in
  `not_known` ([live-sessions.md](live-sessions.md#after-a-restart-of-the-daemon)).

It never prints a title, a question or a path, so nothing private shows on a
shared screen. Project names come only with `--projects`.

It reads `GET /api/sessions/live-status` with your usual token, and nothing from a
terminal. With `--follow` it looks again when kb reports a change, and once a
minute.

## The recipes

They are in [`contrib/desktop/`](../contrib/desktop/). Copy the folder to
`~/.config/kb-desktop/`. They need `jq`. If your kb is not at
`http://localhost:4000`, change the line that begins with `url=`.

**Tried or not.** The scripts run in CI against stand-ins for each program, also
with odd project names. No recipe was tried on a real desktop yet: those parts
come from the documentation of Waybar 0.16, Omarchy 4.6.3, sway 1.12 and
Hyprland 0.57.

### A number on the bar

You see nothing, or `2 waiting`, or `kb ?` when nobody can say.

| Bar | Files |
|---|---|
| Waybar | [`kb-bar.sh`](../contrib/desktop/kb-bar.sh), [`waybar.jsonc`](../contrib/desktop/waybar.jsonc) |
| Omarchy's own bar (since version 4 it is not Waybar) | [`kb-bar.sh`](../contrib/desktop/kb-bar.sh), [`omarchy-bar.json`](../contrib/desktop/omarchy-bar.json) |

On Omarchy the entry goes into `~/.config/omarchy/shell.json`, in one of the lists
under `bar.layout`. If you have no such file, copy Omarchy's default one first:
your file replaces it whole.

### One key: go to who waits

The key takes you to the window of the project that has waited the longest. If
there is no such window, it opens one. If nobody waits, nothing happens.

| Desktop | Files |
|---|---|
| sway | [`kb-next-sway.sh`](../contrib/desktop/kb-next-sway.sh), key in [`sway.conf`](../contrib/desktop/sway.conf) |
| Hyprland, Omarchy | [`kb-next-hyprland.sh`](../contrib/desktop/kb-next-hyprland.sh), key in [`hyprland.lua`](../contrib/desktop/hyprland.lua) |

**Later:** the script finds a window by its title, `<project>: ...`. kb does not
write that title yet, so **today every press opens a new window**. When kb has the
window addresses, change the one line the script marks.

### Each project on its own desktop

Works today, with any window manager: go to the desktop you want, then open the
project's address in a new window. New windows open where you are.

**Later**, by itself: the window rules in
[`sway.conf`](../contrib/desktop/sway.conf) (by title) and
[`hyprland.lua`](../contrib/desktop/hyprland.lua) (by the class of a Chromium app
window, because Hyprland decides before there is a title). With Firefox, keep kb
as the only tab of its window: the title is the one of the tab in front.

### Each project in the applications menu

[`kb-desktop-entry.sh`](../contrib/desktop/kb-desktop-entry.sh) prints a
`.desktop` file, the format that menus on Linux read:

```
sh kb-desktop-entry.sh shop > ~/.local/share/applications/kb-shop.desktop
```

Opened twice, it gives two windows.

### Notifications

1. In kb, turn on notifications and allow them in the browser.
2. A click should take you to the window. sway only colours the desktop until you
   add the last line of [`sway.conf`](../contrib/desktop/sway.conf). Omarchy does
   it already; for plain Hyprland see the end of
   [`hyprland.lua`](../contrib/desktop/hyprland.lua). Both apply to all programs.

One limit: kb asks for a notification when its page is hidden. A browser may not
learn that its window is on another desktop, and then none comes. The number on
the bar does not depend on that.

## Another desktop

You need three things: a way to run a command and show its line, a way to find a
window by its title, and a way to open an address. Start from
[`kb-next-sway.sh`](../contrib/desktop/kb-next-sway.sh); only its last line is about
sway.
