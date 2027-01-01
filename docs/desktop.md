# kb and your desktop

kb does not know which desktop you use, and names none. It gives a few plain
pieces, and a desktop puts them together. The recipes below are examples: copy
one, change it, or write your own for another desktop.

## The pieces

| Piece | What it gives |
|---|---|
| `kb sessions needs` | One status line: how many sessions wait for you |
| The address of a window | A project opens at `/w/p/<project>`, a named group at `/w/g/<group id>` |
| The title of that window | It begins with the name: `<project>: ...` |
| The notification of the browser | You turn it on in kb; your desktop shows it |

What such a window shows and keeps is in
[kb-term.md](kb-term.md#one-window-per-project-or-group). A group that is called like
a project has the same beginning of the title: give it another name when a rule
reads it.

## The status line

```
$ kb sessions needs
2 wait for you, the longest since 14:05, 3 working
```

| Flag | What it does |
|---|---|
| `--json` | The same as one line of JSON, for a program |
| `--projects` | Also the names of the projects where somebody waits |
| `--groups` | Also the named groups where somebody waits in a kb terminal |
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
- With `--groups` there is also `groups`: `[{"id", "name", "waiting",
  "waiting_since"}]`, the longest wait first. Only a session in a kb terminal is
  counted, because only that one shows in the window of a group. The key is absent
  when kb could not say.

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
shared screen. Names of projects come only with `--projects`, names of groups only
with `--groups`.

It reads `GET /api/sessions/live-status` with your usual token (with `--groups`
also `GET /api/groups`), and nothing from a terminal. With `--follow` it looks again
when kb reports a change, and once a minute.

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
that project has no window, it takes you to the window of the
[named group](kb-term.md#named-groups) that session is in. If there is neither, it
opens the project's window (the group's for a session in no project). If nobody
waits, nothing happens. If a program it needs is missing, a notification names it.

| Desktop | Files |
|---|---|
| sway | [`kb-next-sway.sh`](../contrib/desktop/kb-next-sway.sh), key in [`sway.conf`](../contrib/desktop/sway.conf) |
| Hyprland, Omarchy | [`kb-next-hyprland.sh`](../contrib/desktop/kb-next-hyprland.sh), key in [`hyprland.lua`](../contrib/desktop/hyprland.lua) |

The script finds a window by its title, `<project>: ...` or `<group>: ...`. Only a
window that is about that project or group has it; one that shows everything does not.

### Each project on its own desktop

With any window manager: go to the desktop you want, then open the
project's address in a new window. New windows open where you are.

By itself: the window rules in
[`sway.conf`](../contrib/desktop/sway.conf) (by title) and
[`hyprland.lua`](../contrib/desktop/hyprland.lua) (by the class of a Chromium app
window, because Hyprland decides before there is a title). With Firefox, keep kb
as the only tab of its window: the title is the one of the tab in front. A rule for a
named group is written like one for a project, with the group's name (for Hyprland, with
its id in the class).

**A rule moves a window once.** When you choose another project in a window, what
happens depends on the window manager.

- **sway.** `for_window` applies once: when a window first matches that line. The
  title changes with the project, so the line of the new project can move the window
  the first time. A window that changed its project and came back does not move again:
  its line has run for it (sway 1.12, `view_execute_criteria` in `sway/tree/view.c`).
- **Hyprland.** Its documentation calls `workspace` a static effect: it is evaluated
  once, when the window is opened, and never again, and `title` and `class` are then
  the first ones. A rule does not move a window that changed. For that the page names
  a listener, `hl.on("window.title", ...)`, that gives the window a command.

What to do: choose the other project with Shift+click, which gives a new window and
leaves this one alone. A window that stands in the wrong place you move yourself, or
you close it and open the address again: a new window is judged anew. On sway a
command acts now, on every window that matches, and can be put on a key:

```
swaymsg '[title="^shop: "] move container to workspace "shop"'
```

### Each project or group in the applications menu

[`kb-desktop-entry.sh`](../contrib/desktop/kb-desktop-entry.sh) prints a
`.desktop` file, the format that menus on Linux read:

```
sh kb-desktop-entry.sh shop > ~/.local/share/applications/kb-shop.desktop
sh kb-desktop-entry.sh --group Release > ~/.local/share/applications/kb-release.desktop
```

For a group the script asks kb for its id (`kb group --json`), so the entry keeps
working when you rename the group; make it again to change its label. A closed group
is not found.

Opened twice, it gives two windows.

### Notifications

1. In kb, turn on notifications and allow them in the browser.
2. A click should take you to the window. sway only colours the desktop until you
   add the last line of [`sway.conf`](../contrib/desktop/sway.conf). Omarchy does
   it already; for plain Hyprland see the end of
   [`hyprland.lua`](../contrib/desktop/hyprland.lua). Both apply to all programs.

It comes when you are in no kb window, also when your desktop does not tell the
browser that its windows are out of sight. With a window for each project it comes
once, from the window of the project it is about, so a click takes you to that one.
This needs kb over https or on the machine itself (`localhost`).

### After the machine was off

kb starts no browser and moves no window. These are settings of your own system.
**None of them was tried here**: they come from the documentation of the programs.

**Let the browser open its last windows.** Chrome and Chromium: Settings, "On
startup", "Continue where you left off". Firefox: Settings, "Open previous windows
and tabs".

**Start the browser when kb answers**, so the pages do not open on an error. For
example, a script that your desktop runs at login:

```sh
#!/bin/sh
# Waits up to two minutes for kb, then starts the browser.
for i in $(seq 60); do
  curl -sfo /dev/null http://localhost:4000/ && break
  sleep 2
done
exec xdg-open http://localhost:4000/terminals
```

**Put the windows in their places by title.** A window of one project or one group
has an address (`/w/p/<project>`, `/w/g/<group id>`) and a title that begins with
its name, then the count: `shop: (2) Fix the login`. Those come with the windows
per project; a kb without them titles every window alike. Then a rule on the title
does it: the `for_window` line of [`sway.conf`](../contrib/desktop/sway.conf), or
for Hyprland a rule on the class of a Chromium app window
([`hyprland.lua`](../contrib/desktop/hyprland.lua)), because Hyprland decides
before there is a title. On KDE Plasma a window rule can match the title; on GNOME
this needs an extension.

**A server that must always run** does not belong in a terminal. Give it a systemd
user unit with `Restart=on-failure`, or a compose service with
`restart: unless-stopped`. On a machine nobody logs in to, user units start at boot
only with `loginctl enable-linger`.

## Another desktop

You need three things: a way to run a command and show its line, a way to find a
window by its title, and a way to open an address. Start from
[`kb-next-sway.sh`](../contrib/desktop/kb-next-sway.sh); only its last line is about
sway.
