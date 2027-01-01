# The web UI

The daemon serves a single-page React app at its root (default
`http://127.0.0.1:4000`). It browses, searches, reads, and reviews the
artifacts the daemon has indexed, across one or more daemons. This is a
user guide; the routes behind it are in [`http-api.md`](http-api.md).
For the component/hook reference, see
[`web-internals.md`](web-internals.md).

## Layout & routes

| Route | View |
|---|---|
| `/` | Library — what you were reading, then your documents by folder; other views (Cards, Map, Timeline, Front page, Table, Canvas) are chosen with **View**; see below. |
| `/a/<kb>/<path>` | Detail — one artifact, rendered in a sandboxed iframe. The path is the source-relative path, so these are stable, shareable permalinks. |
| `/search` | Search: one field over documents, conversations, memories and boards. The corpus you are in answers first, the rest comes under it. A pasted link or id is offered to open. Cmd+K is the quick version. |
| `/memory` | Agent memory: first the one question that needs a person ("To check"), then the memories agents can recall, newest first and by project: "Every project" leads (shared memories: a session gets one when its tags fit the project or the question, or when it is pinned), each group shows three and "Show all", and `?group=<project>` (`*` = every project) is all of one. Everything one can do with a memory is behind the row's "…"; the order of the list and "How memory works" (the policy, and a preview of what an agent would get) are behind the page's own. |
| `/sessions` | Worklog — what was done in the last 7 days, or on one day, project by project (see [Worklog](#worklog)). |
| `/sessions/<sid>` | One session's page. With `#t-<id>` (the id of one turn) it opens the captured transcript at that turn; a session with no capture yet shows its page. A line that a search found leads here. What a helper of Claude Code said is in no transcript of its own: the page of its conversation shows it on top, **Said by helper X**, with the words marked and a little around it (`?agent=<id>#t-<id>`; on a phone the message alone, with a button for the rest). A helper of omp has a page of its own, and the strip above its transcript names the conversation it worked for. The arrow back leads to the results the line was found in, at the same place; without such results, to the Worklog. Under the title stands one filled button: **Open terminal** when the session runs in a terminal of kb, else **Go on**, which opens the launcher with the session (nothing starts until you confirm); a caller without terminals has no button, and a session that runs now outside kb, or as a helper inside a terminal, says so in words instead (**Go on here anyway** is then behind "..."). When the project has corpora of documents, the line of facts ends with a link **Documents of NAME**. All the rest is behind the "..." menu, on a phone the More sheet: Rename (a name of yours, up to 40 characters, that stays with the session also when its terminal is gone and wins over what the program calls it; **Use the automatic name** takes it back), Continue in omp or in Claude Code, Copy resume command (for Claude Code with the session's folder, so it works from anywhere), Copy session ID, Download to resume elsewhere, the related sessions and the transcript. **Documents** lists the corpus documents it wrote or edited, each a link. Below them, **Left in the folder** names the Markdown and HTML files the session made that are in no corpus: the newest three, the others behind "N more". **Keep in kb** stores a copy that you can read and search; the row then shows the copy, its date and that the file may have changed since, and **Keep again** replaces the copy (its Versions show what changed). A file that is gone, or that seems to hold a password or a key, is not kept and the row says so. A file the session only edited is not listed, nor one made by a shell command; omp does not record whether a write made a file or replaced it, so there a file it had not read before counts as made. Without terminals the list has no button. Files is the plain list of every path. **Similar sessions**, closed until you open it, lists up to five sessions that began with the same kind of question. |
| `/day` | Leads to the Worklog with one day shown (`/sessions?days=1`). |
| `/dispatch` | The Dispatch board (only when `[dispatch]` is on; linked from "..." on the Terminals page, from the Worklog for a caller without terminals, and from Ctrl+K): one row per act with who sent it (operator or claimed), the verb, the target, state and age, threads indented; a Needs-you section of CONSENT CARDS for acts waiting on the operator (DISP31): who (harness, session, claimed), what, to whom (a start shows the cwd basename), the full scrubbed text, the age and the time left of the five-minute window, and Approve / Edit / Deny (an INTERRUPT card, DISP33, carries one more plain, warning-styled line, "This will STOP what the target is doing right now (its current turn), then deliver the message. Anything unsaved in that turn is lost.": an interrupt is never free, so every one waits here, and the Approve tap is the only thing that ever sends the Esc); Approve RELEASES the act (it is delivered through the same path as a free act, re-checked at that moment), Edit rewrites the text first (the target's marker line then says `edited by operator`), one tap releases ONE message (there is no approve-all), an expired card is disabled, and an act whose raw text was lost in a daemon restart says so (`text-lost`) and can only be denied or approved with your own words; when kb hid a part of the text because it looks like a secret, the card says so and Approve (or Allow once, on a permission card) is off: approve your own words, answer in the terminal, or deny; a permission card also says when it cannot tell which file a call acts on, and shows invisible characters as `\u{202E}`; the header of the Terminals page says "N to decide", and so does the Worklog for a caller without terminals; it links to `/dispatch?pending=1`, which narrows the Acts list to the acts waiting for you; a global Pause toggle and per-session Hands-off toggles. `?view=columns` shows Waiting for you, Queued, Delivered, Done and Closed (the choice is remembered in this browser); `?act=d-N` scrolls to one act. Needs-you also holds permission cards ([the one card](#the-permission-card) with Allow once and Deny, and on this page also a message to the agent and Always allow this for…), one-tap answer cards for Claude questions and a keys fallback card. Standing rules (exact or prefix match, at most 24 hours) are listed with Create and Revoke. Approve, Deny, Pause, Hands-off and Stop chain ride the terminal-tier gate, so they need `[terminal]` on too; with it off the board is read-only. A stopped chain cancels only what was not yet delivered. Each chain has a summary row (who started it, children, open acts, depth) that holds Stop chain; its confirm dialog states how many undelivered acts stop and that running terminals are not killed. `?session=<sid>` or `?root=<act id>` narrows the Acts list to one session's chains or one chain, with a chip that clears it (Needs-you is never filtered). |
| `/guests` | The Guests board (only when `[guest]` is on; linked from Settings, under the daemon's numbers, from Ctrl+K and from the More sheet, and present nowhere else: with the tier off no page carries the link and no page but `/guests` asks for `/api/guest`; with it on, those doors and an `/inbox` section also read the overview for the count of drops that wait, and show a number only). A tier header with Pause all / Resume all and the notices the daemon raises; one card per key with four blocks, CAN REACH, DID, LEFT THIS MACHINE and ENDS, and a Pause or Resume button; a Calls and Decisions feed below, filterable by key, verb and refused, with consecutive reads of one document folded into one row. A key that may follow your sessions in progress says so, with the projects, under CAN REACH, and each session it read is a row that links to that session. A guest's search query is shown as quoted plain text with control and bidi characters made visible, never as Markdown or HTML. Pause is always available to the operator; Resume is disabled with its caption unless the browser session is admitted (`GET /api/identity` `guest.admitted`), and a refused resume is never retried. The overview refreshes on `guest.updated`, every 30 s (a key's last call is not an event), when the page is entered and when the window is focused again; if a refresh fails the board stays on screen with a line saying so and a retry. The cards keep the order they had when the page opened, so a button never moves under a tap, and a Resume that has just replaced a Pause is disabled for a second so a double tap cannot undo the stop. Numbers the daemon does not have (budgets not built, call log unreadable) read "not known", never 0. The feed is read on demand: only a gap in the event stream or a daemon restart re-reads it. **Drops (GSPA2):** a "Waiting for you (N)" block between the tier header and the key cards, absent when nothing is pending: the pending drops oldest first with the order fixed for the visit, each row the quoted title, the key's name and id, when and size; opening one expands it in place (one at a time, `?drop=<id>`) with who filed it, the verbatim source in a scrolling block (control and bidi characters made visible) or a Preview that shows links as text and address and images as text (a text over 64 KiB, over 2,000 lines or nested more than 200 deep on a line is not previewed and says to read the source; a Preview that cannot be drawn says so and leaves the rest of the page alone), and Promote and Reject side by side. Promote needs a corpus chosen (none is preselected), warns when the corpus is also open to reader links or guest keys, confirms with the title, corpus, folder and audience, and sends the hash of the text on screen; a 412 reloads and decides nothing. Reject takes an optional reason the agent can read and has no confirm. A "Decided" block under the activity feeds, collapsed, lists promoted, rejected (with Restore while the text is kept, 30 days) and withdrawn drops, paged by the server's cursor (when the newest pages hold only waiting drops it reads on by itself, up to five pages, then says how far it looked). A row says what the daemon says: a Restored drop is a normal Waiting row again, counted and openable. Promote and Restore are disabled when the session is not admitted; Reject is not. |
| `/terminals` | The Terminals hub (only for a caller the terminal tier admits; see [kb-term.md](kb-term.md#the-terminals-hub)). |
| `/terminals/_review` | To review: every terminal whose agent finished a turn since you last looked, one card each with its last answer and a field to reply (same callers as `/terminals`; see [kb-term.md](kb-term.md#to-review)). |
| `/terminals/_compare?t=<id>,<id>` | Compare answers: 2 to 6 terminals next to each other with their answers to the last question sent to several (same callers as `/terminals`; see [kb-term.md](kb-term.md#compare-answers)). |
| `/terminals/<id>` | One terminal's page: the terminals column (as wide as you make it: small, medium, large or between), the pane, the header with its switcher, and the seven-tab right rail (open, mini or hidden). With `?beside=<id>` a second terminal stands beside it on desktop (see [kb-term.md](kb-term.md#two-terminals-side-by-side)). `/term/<id>` and `/sessions?term=<id>` redirect here. |
| `/send-file` | Confirm page for files picked with the **Upload a file** entry (capture sheet or Terminals hub header): choose a terminal, upload, then paste the path (terminal-admitted callers only; SPA-only, no server route; see [kb-term.md](kb-term.md#files-and-keep-in-kb)). |
| `/replay/<kb>/<sid>` | Session replay — one captured session, scrubbed beat by beat (see below). |
| `/slates` | Boards — the board of every project, ranked by attention (see below). Sits under the Worklog door. |
| `/slates/<slug>` | One project's board. `?topic=` filters, `?history=1` opens the history drawer, `?post=<n>` opens at one post: it is brought into view and marked once (folded posts are unfolded first); a post the board does not draw (dropped, edited, closed, unknown) gets one card on top. The back arrow returns to the page that sent you, when it said so. |
| `/lists` | Reading lists. |
| `/lists/<kb>/<id>` | One reading list. |
| `/board/<kb>/<listId>` | A reading list laid out as a board. |
| `/notes` | Notes (Markdown artifacts). Sits under the Library door. An agent's answer becomes one with **Save to kb** in the Conversation view (see [kb-term.md](kb-term.md#the-conversation-view)). |
| `/review-notes` | Your private review notes (operator-only comments). **Private notes on documents**, at the end of the page Notes, leads here. |
| `/inbox` | The attention inbox: open comments across every kb, newest first. **Reply** opens the thread in place and sends an answer (or answers and resolves); an unsent answer is kept and is the same draft the reader shows. **Resolve** offers an undo. Comments that came since your last visit are marked "new". It lists the newest 50 and says so. |
| `/anchors` | Two tabs: **All** (pinned artifacts, the default) and **Stale** (`?filter=stale`, comments whose anchors broke on reindex). |
| `/stale-anchors` | Redirects to `/anchors?filter=stale`. |
| `/ambient` | The desk radiator: a glanceable, low-chrome daycard for a spare monitor. |
| `/settings` | Settings, grouped under This daemon, Pipeline and You. Tabs: Overview, Live, SLOs, Errors, Quarantine, Excluded, Shares, Config, Users, Admin, Pipeline, Traffic, Preferences, Census, and for admitted callers Terminal commands and Terminal; each is linked as `/settings#<id>`. |

Gallery state (view, kb, filters, sort, group, folder) lives in the URL,
so any view is a shareable/reloadable link.

Dispatch control surfaces (all absent, with no DOM node and no extra request,
when `[dispatch]` is off or the caller may not read it):

- **Control banner** — in a session's terminal view (verified binding only) and
  on its session page: one line per act addressed to that session that is queued,
  delivered or waiting for you (the daemon's own text, state and age; newest
  first, three at most, then `+N more` to `/dispatch?session=<sid>`). A
  permission request leaves as soon as its answer reached the session, a message
  a minute after it arrived. A hands-off
  session reads "Hands-off: agents cannot send to this session" with **Allow
  again**; otherwise a **Hands-off** button; a paused daemon reads "Dispatch is
  paused" with **Resume**. The buttons use the same operator routes as the board
  and read disabled with the board's read-only wording when the terminal tier is
  not admitted. The banner sits in normal flow above the pane, so on a phone it
  never covers the input bar or the choice bar.

## Chrome

The persistent chrome is ONE 44px bar, the **Spine** (`@kb/ui/Spine`, shared
with kb-code), plus a per-view control row. It replaced the old 52px header,
34px context line and 28px status bar (114px of chrome, now 44px).

- **Newer-version notice.** A tab left open across a deploy (a phone terminal
  page, an installed PWA, a tab restored from the back-forward cache) keeps
  running the old bundle. When the daemon that served the page reports a build
  stamp different from the bundle's own, a quiet "A newer version is deployed"
  strip offers **Reload** and **Dismiss** (dismissal lasts for that build only,
  per tab session). There is no polling and no extra stream: the page's own
  `/api/identity` is re-read after the daemon connection comes back, on a
  back-forward-cache restore, and when the tab becomes visible again (at most
  once a minute), and the notice shows only when two reads 2 s apart agree. It
  never shows when either stamp is missing or a dev build, never reloads by
  itself, and never takes focus. Reloading does not end open terminals; the
  runner holds them. On the terminal page it sits in the shell's strip under
  the header.
- **Snooze.** A waiting or blocked session can be snoozed from its Now-band row or its page for 15 minutes, 1 hour, until 08:00 tomorrow, or until it changes (7 days at most). It is kept in this browser, quiets the chip, badge, banner and toasts, never hides the session, and ends when the session's state or request changes.
- **Corpus menu.** The pill at the top left names the corpus in view. It opens a
  search field, **Recent** (the last five you opened), **Active** (a new document
  in the last 60 days, newest first) and one closed row **N more** for the quiet,
  empty and paused ones. With eight corpora or fewer everything is listed.
  Typing searches all of them, the closed ones too. When you come from a
  terminal, a session or a board, the corpora of its project stand on top, under
  **This project: NAME** ([which ones](configuration.md#projectsid)). They stay
  there until you open another project or load the page again. The menu lists places of
  documents: a corpus of memories or sessions is found by typing its name, and
  opens the Memory or the Sessions page. On those pages the pill says
  **Corpora**, and a pick opens that corpus in the Library. In Ctrl+K, two
  letters or more from the start of a name offer **Go to corpus NAME**, which
  opens the Library when the page in view shows no corpus. An
  address without a corpus (`/`) opens the last corpus you chose. The last
  corpora are kept in this browser.
- **Spine.** Left: the corpus menu (and the view toggle). Centre: the search
  button, which opens the Cmd+K palette (it is absent on `/search`, which has
  its own search box; Cmd+K still works there). Right: identity, the inbox, waiting,
  desk and capture chips, saved queries, the keyboard help, the theme control,
  Settings, and the **status indicator**. The indicator is a dot and a word
  (the word shows from 1280px wide); clicking it opens a popover with the daemon
  name, artifact and kb counts, requests per second, embedder state and warnings. It
  replaced the footer status bar. On desktop this is the one status home: the
  popover also carries the per-daemon rows (phase, open errors, in-flight work,
  open comments) and the fleet metrics (requests per second, total, storage
  queue depth, per-route p50/p95). When something is wrong the word says what:
  "2 errors", "1 warning", "limited search", or "3 problems" when there are
  several causes, which the tooltip and the popover list. Open errors link to
  Settings, Errors. On a phone the status row in the menu sheet opens the same detail.
- **Five doors, four without terminals.** The nav is labelled doors with
  `aria-current="page"`, in this order: **Terminals** (`/terminals`, only when
  the terminal tier admits you), **Worklog** (sessions, slates, replays),
  **Library** (`/`, the reader, lists, boards and notes), **Search** and
  **Memory**. The Terminals badge is the terminals that need you plus the
  sessions elsewhere that ask for something. That is the one number, so the
  header's waiting chip is only for a caller without terminals. A board
  (`/slates`) lights Terminals for such a caller. This browser remembers that it
  had the Terminals door and draws it at once the next time, so the others do not
  move when `/api/identity` answers. The Library's views are not doors; they are
  picked with the View control. On a phone the Spine's menu button opens a sheet
  with the same doors plus the filters.
- **Lists and Notes** have no door. The Library has one quiet link, **Lists and
  notes** (on a phone in the page's `...`), both pages say **Library** at the top
  as the way back, and a row of two tabs (Lists · Notes) joins them; `g l` and
  `g n` go there from anywhere.
  **Lists** first shows **Continue**: the next document of the list you looked at
  last in this browser, with the page's one filled button, **Continue reading**.
  Under it every list is one row (title, corpus, how far you are), pinned first,
  Archived closed; a row's `...` holds Pin and Archive; **New list** opens the
  form when asked. **One list** has Continue reading, **Add document** (the field
  opens when asked) and `...` (Pin, Archive, Open as board, Export as Markdown or
  JSON, Make an ebook, Share as zip, Clean up missing, Delete list); the next
  document is marked **Next**.
- **A corpus is a place of documents.** Memories and sessions have their own
  pages, so their corpora are not listed among the corpora: a page whose
  address names none opens the first corpus of documents, and Capture, a new
  list, a new note, saving an answer and promoting a memory offer only those.
  Where you save (Capture, an answer, a memory, a new reading list), the corpora
  of the project you came from are first, and a corpus that others can see is
  marked `(public)` or `(open outside)`. For a capture, an answer and a memory a
  line below the list says how. The corpus the list starts on does not change
  while it is open.
  With a memory or a session open, the doors lead back to the document corpus
  used last, and Memory always opens on every memory. Search finds all of them,
  each kind in a group of its own. The Memory page
  follows `?scope=`, `?project=`, `?kb=` and `?session=`, says in one line what
  it leaves out, and has "Show all" beside it. Settings list every corpus,
  grouped by what it holds. When memories are set aside, the line that counts
  the memories ends in "Set aside: N"; it opens `/memory?view=aside`, every one
  of them with why, his words and **Undo**. A line he pressed stays in its place
  and offers "Set aside again". In the other lists such a row starts with
  "set aside". Addresses that name a memory or sessions corpus
  (`/?kb=`, `/a/`, `/search?kb=`, `/memory?kb=`) open as before. How the daemon
  tells them apart: "What a corpus holds" in [configuration.md](configuration.md).
- **The Library.** `/` opens on your documents. First **Continue reading**: up to
  three documents you began and did not finish, the last opened first, from every
  corpus of documents (absent when there are none). Then one box per folder, the
  folder with the newest document first, each with its three newest documents and
  "All N in this folder". A folder that holds more than half of the documents is
  shown by its subfolders. When everything is in one place there is one list. A
  row is the title, where you are with it (`new`, `reading 40 %`, `read`, or
  nothing) and the day it changed; its `...` holds Download and Hide from kb.
  Above the documents: the name of the corpus and its count, the one filled
  button **Add** (a new note, or a file), the field **Search documents** (its
  answers are on the Search page, for this corpus), the folders, and two buttons,
  **Filter** and **View**. An order, a filter or an open folder turns the boxes
  into one list; the filters in force are named under the tools, each can be taken
  away, and **Clear filter** takes all of them. Beside them is the quiet link **Lists and notes**. The page's `...` holds Notes and,
  in a folder, This folder only, Rename folder, Download folder and Make an ebook.
  On this page the top bar has neither the search field nor the capture button.
  On a phone **Add** floats over the tab bar, **Filter** is an icon beside the
  title, and the views and the order are in the page's `...`.
- **Search.** One field, then the answers in groups with a fixed order: **In** the
  corpus you are in (the one the top bar names), **Conversations** (Claude Code and
  omp alike), **In other corpora**, **Memories** and **Boards**. The first group is there at
  once. The others are asked when you stop typing for a moment or press Enter, and
  come under it; a group is shown only when every group above it is complete, so
  what you read does not move. Meanwhile one line says "Looking in the other
  places". A group that is not here after 3 seconds becomes one line of a fixed
  height ("Other corpora: late.") and the groups under it are shown; when its answer
  comes the line stays, and **Show** puts its rows there. It is the same under All and under one kind.
  The chips **All**, **Documents**, **Conversations**, **Memories** and **Boards** choose the
  kind (`kind=` in the address); All shows three of each, with one press to the
  rest. A chip is there only when this kb has something of that kind. A corpus or a board that gives no answer, or not within 8 seconds, is named
  ("No answer from: ...") with **Try again**. What holds none of the words and is only near
  them stands at the end behind one closed line.
  - **To open something**, paste its link, its id, a file name or `board#7`. What it is
    stands on top ("Open: conversation ..."); arrow down and Enter open it. Enter in
    the field always searches. The beginning of a conversation's id is enough when it
    fits one; when it fits more the page asks for more signs.
  - **Documents.** A row opens at the heading its passage stands under ("in: ...").
    **Filter** is here only, and holds Folder, Tags, Read and Date, then More filters: the order (and its reverse), the
    way of searching (words and meaning, exact words only, meaning only), what a
    document contains, when you read it, a reading list, a session, exact values.
    With a folder, a list or a session in force only this corpus is asked. An address
    with a filter and no kind opens Documents.
  - **Conversations.** Each line says who said it (you, the agent, a tool, or a helper by its name)
    and opens the conversation at that message. **When** (`when=`) and **Project** (`project=`)
    narrow them. Where terminals are allowed a row has **Go on** (or **Open terminal**).
    Words looked for only here are not kept among your last searches. When no conversation has the
    words and not all that may have them were read, the page says so. A text of more than 500 characters is looked
    for in documents and memories only, and that is said too.
    When two projects have the name you chose, both are here and a line says so; in the list
    they are told apart by their ids.
  - **Memories.** A row names its project; one that was replaced leads to the memory
    that stands in its place. **When** (the day a memory was kept) and **Project** (kept in it or
    linked to it) narrow them.
  - **Boards.** Every post, the archives too. One that is on its board opens it there; one that was
    closed, dropped or archived unfolds in the list and says what became of it. **Board** (`board=`)
    keeps one, **When** the posts of a time.
  - **Nothing found** is one sentence, which leaves out what gave no answer, with at most
    one button: take off the choices or the filter, or search a word as your documents write it. kb never
    searches other words by itself.
  Without words the page offers your last five searches and the saved ones.
  `scope=all` in the address asks every corpus at once, with no first one. An old
  address with `category=memory-session` and words opens Conversations.
- **Front page.** `?view=press` (View, More views) draws the same documents as a
  newspaper: a masthead (the kb name or "All corpora", the date, an edition line),
  a lead story whose dateline says why it surfaces, two to four features (what
  changed since your last visit, otherwise the top-ranked), "On this day" briefs,
  and a quiet "Continuing coverage" column (inbox, desk, slate NOW lines, the
  session worklog, reading queue). It follows the filters in force. Counts it
  cannot state honestly are left out rather than guessed ("no earlier visit on
  record here" on a first visit). On a return visit a "Since you left" strip tops
  the column: per project, what sessions ran, what they committed and what was
  posted on its slate since the watermark (`GET /api/changes`), with a link to
  Ambient for the corpus side; it has no dismiss control and is absent on a first
  visit, an empty window or a failed fetch.
- **Cards.** `?view=grid`: a serif title, a two-line excerpt, at most
  two tags, one meta line and a 2px reading-progress bar. Excerpts skip
  skip-links, navigation and page headers; artifacts indexed before v0.50 keep
  the old excerpt until `kb reindex`.
- **Table.** `?view=list` is the dense view: a sticky header with sortable
  columns and 32px rows. Ten columns exist (Title, Folder, Category, Words,
  Links, Refs, Kept, Capabilities, Read, Age); Title, Folder, Words, Read and
  Age show by default. The **Columns** chooser in the header row toggles the
  rest (Title is locked) and persists per kb. Clicking Title, Words or Age
  sorts; the other headers are plain labels because the sort grammar has no such
  key.
- **Reader context bar.** Four visible actions (annotate while a review is
  active, add to list, share, **More**) beside the title of the document (its
  file name is the tooltip). More starts with **Next in this folder** (`]`) and
  **Previous in this folder** (`[`), then holds Reading mode (`r`), Anchor
  (`a`), Copy link, Open beside or Close this pane (`w v` / `w q`), Folio
  reading, Full screen (`o`), Open bare (`b`), Download and Exclude from index. See the panel below.
- **The panel beside a document.** Six tabs; the open one says its name. **About**:
  the title, what the document is about, where it is filed and when it changed,
  **which session wrote it** (a link to its page, or "No session known"); how far
  you are, where you stopped (press it to go there) and **Mark as read / unread**
  (`x`); the tags, with **Edit tags** for them and the category; and Details with
  the rest. **Comments**, the only tab with a number: the open ones. **Links**: the
  documents it links to and those that link here, the code it cites, the memories
  taken from it or related to it. **Folder**: the files around it, to walk through
  while the document stays open, and Move or rename. **Sessions**: who worked on it,
  what happened to it, and the request it came from. **Versions**: what changed.
  A dot on About means that a tag was not saved, one on Links that cited code has
  moved. The arrow keys go from tab to tab. Drag the panel's
  left edge, or use the arrow keys on it, to change its width; double click for
  the usual one. The arrow at the end of the tabs shrinks it to a strip of icons;
  in a window up to 1100 px wide it starts that way. On a phone it is a sheet over
  the lower half of the page, closed by the bar at its top, a tap beside it or
  Back; About begins with your reading and the contents.
- **Topics index.** With room beside the page it stands in its own gutter (`g t`
  shrinks it to a thin rail). Without room it is the thin rail; opened there it
  lies over the page until you jump, press Escape or press outside. A page with
  fewer than two headings has none. Block highlights are clipped to
  their scroll container: a table taller than its `overflow: auto` wrapper no
  longer paints a band over the next heading.
- **Memory, Worklog, Search, Settings.** Memory rows lead with the memory (a
  two-line title, a gloss, one meta line); their actions appear on hover or
  focus, and the decay policy and half-life are said once in the page header.
  The Health column appears only once some memory
  has been recalled. The list holds every memory agents can get, 50 at a time:
  more load as you near the end, or with the button there. The order is yours
  (strongest, newest, last recalled, least recalled or unverified first), and a
  memory you open brings you back to its row. The filter searches all memories,
  not only the loaded ones, and answers with the 50 best. Each number says what
  it counts: the total, this list, or the rows loaded so far. The tools under
  the list are one press away in the statistics column (on a phone, in the bar);
  after that jump the list waits for its button before it loads more. The
  Worklog has its own section below. A session's page says in one sentence how
  the checks after its last edit ended ("cargo test passed after the last edit",
  words only) and lists them. Where other sessions belong with it, the block
  **Ways** names them (see [the ways of a conversation](#the-ways-of-a-conversation)).
  Lists, Notes and
  Settings share one centred page frame.
- **On a phone.** A bottom tab bar offers Terminals (when the terminal tier admits you),
  Worklog, Library, Inbox and More; it is hidden in the reader. More opens the
  menu sheet, which holds Memory and Search too; Search and Capture are icons in the Spine (on the Library, Add takes the place of Capture). The Front page is one column with the lead title at the
  title size and the coverage below it; ViewBars take at most two rows with 44px
  controls. On any touch device (`pointer: coarse`, whatever the width) cards and
  Table rows carry no action buttons; Download and Exclude live in the reader's
  More menu, one tap deeper. On Chrome for Android 126+, system Back or
  swipe-back closes an open sheet or drawer first; Safari and iOS keep the
  close button, scrim and Esc.
  At 860px and narrower the reader strip is one row: back, title, full screen,
  comments, reader tools and More. The breadcrumb is not shown, and the
  position is a caption on More's Previous and Next rows.
- **Keys teach themselves.** After a chord prefix (`g`, `w`, marks, registers) a
  which-key overlay lists the possible next keys 400ms later. Other keys it names include `f` / `F` (hint mode), `u` (back up the reading flow), `y p` (copy provenance) and the `g` chords `g`, `a`, `m`, `l`, `n`, `s`, `b`, `h`, `,` and `t`. `?` opens the
  keyboard help sheet, generated from the same key registry that binds the keys.
  Settings > Preferences "Single-key shortcuts" (on by default, kept in this
  browser, applied at once in every open tab) turns off every shortcut that is,
  or starts with, a plain letter or symbol, `[` `]` `n` `N` in the terminals
  included; shortcuts with Ctrl, Alt or Cmd, Escape, Enter, Tab, the arrows, and
  the keys a focused list, menu or field handles itself still work. The help
  sheet then says so, and still opens from the header's keyboard button and the
  command palette.
- **Attention.** The tab title shows `(n) ` for the n sessions blocked on you, and
  the installed app's badge follows where supported (same live-status query as
  the waiting chip). With kb closed, a device can get a message instead: see
  [Push messages](kb-term.md#push-messages).
- **What runs now is on the Terminals page**, the sessions outside kb included (see
  [kb-term.md](kb-term.md#the-terminals-hub)). A caller without terminals has the same list open at the top of the
  Worklog, under "Running now".
- **Themes.** The theme family comes from the shared kbc-theme/1 generator: the
  default **kb-classic**, 13 families of kb's own and 77 taken from
  [omp](https://github.com/can1357/oh-my-pi) by way of
  [Tern](https://github.com/stencil-hq/tern) (118 looks in all). The picker shows
  the theme you have and the last ones you chose, then the themes for the light or
  dark page you are on, then those that have only the other look; a field finds one
  by name. The arrows try a theme live, Enter keeps it, Escape goes back. A theme
  with one look says so: choosing it turns the page to that look, and when the page
  is of the other kind kb-classic is shown (in kb-code its own palette). The choice
  is stored in this browser and, when you change it, also sent to the daemon so
  kb-code can follow it. The colours of an omp theme are loaded when it is chosen
  and kept in this browser, so the next start has them at once, offline too. A
  stored accent colour from earlier versions is ignored.

### Bundle & code-splitting

Each route view is `React.lazy`-loaded (one chunk per route, fetched on
first navigation behind a single `<Suspense>` at the route boundary), and
the atlas canvas is lazy even within the gallery. The persistent chrome
(Spine, rails, command palette, the SSE SharedWorker wiring)
stays eager so the initial paint and the realtime stream never flash. Vite
also vendor-splits `node_modules` into long-cache chunks (`codemirror`,
`markdown`, `react-vendor`, `tanstack`, `xterm`) via `codeSplitting` groups in
`web/vite.config.ts`. `react-vendor` has the highest priority, because a group also
takes what its modules import: with `markdown` first, React sat in the Markdown
chunk and every page loaded that. `npm run build` fails when mermaid, KaTeX,
Markdown or xterm is in the shell's static files. The upshot: the initial entry chunk is ~85 KB
(was ~1.3 MB) and the heavy editors/renderer (CodeMirror, react-markdown)
load only on the detail/notes routes that use them.

There is a **second Vite entry**, `web/sketch.html` → `dist/sketch.html`
(`build.rollupOptions.input.sketch`). It is the slate board's drawing
frame: it is loaded ONLY by URL, into an `<iframe sandbox="allow-scripts">`,
and it is the one entry that reaches mermaid (on demand, once per page). Because
mermaid is reachable only from `src/sketch/` and never imported by the SPA, it (~3 MB
unminified across its lazy per-diagram chunks) stays entirely out of the
`main` graph — verify with `grep -o 'href="/assets/[^"]*"' dist/index.html`,
which lists only `preload-helper`, `react-vendor`, `tanstack` and the CSS.
Mermaid is deliberately given **no** `manualChunks` bucket: naming one makes
Rollup hoist Vite's shared `__vite__preload` helper into it, at which point
every route chunk carries a hard `import "./mermaid-*.js"` and the shell
pays for a renderer it never calls.

## Gallery

Seven views, chosen with the **View** button (`?view=`; the `g` chords also jump to some of them). The first three are
on the panel, the others under **More views**:

- **List** (no `?view=`): the documents by folder, described under Chrome.
- **Cards** (`grid`) and **Table** (`list`): virtualized so large corpora stay
  smooth. Cards show title, excerpt, tags, age and a reading-progress
  bar; the Table is sortable by its headings.
- **Front page** (`press`): the newspaper, see Chrome.
- **Map** (`atlas`): the 2-D semantic map (see below).
- **Timeline** (`history`): the activity timeline (see below).
- **Canvas** (`canvas`): the reflection canvas (see below).

**Filter** opens the filters (a panel on the computer, a sheet on a phone); it says how many are in force, and it stays
open while you choose:

- **Folder**: the folder tree; a folder also holds the documents of its
  subfolders. The path of the open folder stands above the list.
- **Tags**: any of the chosen ones. Counts come from `/api/kb/{kb}/tags`.
- **Read**: all / not opened / reading / read / **changed since you read it**
  (`?read=changed`): documents you opened and that
  were modified after your newest visit. Library only. Every
  Reading token, the reading badges, search's read filter and the desk's
  never-opened / changed-since-read state count your own visits only, here or
  through a [reader link](configuration.md#reader) that reads as you:
  an agent `kb cat`/`get`/`read` leaves an artifact never opened. The same
  index-snapshot caveats as the reader's since-visit banner apply.
- **Date**: the last 7 days, the last 30, any time.
- **More filters**: category, what a document contains (drawings, code, things to
  click, a long text), index pages only; and the ways to the drafts and to the
  memories of this corpus.

**View** also holds the order (newest first, title, longest first; an address can
also ask for `sort=indexed` or `sort=created`), **Reverse order**, **By folder** for the cards and
the table, and **Compact rows**, which is the density of the preferences.

- **Search** — open the command palette (the magnifying glass or
  ⌘K/Ctrl-K). Pick a mode: **hybrid** (BM25 + vector, the default),
  **keyword** (BM25 only), or **semantic** (vector only). Hybrid and
  semantic need an `embedding_model` configured on that kb.

### Reflection canvas (`?view=canvas`)

A companion to the History view: four synchronized UTC-day tracks —
creation, reading, sessions, comments — sharing one draggable brush, so
you can see a burst of activity across all four facets at a glance
instead of one timeline at a time. Reached via `?view=canvas` directly,
or the "the same days as four density tracks →" crosslink on the Timeline
view, or Canvas under View, More views. Drag (or use the keyboard —
each end of the brush is a `role="slider"` handle, arrows/PageUp/
PageDown/Home/End) to select a range, then pivot into a normal gallery
list scoped to exactly what's brushed. The brush itself never refetches;
only activating the pivot re-asks the server, and a full-window pivot is
usually a cache hit. Big or mixed-lane brushes degrade honestly (fall
back to a `from`/`to` window, or say the pivot's unavailable) rather than
silently truncating — see invariant #35.

### Map-home shell (`?shell=map`)

An alternative gallery home that makes the atlas the primary navigation
surface instead of the grid: the map fills the view, with one side panel
beside it. The panel shows the details of the clicked dot at the top (the
same as in the Atlas view, without the shrink button) and, below, the
**Chosen documents**: the lasso's set as cards, with a pivot into a normal
gallery list via the same `ids=` filter atom the atlas lasso already
uses. With nothing chosen it says how to choose and links to the list.
**This is opt-in and OFF by default** — reachable only via an
explicit `?shell=map` URL or the Settings → Preferences "home" toggle.
It is deliberately not promoted anywhere else in the nav: it's an
evidence-gated experiment (a local usage census decides whether it's
ever promoted to default), and giving it a prominent entry point would
manufacture the very evidence that census exists to measure. Desktop
only — on mobile it degrades to the ordinary gallery.

## Detail view

The artifact renders inside a cross-origin sandboxed iframe served from
`<id>.artifacts.<suffix>` (so artifact scripts can't touch the parent
SPA). The reader's context bar (four actions plus More, see Chrome) and
the following features apply:

- **Sibling navigation** — prev/next within the artifact's folder.
- **Reading progress** — your scroll position is persisted per visit (a
  30-minute window) and resumes when you reopen. After that a document opens at
  the section you stopped in, on this or any other device, and says so
  ("Continued at …", with "From the start"). A link to a section always wins,
  and a document you have read to its end opens at the start. The percentage is
  the furthest point you reached, counted in words, over all visits: opening a
  document again never lowers it. Scrolling to the end makes it 100%; a document
  that fits on one screen counts as read only after half its reading time, at
  most 20 seconds.
- **Mark as read / unread** — in the About tab of the panel beside it, or `x`, with Undo.
  A mark decides the state in every list until you clear it. Marked unread, a
  document starts over; reading on clears that mark.
- **Since your last visit** — a one-line banner above the artifact when
  it changed after your last visit ("Changed since your last visit, Oct
  12 · 2 sections: Risks, Appendix · View changes"). Section chips jump
  to the heading; View changes opens the versions dock with the version
  you last saw preselected. Agent reads (`kb cat`/`get`/`read`) are not
  visits, and a browser open right after `kb read` is its own visit.
  Caveats, stated plainly: a deployment without `.git` keeps index
  snapshots (25 per artifact), so a visit older than the oldest kept
  snapshot says "the version you saw is no longer kept"; several edits
  between visits show as one cumulative diff; edits made during your
  last visit show next time; in git mode, uncommitted edits made before
  your visit can appear. Dismiss is per tab and returns when the file
  changes again. Hidden while reading an `?at=` version.
- **Multi-page artifacts** — relative sibling links navigate in place;
  the active page is reflected in the URL (`?p=`).
- **Annotate mode** — the pen icon toggles the comments layer on/off.
- **Citation doors** — a cited code path (`<code>crates/x/y.rs:120</code>`) is a link into kb-code at that ref (new tab); dashed = kb's unverified hint, solid/dotted once a checkout is chosen and kb-code has checked it. Only when the kb has a `code_url`.
- **Reading mode** — `r` (or More > Reading mode) re-typesets the artifact in kb's reading style: a serif, narrow column in light or dark. Settings > Preferences can make it the default per corpus. Pages that are mostly media, or that carry `<meta name="kb-reading" content="off">`, are left as authored; styleless pages (memories) are served in the same voice by the daemon and `r` turns it off. See [authoring-artifacts.md](authoring-artifacts.md#opting-out-of-reading-mode-kb-reading).
- **Time machine** (`?at=<unix>`) — the reader opens one artifact as it stood at an instant: the nearest earlier version (git, index snapshot or working tree, the same façade as the versions panel), captioned, with a then | now split and an "Open as of..." date control in the versions panel. A historical view is not a read (no history row, no progress). Sub-pages and sibling assets are not time-travelled, and native notes do not support it. A corpus with no `.git` (for instance a bind-mount without it) offers only index-snapshot and working-tree versions.
- **Code chip** — the reader names where the nearest cited code lives and opens it in kb-code; it says plainly when kb has only read the citation and not checked it. The verified state needs the kb origin in kb-code's `[doclens] origins`.

### Reviewing (comments)

With annotate mode on, select text (or a heading/section) and add a
comment. A right-side panel lists the artifact's comments, their
anchors, status, and threaded replies, and refreshes live as comments
change. You can reply, resolve/reopen, and export the review (Claude
prompt / JSON / Markdown).

This is the human end of the realtime loop in
[`comment-workflow.md`](comment-workflow.md): comments you add here fire
an SSE event that `kb comments watch` picks up, and when Claude replies
or resolves, this panel updates without a refresh.

### Two-pane reader (`?pane2=`) and provenance registers

`w v` splits the reader, opening the next sibling artifact beside the
current one (`w q` closes it, `w h`/`w l` move focus between panes, `w o`
closes the second pane and refocuses the first — desktop only, reader
scope). The split location lives entirely in the URL (`?pane2=`, on the
primary artifact's own permalink), so it's shareable and survives
back/forward like everything else in the reader; only an artifact can
occupy the second pane, not a search/gallery/list view. Each pane keeps
its own ContextBar (per-artifact chrome — anchor, add-to-list, share,
comments), but there is still exactly one side panel for the whole
reader, keyed to whichever pane has focus.

Separately, **provenance registers** (`"` then a–z to store, `'` then
a–z to paste) are 26 letter-keyed slots — browser-local, never sent to
the server — each holding a reference to an artifact position, a text
selection, a session, or a commit. Pasting copies a citation (title +
permalink, or the richer selection-quote form) to the clipboard; a
register can also be added straight to a reading list from the `?` help
sheet's "Your registers" panel. Registers are the generalization of the
older marks feature (`m`/`` ` ``, which is now just the artifact-position
case of the same store) — one 26-slot store, not two.

## Atlas

A 2-D projection (UMAP, or PCA per `[kb.<name>.atlas]`) of the corpus's
embeddings, colored by k-means cluster. Wheel to zoom, drag to pan; the
legend shows the cluster count. Trigger a fresh layout with **Recompute**
(full PCA/UMAP + k-means) or, to retune only the cluster count cheaply,
**Recluster** (k-means on the existing coordinates). Both run async and
stream progress over SSE. Configure the default cluster count / layout
per kb in [`configuration.md`](configuration.md). Everything below reads
the same map, whether you're looking at it in the Gallery's **Atlas**
view or in the map-home shell above.

A click on a dot shows that document's details in a panel beside the map,
in the look of the terminals' side panel: the title, **Open** (the main
button), **Open in a new tab**, **Anchor**, **Clear selection** and
**Shrink panel**; then the summary, **Tags**, **Similar documents** (in the
daemon's order, the similarity number in each card's tooltip, and how many
of them are drawn far away on the map), **Your place on the map** (with My
field on), **Sessions** (with the sessions overlay on) and a closed
**Details**. Shrunk, it is a narrow strip with one Expand button, and the
choice is remembered. On a phone the details come up as a bottom sheet over
the map, closed with Clear selection, a tap outside or Back.

**Time-lapse** turns Atlas history into a scrubber. Every recompute/
recluster records a frame (the daemon prunes to the newest 24), and
turning time-lapse on adds a play/scrub control that steps through them
— slow enough to read a handful of frames without touching the scrubber,
capped so a full 24-frame history doesn't outlast a short visit. Frame
coordinates arrive already Procrustes-aligned into the newest frame's
space, so a frame's clusters can be remapped onto today's cluster
colors/labels even though cluster *numbers* aren't stable across
recomputes; artifacts the frame remembers that have since been deleted
are dropped from the draw (and the scrubber says how many). It stops at
the last frame rather than looping, and switching kb always rewinds and
stops — a player carried across a kb switch would be scrubbing someone
else's history. The onion skin (below) is hidden while a past frame is
up, since comparing your field against a past machine layout would be
comparing two different maps.

**My field** onion-skins *your* map over the machine's. Turn it on and the
atlas draws a ghost dot for every artifact you have placed by hand, with a
leader line to where the model put it — the line is the disagreement.
**Place** mode lets you drag a dot to where you think it belongs; that
writes only a JSON Canvas sidecar (`<corpus>/atlas/operator.canvas` — the
same format boards use, editable in Obsidian), never the machine layout,
which stays read-only. `type: "group"` nodes in that file are named
islands and their labels are shown verbatim; kb never invents one.
**Disagreement heat** recolours the dots by displacement. The two fields
are brought into one frame by a Procrustes fit computed on the daemon
(rotation · uniform scale · offset removed), so the numbers here and in
`kb atlas field diff` are the same relative disagreement.

**Loci walk** turns any reading list into a path across the map: each stop
flies the camera to that artifact's dot, and *read here* hands off to the
reader with `?list=&entry=` intact so the queue bar takes over. A tour is
not a new object — it *is* the list — and nothing about the walk is
recorded: no progress, no completion, no streak. The derived read state
you already have is the only progress signal shown. Entries that are
tombstoned or absent from the drawn layout are skipped, exactly as the
queue bar skips them, and the bar says how many.

## History timeline

A newest-first log of your session activity — artifacts opened (with
reading progress), searches run, and comments authored. Filter by kind
(open / search / comment). Rows deep-link back to the artifact (and, for
comment rows, scroll to the comment).

## Session replay

Reached from a "replay" link on a session's row (the sessions view, and
the Sessions tab of a document, for a session that touched it).
`/replay/<kb>/<sid>` puts the session's transcript and the artifact it
touched under one playhead:
a left rail lists the session's narrative beats in order (grouped into
prompt-rooted segments), and the right stage shows whatever artifact was
in play at the current beat, scrolled to the section that beat's line
range fell under (a "detected" best-effort — highlight granularity is
section-level, never byte-exact).

The scrubber is index-space, not time-space — one stop per beat, with
each stop's elapsed gap printed, since a real session is a few dense
minutes buried in hours of idle time and a literal timeline would crush
every interesting beat into a few pixels. There is deliberately no
play/pause or autoplay — you scrub by hand (`←`/`→`, `j`/`k`, `[`/`]` to
jump segment, `Home`/`End`). Scrubbing through a replay is explicitly
**not** a read: it doesn't record reading progress or history rows for
the artifacts it passes through, so browsing a 200-beat session never
pollutes what you've actually opened.

## Worklog

`/sessions` is the page of past work: what was done in the last 7 days, one
group for each project, the one with the latest work first. **Day** and
**7 days** choose how many days are shown, the arrows (or `[` and `]`) go to the
days before and after, and there is nothing after today.

Beside a project's name stand its sums: conversations, commits, documents. Each
conversation is one row of three lines: its name, the last thing the agent said,
and when it ran, in what, with how many commits and failed checks. The row opens
the session's page; the button beside it goes on with the session in a terminal,
or says where it runs already. **Rename** behind "..." gives it a name of yours,
which stays with it. `j` and `k`, or the arrows, move between the rows.
A session that was saved in parts is one conversation. One that ran in a working
copy of the repository (a git worktree) stands under the repository; the name of
its folder is beside the title where two rows have one name.

Three lines under the rows stay closed until you open them:

- **What was written down**: how many memories and documents, with the newest five
  as links.
- **The commits**, by title, when one day is shown. kb does not know when a commit
  was made: it stands under the conversation that recorded it.
- **Short runs**: sessions with one request only, often started by another agent.
  Their commits are in the sum of the project.

The ways of one conversation are one row, "Reader fonts, 2 ways", closed until you
press it, at the place of the most recent one; the same under a named group. A side
question and a way in which nothing was said yet are no rows; their time and their
commits are in the sums.

With one day shown, a caller the terminal tier admits also sees what each project
used of the plan. What is cut is counted ("8 more conversations"), and what kb
could not read is named above the list. Nothing is scored, and no text is written
by a model: everything is counted or quoted.

**Search past conversations** searches what was said in all of them, not only in
these days. For a caller with terminals it is the same search as on the Terminals
page; for any other it searches the saved sessions. A session is also found by the
name you gave it, and then says so. The words are never put in the
address; `?q=` in a link fills the field in and asks.

What runs now is not on this page: one line, "2 running now, 1 needs you", leads to
the Terminals page while something runs. A caller without terminals has the list
itself here, with the links to the boards and to Dispatch.

**Copy as text** in "..." puts what is shown on the clipboard as Markdown, with the
checks and the hours. `kb changes --day` prints one day in a terminal.

**A group found again.** While there is a [named group](kb-term.md#named-groups),
one control, **Group: all**, stands before the projects: the open groups, then the
closed ones (on a phone they are a sheet). Choosing one shows all its saved
conversations, of any day, the last started first, in the place of the days (`?group=<id>`); **Show older** brings more. A
closed group has **Open again**, for a caller with terminals. A session's page
names its group beside the project, as the way to that list, and has **Move to
group…** in "..." (not on a subagent's page: it stands where its main session
does). Groups live on the daemon that has the terminals: with
`KB_TERM_DAEMON_URL` naming another one, only that daemon's Worklog shows them.

Addresses: `?d=YYYY-MM-DD` is the last day shown, a day of the browser's own time
zone (without it, today), `&days=1` one day, `&project=` one project, by its id or
its name, `&group=` one named group, by its id. The pages that were here before lead to where their content is:
`/day` to one day, `?focus=<sid>` to the session's page, `?folder=` to the project
called like the folder, `?term=<id>` to the terminal. The views of the old list
(threads, projects, work) and its funnel have no page now; the daemon still
answers them (`GET /api/sessions/threads`, `/projects`, `/work`, `/funnel`), and
`kb sessions` has verbs for the threads, the ledger and the funnel.


## The ways of a conversation

A conversation can go on in more than one session: another way of it from an earlier
message, a step back, a handover to the other tool, a next part. kb says so with the
same words everywhere, for Claude Code and for omp:

- **Terminals.** A row that came from another session has a second line, `Another way,
  from message 12 of "Reader fonts"`, which leads to that one: to its terminal while it
  runs in one, else to its page. The first way says `2 ways` beside its name. The line
  comes with the row, so no row moves.
- **The conversation.** Where the two part stands one line with **Open**: `Another way
  starts here: "..."` in the earlier one, `Up to here it is the same as "..."` in the new
  one. Several from one place are one line, `3 other ways start here`, with **Show**. After
  you went back, the earlier way ends with `The terminal went on from before message 12.`
  and the terminal says `This terminal went back to before message 12.` with **Earlier way**.
  When you wrote on in the earlier way later, the line stands where the two part instead.
- **A session's page.** The block **Ways** (on a phone also in **More**) says who made this
  one and when, names the others (five, then `and N more`), what this one shares with
  another, and which files were changed in both. Changes made by commands are not counted.
- **Worklog** has [one row](#worklog) for all of them, and **both searches** one result, with one line
  for each other way and its own hit.
- **The terminal.** When the tool itself went to another way by its own command, one line
  says so until you close it: `This is now another way. The first one is here.`
- **From here.** In a terminal of kb each of your messages has the button **From here**:
  another way from that message, or back to it. See [kb-term.md](kb-term.md#from-here-on-the-screen).

What kb does not know it says: `point not known` (then there is no line in the
conversation), `not saved yet` (**Open** goes to the terminal), `The other way is no longer
saved` (and there is no link). A way that kb only found is never told as yours. Links are
shown and never change an order.

## Boards

The pages say **Board** and nothing else: the menu, the titles, the session page and
the panel beside a terminal. The addresses (`/slates`), the command (`kb slate`)
and what agents read keep the older word, **slate**, and Ctrl+K finds the page by
both (`web/src/lib/boardWords.ts` rewords what the daemon says about a board).

A **slate** is one project's coordination surface: an append-only ledger of
short posts that every agent reads as a text digest (`kb slate open`) and
that this view renders as a board. The board is a *second presenter over the
same projection* — it adds every visual device the injected digest refuses
(icons, colour, two card sizes, a quieter ink with age, columns, swimlanes, drawings)
and **not one fact the CLI cannot print**.

`/slates` lists every board ranked by **attention** — unacknowledged hands +
open asks + contested takes + stale takes — then by recency, with closed
boards last. That same sum is the badge on the Boards nav row (hidden at
zero). A row says it as "3 waiting", or as "2 questions for you" when
questions to you are all that waits. `g b` opens the list. Each row also carries a quiet **`served N`**
count (v0.42, D27): how many sessions have reported a cursor on that slate.
It is attribution, never a read receipt, and it is never a rank term.

`/slates/<slug>` is the board:

- A full-width **NOW band** (`role="status"`) on top: the project's name and a
  link back to all boards, one row per topic with its now line, then the WARN
  rows. A warn never ages out. The band stays in view while you scroll, unless
  it has more than four rows: then it scrolls away with the rest.
- Five columns below it — **HANDS · ASKS · TAKES · FOUND + IDEA · TRIED** —
  each a `role="region"` with its name. An empty column takes no room; one line
  names the empty ones. Old posts are left out and counted below the columns
  ("7 older status lines, 1 older ask folded"), with a button that shows them;
  [slate.md](slate.md) says when a post folds. A **swimlane** toggle turns them into
  a grid with one row per topic plus a general lane (`—`), and keeps all five.
- Inside a column: **pinned first, then marks descending, then newest** — the
  same order the digest uses, so the two never disagree.
- **Cards** carry the kind's icon *and* its word (nothing is conveyed by
  icon or colour alone), the line, the author chip (`[you]` · `codex/8f2a` ·
  `job:01M11…`), age, a liveness badge on takes (live · stale? · expired), a
  `contested` badge, a mark ring with its count (who marked, on hover),
  `(was #n)` linking to the superseded ancestor in the history drawer, refs as
  chips (`path:` → kb-code when the kb has a `code_url`, `kb:` → the artifact,
  `post:#n` scrolls and flashes, `session:` → `/sessions`), and a body toggle.
  Card size comes from the projection's `tier` (whole → large, folded →
  compact). Age is a step in ink (under 8 h, under 2 d, older), never opacity,
  so an old post keeps readable contrast.
- **`mentioned by`** on an unaccepted hand names the other session whose later
  post refers to it. It is not an acceptance: `UNACKNOWLEDGED` stays.
- **`seen by N`** (v0.42, D27) rides whole-tier **NOW · HAND · ASK**
  cards (WARN is left out on purpose) — in the NOW band and in the columns, from one helper, so the two can
  never disagree — and hovers as *served to codex/8f2a, claude/4b7e*. The
  daemon derives it from the cursors sessions **report** (`POST
  /api/slates/{slug}/cursor`); a read never writes one, the author is
  excluded, and the chip is hidden at zero rather than flashing `seen by 0`.
- **Groundedness captions** (v0.42, D29; SL7f amendment) on `found` and
  `tried` cards: when the active kb (`?kb=`, else the first document corpus — the
  SPA's usual active-kb rule) has a `code_url`, each `path:` chip is
  captioned `grounded` / `ungrounded` / `unknown` from kb-code's
  `GET /api/doc-lens/path` (`path_state` + `line_state`: a bare present path
  → grounded; a present path with a cited line → `confirmed` grounded,
  `drifted` ungrounded (the cited line NUMBER is stale — kb-code found the
  content only elsewhere in the file, so the citation as written is no
  longer accurate), `absent` ungrounded; an absent path → ungrounded;
  everything else — ambiguous, external, `unverifiable`, a line asked about
  with no verdict at all, or a kb-code that did not answer — → unknown).
  Every call sends `?repo=<slug>` (a slate slug IS the kb-code repo name by
  design — the only way a multi-repo kb-code can answer at all; a
  `repo_required` 400 anyway captions `unknown` and is never retried without
  `repo`) and, for a ref citing a line, `?context=<the post's own line
  text>` — the only way `confirmed`/`drifted` are reachable rather than the
  honest `unverifiable` default. Computed per render behind a 30 s
  `staleTime` (the same no-SSE-tie exception the doc-lens reads document),
  never persisted, never a score, never in the digest, and never sent to the
  kb daemon. **No `code_url` ⇒ nothing is fetched and no caption renders** —
  an absent kb-code is not an ungrounded ref.
- **Actions**: mark, drop, edit (opens the composer prefilled and submits as a
  supersede), pin/unpin (shown when your identity is the operator), done,
  answer, take. Dropping or editing a live *other* session's coordination post
  asks first, and a daemon refusal (`slate-live-author`) re-asks and resends
  with `anyway`; a `slate-taken` conflict toasts with a **post anyway** action.
  There is no in-place rewrite anywhere — every one of these is an append.
- The **composer** (`post` on the NOW band, or `c`) takes a kind (default
  `found`), a 200-character line with a counter, a topic, refs, a subject for
  take/hand, a failed reason for tried, and a Markdown body. Text that was not
  posted is kept in this browser, one draft per board and per post it answers
  or rewrites: closing the form, a reload or a refusal does not lose it, and
  **Start over** drops it. A
  ` ```mermaid ` fence in a body renders as a **drawing** inside
  `<iframe sandbox="allow-scripts">` — no `allow-same-origin`, so the frame has
  an opaque origin (no cookies, no storage, no parent DOM) and the SPA
  document gains no raw-HTML sink.
- The **history drawer** (`h`, or `?history=1`) is the one place a wiped post
  still exists: dropped and superseded posts as cards, the text struck
  through, with the reason in words, which post replaced or removed it, why,
  who and when. A failed load offers **Try again**.
- **Keyboard**: `j`/`k` move the focus across NOW rows and cards in reading order, `Enter` unfolds,
  `m` mark, `x` drop, `e` edit, `p` pin, `c` compose, `t` topic filter,
  `h` history.
- **Mobile (≤860 px)** is a reader with a capture slot: one column of
  accordions with counts, the same NOW band, the composer and the history
  drawer as bottom sheets (✕ / scrim tap / Esc). The mobile composer posts
  kind, line and topic only, and the card actions are mark, drop and done —
  edit and pin are desktop-only.

A terminal view for the operator's own sessions (off unless `[terminal]
enabled`) is a separate, SPA-only surface; see architecture-invariants
#11, KT amendment. For a caller the tier admits it has one door, the
**Terminals** hub at `/terminals`: a tally of every terminal by state, then the
terminals grouped by project, each project's completed terminals folded inside
its group; a launcher (New session: your projects from past sessions, each one
press away from a new one, a new project from its name alone, with its folder made on
the host, a check for what is typed anew, the older sessions, and
the launches you saved, which are the same on every device); a search for one text in all terminals and in the past conversations (on
Enter; each line found opens its terminal, or its turn on the session's page, where **Go on**
opens the launcher with it); and row actions (pin, rename, End or Remove, Restart, Duplicate,
Clear completed). A row shows the terminal's name, a run badge (state mark,
state word and time in that state), a one-line activity headline and, on
desktop, a line of facts (model, branch, cost, context use, when it started).
Under the projects stand the sessions that run in no terminal of kb
([kb-term.md](kb-term.md#sessions-that-run-elsewhere)). The header says how many
questions wait on the boards of your projects and how many messages wait for your
decision, each a link and absent at zero; a project with a board has a **Board** link
beside its name, and "..." (on a phone, More) leads to all boards and to Dispatch.
Completed terminals are only those the runner still holds: once removed a
terminal is gone. Only the captures of its sessions still hold its id
([kb-term.md](kb-term.md#finding-a-session-by-its-terminal)).

Every terminal surface uses one run-state vocabulary (**needs you, working,
stalled, idle, starting, ended**), always as a mark plus the word (where a
strip has no room for text the word is the mark's accessible name). The state
still comes only from the harness beats plus the pane's own facts; nothing is
inferred from screen text, and a pin is not a state. A terminal whose holder
does not answer is ended on every surface and reads "Not answering". A terminal is named
automatically, by the first of: your label (a manual label always wins), the
harness's session title, the program's own terminal title (for the session it
was seen under only), the daemon's
derived name (the first prompt), the
name this browser remembered, then "starting…" or the project with the harness
and the start time. Labels and pins are kept with the terminal on the host, so
every device shows the same ones, and they are gone when the terminal is (with a
host runner too old to keep them they stay in this browser). The remembered
names live only in this browser (`kb-term-names`, bounded, and pruned to the
listed terminals) and do not roam.

A terminal's own page, `/terminals/<id>`, has on desktop a **terminals column**
on the left. It is never hidden, and it has three sizes: small (the picture of the
project, a number, the state and one word), medium (the name, the time and the
project) and large (everything, with the group headings). The button at its top,
Alt+Shift+J or a double click on its edge goes to the next size, and the edge can be
dragged to any width. A row is a link that switches
terminal; the ended terminals are one button with their count; the arrow keys, Home and
End move between rows, and two foot links open the launcher and the
hub; the rows stand under their group or project, the oldest first, and [only you
move one](kb-term.md#your-own-order); once this tab keeps two terminals open, each of
them has in the large column a Disconnect control that never ends the terminal); the pane; a one-row header (the name, the state as a pill with its word,
status chips and an icon toolbar that holds every action, the switcher and Commands included, and folds into More when narrow); a needs-you banner (a one-line, per-ask
dismissable strip under the header on a phone; see [kb-term.md](kb-term.md#phone)) and a right rail of six
tabs in this order: **Now, Conversation, Agents, Changes, Files, Knowledge**; the questions of the project's board stand in Now. The rail is open, shrunk to a 44 px mini strip (run state, context
ring, cost, background tasks, one icon per tab with its badge) or hidden; the
modes are remembered in this browser (`kb-term-rail-open`, `kb-term-rail-mini`,
and `kb-term-column-px` for the column). In a window too narrow for an 80-column terminal they
are shown shrunk, the right rail first, and come back when there is room; what you chose stays stored,
and a panel you open by hand stays open (see [kb-term.md](kb-term.md#room-for-the-terminal)). On a phone the same tabs live in one bottom sheet, with a key bar,
a Commands sheet (More, Commands) and the Drive dock above the keyboard.

**Two terminals side by side**: `/terminals/<left>?beside=<right>`, opened with
**Open beside** (a row's menu in the hub, a control on a row of the column, the
header's More menu, Shift+Enter in the switcher). Each has its own header,
banner and Close; the right rail, the browser tab's title and the shortcuts
follow the one that has or last had the focus, Shift+F6 goes to the other one,
and the divider between them is dragged or moved with the arrow keys
(`kb-term-split` remembers it in this browser). A window too narrow for two
shows one under a switch; a phone shows the left one. See
[kb-term.md](kb-term.md#two-terminals-side-by-side).

A terminal that asks (a permission, a question) is **answered from the list**:
its row on `/terminals`, on desktop and phone, and its hover card show what is
asked, the prompt on its screen and the answer keys, without opening it. An answer
goes only while that whole prompt is on the screen, and once; a command of which the
program shows only a part can be refused there, not approved (see
[kb-term.md](kb-term.md#the-terminals-hub)).

**To review** (`/terminals/_review`, from the header of the Terminals page, which
shows how many wait) puts the terminals whose agent finished a turn since you last
looked under each other, the oldest first: your last prompt, the agent's whole last
answer, the files it changed, the pictures, pages and documents it left **To see**, and
a field to reply. A reply that was taken, or **Seen**, takes the card off and counts as
a look at the terminal; **Mark all as seen** has an Undo. See
[kb-term.md](kb-term.md#to-review).

**Send to several** on `/terminals` writes one message to the terminals you choose:
a box on every running agent's row, one for a whole project, and a line at the
bottom with the text. Each terminal gets it once and its row says what came of it.
One that asks something, or that somebody typed in a moment ago, gets nothing and
can be tried again; a command that opens a menu is not sent (see
[kb-term.md](kb-term.md#the-terminals-hub)). **Compare answers** then shows what each
of them says to it next to each other, as it is written, with Copy, Save to kb, **Go
on here** and a field to ask all again (see [kb-term.md](kb-term.md#compare-answers)).

Resting the pointer on another terminal (a hub row, a mark or row of the
column, a row of the header switcher) or focusing it from the keyboard shows a
**hover preview**: its name, run badge, headline, facts and the last lines of
its screen as plain text. The screen text is read through
`GET /api/terms/{id}/read` only while the card is visible (every 2 s; an ended
pane once), for one
terminal at a time and without a viewer or a socket, and is held in memory
outside the query cache. There is no preview on a phone.

For a verified session the Now tab leads with a **pulse** block of charts. The
run-state ribbon, the context and cost trends and the tool trail are drawn from
a history the SPA accumulates in memory from the `live-status` answers it
already polls, so they start when the SPA was loaded in this tab and are lost
on a reload; the time split, the tokens and the turn times come from the last
capture.

Files has two lists: **For you**, what the agent made for you to look at, and **You sent**, what you gave the terminal,
with **Add** for a file, a text or link, or a file from kb; a picture
that was just uploaded is shown at the foot of the panel, or in the phone's dock
([more](kb-term.md#just-attached)); a name opens the file in
place, and **All files of the project** at the foot browses the folder (with extra operator-allow-listed locations)
([more](kb-term.md#files-and-keep-in-kb)); Changes expands an edited file to its diff, opens it, and lists what else was written in the folder; Conversation
lists the newest turn on top (one button turns it over, kept in the browser), pages, searches and bookmarks turns (bookmarks stay in the browser) and copies a turn's
full answer (the title bar's Conversation icon opens a reader of the same turns over the terminal, full screen or in the pane, whichever was used last, with the prompt kept visible under it; the terminal's own scroll stays raw; see [kb-term.md](kb-term.md#the-conversation-view)), and a line marks what is [new since you looked](kb-term.md#new-since-you-looked); Knowledge has
two lists, **Given** and **Saved**, a field that finds or adds a memory, and **Useful** and **Not useful** in an opened one
([more](kb-term.md#the-knowledge-tab)); the Now tab holds the per-project prompt queue (its Cost row shows a Claude `cost-state` total labelled "as reported at" the preceding record's time, and is omitted when none was reported);
With **Open agents as: Conversation** (this browser only, Terminal by default) an agent's terminal opens as that
conversation alone, with a composer and the answers under it, and connects the terminal only when you press **Show
terminal** (see [kb-term.md](kb-term.md#conversation-first)).
Settings has a **Terminal** tab (how agents open, phone direct typing, which is on unless you opt out, the palette
chord, the key of the list of terminals, the switch for Alt+Left and Alt+Right, the notifications switch and what a notification says) and a **Terminal commands** editor. Desktop keys: Alt+K (changeable in Settings > Terminal) opens
the command palette, Alt+J (changeable there too) opens the list of terminals with a search field, the same key with Shift makes the left column its next size, Alt+Down/Alt+Up/Alt+N switch terminals,
Alt+Right goes to the next one that needs you and Alt+Left back to the one you saw before (one switch in Settings > Terminal gives both
to the program again; [what to press for a word](kb-term.md#alt-with-the-side-arrows)), Alt+Q quotes the selection,
Alt+Shift+Down/Alt+Shift+Up step through the open ones only, Ctrl+Shift+Up/Ctrl+Shift+Down on a focused row
moves it in its list, and on a focused heading the whole project ([your own order](kb-term.md#your-own-order), also by dragging or from the menu), and `[` `]` `n` `N`
step through them from the page. A terminal you open with the mouse, from the Terminals list or by
launching it has the keyboard at once; one you open from the keyboard in the column leaves the focus there. The full description, the limits and the
security model are in [kb-term.md](kb-term.md#the-web-terminal-hub-page-rail).
A terminal goes full screen from its bar on desktop, or with Shift+F11 (the browser's own
full screen where Esc can stay with the terminal, over the window elsewhere), and
stays so while you change what the page shows; entering and leaving it fit
the grid to the new box, as does a launch from this window, once. While the
web owns the grid or nobody does, the grid also follows the window: a window
resize, the side panels opening or closing, and a terminal being opened or
switched to. The terminal's text size (9 to 24 px, 14 by default) is set from
the title bar and every fit plans at it. Where the browser has
element fullscreen, the panel also goes full screen from the phone bar; see
[kb-term.md](kb-term.md#desktop-panel).

### Pause to free memory (terminal tier)

The SPA half of the memory feature (the daemon half is in [kb-term.md](kb-term.md)). Every string lives
in `web/src/terminal/pause/pauseCopy.ts`; the user-facing word is "Paused", and the host's own killer is
named as what it is ("Stopped by the out-of-memory killer").

- **Wire.** `GET /api/terms` rows may carry `ended` (reason, by, freed, idle, resume facts), `pausing`
  (the warn window), `memory` and `keep_running`; `GET /api/terms/memory` feeds the strip. All of it is
  decoded totally in `api/pauseDecode.ts` (an unknown enum reads as `unknown`, a fact the daemon could not read
  stays `null`, never 0; the types are the daemon's generated `Term*` ones) and the UI
  branches on `ended.reason` only, never on a missing process. A paused row keeps its reason and its Resume
  across a page reload and a host reboot, because the daemon merges its own ledger into `GET /api/terms`. An older daemon sends none of it and the
  hub looks as before. No new SSE connection: `term.pause` and `term.memory` are two more frames on the
  shared stream, handled in the invalidation bridge (`["terms"]`, `["term","memory"]`).
- **Words.** `paused_*` reads "Paused to free memory"; `oom_kill` is the only row that says "Stopped by the
  out-of-memory killer" (and the only one that marks the tab bar); `host_restart` reads "Closed by a restart
  or a log out"; `signal`, `failed` and `unknown` read "Ended" and
  still offer Resume when the daemon says it is available; only a plain `exited` never does. A row whose holder
  is not answering (`unresponsive`) says "Not answering" and offers neither Resume nor Remove.
- **After a restart of the machine or a logout** (`ended.reason` `host_restart` for both): the terminals that were open stand in a box of
  their own above the projects (`web/src/terminal/restart/`), on a computer and on a phone. Every closed row shows its own button, never in
  a menu: Reopen, then Go on or Open. One button at the top does it for all that is left, first Reopen all (n), then Go on (n). A row that is
  back keeps its place until Done. The daemon opens them, so the page may close. The switch Next time, reopen by itself stands under the box
  and in Settings, Terminal; `ReopenAlone.tsx`, mounted once in `NotifyHost`, asks for the page that is in sight and has the focus. With an older daemon, and when the round cannot be read,
  the page shows the plain group with Reopen all and Remove all (`RestartedGroup.tsx`, `reopenAll.ts`); see
  [kb-term.md](kb-term.md#after-a-restart-of-the-machine).
- **Hub.** Groups: Paused to free memory (open while any row is under 24 h old, with Resume all only while
  memory is calm), Stopped by the out-of-memory killer, Ended. A row in its warn window (`pausing.phase` `planned`) reads "Pausing in N s
  to free memory" with Keep; once the stop is under way (`pausing`) it reads "Pausing to free memory"; Keep running is also in the row menu, next to Pause to free memory (asks first when the
  session is working or blocked, and again when the daemon answers 409 `confirm-working`; when the session is not saved it says what is lost, also after a
  409 `confirm-unsaved`; a 409 `runner-too-old` says to
  update the terminal runner). The pressure strip shows memory use and what would pause next; in Show
  only mode it says nothing is paused.
- **Who loads the machine.** While the runner calls the disks or the processor busy, the strip has one more
  sentence: "The disks are busy: Import job reads 45 MB/s, a container (postgres) 12 MB/s." At most three are
  named, none with less than a tenth of the heaviest; on a calm machine there is no sentence. On a phone it is one
  line, and the sheet behind the arrow has the whole of it. `loadModel.ts` makes the words, of two figures each, and
  they change at most every 5 s. A terminal's own figures are on its hover preview and, on a phone, at the head of
  its row's sheet; "waits for the disk" is said only of one that does not keep the disks busy itself. All of it is
  `load` of the memory view the strip polls already.
- **Ended card.** `/terminals/<id>` shows the card instead of a dead pane: what it was doing, why it stopped,
  Resume (idempotent, same id and URL; "Resume anyway" while memory is tight), Remove, Read the conversation, and a
  typed failure line when Resume is refused. Without Resume, or when it was refused, the card leads on: "Open its
  terminal" when its session runs in another one, "Continue in a new terminal" (the launcher with that session), or
  "Choose its session" when kb does not know which one ran there. The Conversation view stays readable.
- **Alerts.** One toast per pause episode, batched; the out-of-memory killer is never folded and is the
  only pause-family event that marks the Terminals tab (a dot, cleared when the hub shows it). No OS
  notification for a pause.
- **Settings.** `/settings#terminal-memory`: Off / Show only / On, idle threshold, three presets (Early, Balanced,
  Late), notify toggle. Choosing On from Off first lands in Show only. It writes `terminal.pause.*` through
  the whole-config save, so it restarts the daemon in process like any config edit.
- **Dispatch.** A send refused because its target is paused shows a "Paused" chip and Resume and send, which resumes
  the target, waits until it is live and bound, then sends the kept text; never automatic.
- **Phone.** `styles/phone/pause.css` (`:root:root` rules, 44 px targets via `--touch-min`); the ended card's
  Resume is sticky at the bottom; actions live in the row's sheet.

### The permission card

A permission question of Claude Code or omp is shown by one card
(`web/src/components/permission/PermissionCard.tsx`), the same on a computer and on
a phone. From top to bottom:

1. One sentence: who wants to do what, in which project folder. "Claude wants to run
   a command, in the project folder demo."
2. The command, the path or the address, whole. A text of more than 8 lines or 600
   characters (16 and 1200 for a prompt read off the terminal's screen) is folded, and
   the button under it says how long it is: "Show all: 3,120 characters, 60 lines".
3. The full folder, where kb knows it.
4. A line with a mark, only where the act is hard to undo. The list is closed
   (`web/src/lib/permissionActs.ts`): deletes files or data, force push, changes a file
   outside the folder the session works in, publishes, sends to a server or to other people. It reads
   the text and nothing else. No mark means that nothing on the list was found; it never
   means "safe", and the card does not say so.
5. What kb does not know: that the text is only the first line, that a hook cut it, that
   the folder was not reported. An older hook reports less, and so does either
   program for a tool without a command, a path or an address: there it says more.
6. The answers, always in this order: **Allow once**, **Deny**, then the other answers of
   the program in its own words, then omp's two arrows. Where an answer is not there, no
   other one takes its place.

| Where | What it shows | How it is answered |
|---|---|---|
| Dispatch page, list and columns | the card, plus a message to the agent and Always allow this for… | on the board |
| Terminals page row, hover preview, conversation panel | the card | on the board while it has the request, else with a key of the prompt on the screen |
| Phone dock of a terminal | the card in place of the choice bar, at most 45% of the screen, it scrolls in itself | the same |
| Now tab, compared terminals, the phone's notice after Show | the card without answers | beside it, or by the link there |
| The computer's notice above a terminal | one line: the sentence and the first line of the text; the title has all of it | its button leads to the question |
| A notification and a push | the name of the terminal (or less, by your choice in Settings) and that it needs you, no text | opens the page |

A press answers the question on the card. The board compares the tool and the hash of
the argument, the terminal the prompt itself; when either changed or has its answer,
nothing is sent and the card says "The question changed. Nothing was sent. Check it and
answer again." or that it was answered. Who may answer is unchanged. A plan review of omp has the card on the
Dispatch page only, with "Approve plan" and "Keep planning".

### Choice bar keys per harness

The phone Drive dock shows a choice bar while the bound session is blocked; for a
permission question it is [the card](#the-permission-card), with the keys below behind
its answers.
What a button sends depends on the harness that raised the prompt and what it
asked, from one map (`web/src/terminal/phone/choiceKeys.ts`). Only combinations
that were observed on a real session send keys; every other one shows the
options as text with "Answer this in the terminal".

| Harness and prompt | Buttons (one press = one request) |
|---|---|
| claude, permission | Allow once (the digit of the plain Yes), Deny (Esc), then each other option in its own words (its digit) |
| claude, any other prompt | 1-4 (5-9 behind a disclosure), y, n, Esc: one key each. Every option has its digit, so there is no Enter, Up or Down (the key bar below has them) |
| omp, tool approval | Allow once (Enter, while the terminal marks "Approve"), Deny (Esc), or another marked option in its own words (Enter), then Up and Down |
| omp, ask form | Up, Down, and Enter with the words of the marked option; the options are listed as text, with a sentence that says how they are answered |
| omp plan review | none in the bar: read-only text and the hint, which is a link to the Dispatch page while the plan waits there. The operator answers it from the web app, on the Dispatch board's Needs you card: "Approve plan" runs the plan (omp's `execute` choice, which starts from a fresh context); "Keep planning" sends the operator's message, or a fixed sentence when none is typed, back as feedback. Only the plan title is sent to the daemon. If omp refuses the choice, the review stays open at the terminal although the card is gone |
| no request on the beat, any other harness | none: read-only text and the hint |

omp ignores digits and `y` on its prompts, so none are offered; Enter on the marked
option answers its question form. omp has no way to answer that form from outside. Under omp's
`approvalKeys: strict` setting Enter does nothing (only Ctrl+Q approves, which is
not one of the relayable key names), and the bar cannot see that setting, so
Enter may have no effect there.

Enter takes whatever the program has marked, so it carries the words of the option
the prompt on the screen marks: with a draft in omp's composer the mark is on Deny,
and then there is no Enter: Deny has its own button. Every key but Up and Down names the prompt it answers, and the
daemon looks at the screen again in the request that writes the key (`prompt` on
`POST /api/terms/{id}/keys` in [http-api.md](http-api.md)): when the prompt changed,
nothing is sent and a toast says so. When no prompt is found on the screen, or not all
of it fits there, there are no keys, and the bar says to answer in the terminal; of a
command that the program itself shortens only the refusal is there. **Look again** beside
such a note reads the screen once more and types nothing: Expand output (Ctrl+O) opens
the whole command inside omp's approval, and nothing reports that. A digit that the
prompt has no option for is not shown. A prompt with several questions is answered here
one question after the other; its last step, which sends the answers, is a question
like the others. omp reports only the first question of such a form, so the options as
text go once the form asks the next one.

## Stale-anchors dashboard

When a reindex breaks a comment's anchor (the text it pointed at moved or
changed), the daemon emits `comment.anchor_stale` and the comment shows
up here, grouped by artifact, with a stale count per artifact. Fix the artifact (or the comment) and the row clears
automatically when the anchor re-binds (`comment.anchor_resolved`). The
anchor chip in the top bar counts pinned artifacts, not stale anchors. This view loads its
initial state from `/api/anchors/stale` (a fleet-wide cold load) and then
stays live over SSE.

## Multiple daemons

The SPA keeps its daemon list in `localStorage` (manage it on the
Settings page; it pings `/api/identity` before adding one). The Spine's
status indicator (on phones, the status row in the menu sheet) aggregates the worst severity plus total in-flight work, open
errors, and open comments across all configured daemons.
