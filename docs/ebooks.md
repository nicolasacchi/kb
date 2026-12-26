# Ebooks

`kb ebook` makes an EPUB from one document, from a folder of them, from a
reading list or from what is new, and can send it to
[Folio](https://github.com/nicolasacchi/folio), which keeps it with the family's
other books and puts it on a Kindle. kb can keep the book up to date there, and
bring back what was underlined and written in it. The web app has the same as
**Make an ebook** in the More menu of a document and of a folder, and on the page
of a reading list.

```sh
kb ebook stories/the-lighthouse.md --kb books            # what the book would hold
kb ebook stories/the-lighthouse.md --kb books -o .       # write the file here
kb ebook novel/ --kb books --folio                       # send it to Folio
kb ebook novel/ --kb books --kindle                      # and on to the Kindle
kb ebook novel/ --kb books --kindle --keep               # and again when the text changes
kb ebook --list "To read" --kindle                       # a reading list
kb ebook --new 7d --kindle                               # what is new in the last seven days
kb ebook --new 7d --kindle --kindle-days 14              # and off the Kindle again after two weeks
kb ebook --sent                                          # the books that were sent
```

Without a flag nothing is made: the plan names the title, the author, the
language, the chapters with their words, and in its notes everything that was
decided or left out. Read it first.

`-o` takes a file or a folder. In a folder the book is called by its title and
its author. A file that is already there is replaced, but only by a whole book.

## What becomes a book

* **A document**: a Markdown or HTML file. Its headings are the chapters. A
  heading that stands right above another one, without text of its own, is a
  part. The first `#` heading is the title of the book when it is the only one,
  or when another heading follows it directly. Otherwise every `#` heading is a
  chapter, and the title comes from the front matter, the `<title>` or the file
  name.
* **A folder**: the documents directly in it, one chapter each, in natural
  order (`chapter_2` before `chapter_10`), with `index` or `README` first.
  Documents in sub-folders are left out until an `ebook.toml` names them.
* **A reading list** and **what is new**: see [below](#a-book-from-a-reading-list).

Of an HTML page the book takes the `<main>`. Without one it takes the only
`<article>`, if no text stands outside it except in a header, a navigation, an
aside or a footer. Otherwise it takes the whole page.

Only documents of the kb are in a book, so what is excluded from the index is
excluded from the book too. The `[kb.<name>.outbound]` rules and the removal of
the generation prompt always apply. The rules hold for the text, also where the
words of a match are set apart (`Project *Falcon*`), for the words in drawings
and in an SVG cover, and for the names of the pictures in the file. The words in
a PNG, JPEG or GIF stay as they are. When a rule leaves nothing of a title, the
book is called "Untitled" in its own language. A picture whose address matches a
rule is not found, and the notes say so.

A story is set like a printed book, with indented paragraphs and scene breaks.
A text with tables, code or many lists is set like a manual. A table too wide
for the page is set row by row, each cell with the name of its column. Formulas
(MathML, also from KaTeX) become text with raised and lowered numbers, a fraction
is `(a+b)/c`; one that is there only as TeX is printed as TeX.

Drawings (SVG) become pictures. A drawing is left out, and named in the notes,
when its labels are HTML (`foreignObject`), when it takes its look from the page
around it, or when it is too heavy to draw: more than 4 MB, references nested
more than 128 deep or in a circle, or layers and filters that need more than
512 MB of memory or several seconds.

## `ebook.toml`

A folder needs one when the order, the parts or the title cannot be told from
the files. For a single document the file stands beside it as
`<name>.ebook.toml`. `kb ebook <target> --manifest` prints one to start from:

```sh
kb ebook novel/ --kb books --manifest > novel/ebook.toml
```

```toml
title = "Il faro spento"
author = "Serena Bianchi"
language = "it"
category = "fiction/sf"
stop_before = ["Author's note"]
skip = ["*_old*"]

[[part]]
title = "Part one"
chapters = ["chapters/chapter_0[1-4]*", "chapters/interlude_1.md"]

[[part]]
title = "Part two"
chapters = ["chapters/*"]
```

Every key is optional. An unknown key is an error, with its line.

| key | meaning |
|---|---|
| `title`, `author`, `description`, `year` | What the book says about itself. Without them: the title of the text, the documents' author, else `[ebook] author`. |
| `language` | `it`, `en`, `en-GB`. Without it, told from the text. |
| `series`, `number` | The series, and the place in it (`1`, `1.5`). |
| `category` | The shelf in Folio, such as `fiction` or `fiction/sf`. |
| `cover` | A `png`, `jpg` or `svg`, as seen from this file, and not a hidden one. Without it one is drawn from the title and the author: the same one each time. |
| `style` | `prose` or `document`. Without it the text decides. |
| `stop_before` | A document ends before the first paragraph or heading that starts like this. Small and capital letters are the same, and so are the two apostrophes. |
| `skip` | Documents to leave out. Only for a folder. |
| `chapters` | The documents, in order. Only for a folder, and not together with `[[part]]`. |
| `[[part]]` | `title` and `chapters` of a part. |
| `id` | Keeps it the same book after its folder is moved or renamed. |

The patterns are paths as seen from the folder: `*` stands for any characters
except `/`, `**` for folders in between, `?` for one character, `[1-4]` for one
of a range. A pattern takes its
documents in natural order, and a document that an earlier pattern took is not
taken again, so `chapters/*` at the end means "all the others". One that matches
nothing is an error.

## A book from a reading list

`kb ebook --list "To read"` makes a book of the
[reading list](reading-lists.md) with this title: its documents in its order, one
chapter each, with the title and the description of the list. The note of an
entry stands under the title of its chapter. An entry that points at a section
brings that section with everything below its heading; one that marks only a
passage brings the whole document.

Without `--kb`, all the lists with this title are one book, in the order of the
kbs, with a part for each kb. With `--kb` it is the list of that kb alone. Each
document stays under the `[outbound]` rules of its own kb; the title, the
description and the notes are under those of all of them.

An entry whose document is gone, or that is a recorded session, is left out. The
notes of the plan name it. A list that gives nothing does not name the book
either.

## A book of what is new

`kb ebook --new 7d` makes a book of the documents that kb saw for the first time
in the last seven days, today included: the oldest first, a part for each kb.
Memories, recorded sessions and [notes](web-ui.md) are not in it. It has 40
documents at most, the newest; the notes of the plan say how many more there
were.

Without `--kb` it looks into the kbs of `[reader] corpora`, or, when there are
none, into every kb that is not for memories or sessions. `--kb books,work` names
others. The book is called `What's new, 19–25 December 2026`, or `Novità, 19–25
dicembre 2026` with `[ebook] language = "it"`, and it is a volume of the series
"What's new" with the number of the week.

The days are whole, by the clock of the daemon's machine. The same days asked for
again are the same book, which replaces the earlier one. When nothing is new
there is no book, nothing is sent, and the exit code is 3.

### Choose what goes in

Two lists in [`kb.toml`](configuration.md#ebook) say what such a book is made of:

```toml
[ebook]
new_skip = ["books/**/drafts/**", "tag:draft", "category:notes"]
new_only = ["books/**", "work/reports/*"]
```

A document goes in when an entry of `new_only` matches it, or when that list is
empty, and no entry of `new_skip` does. An entry is one of these:

* A pattern for the name of the kb and the path of the document, such as
  `books/novel/drafts/*`. The signs are those of an [`ebook.toml`](#ebooktoml);
  all of a folder is `books/drafts/**`.
* `tag:draft`: the documents with this tag. A document that names no tags has
  those of its two nearest folders, in small letters with `-` between the words.
  Names such as `docs` or `src` do not count, and folders above the kb do. To
  name a folder, a pattern is the safe way.
* `category:notes`: the documents with this `kb-category`.

A document with the tag `no-book` never goes in, with or without these lists.

What was left out is counted and named in the notes of the plan and in what the
send prints. When nothing is left there is no book: the exit code is 3, and the
message says how many documents were left out. The lists change what is in the
book, not which book it is: after a change of them the same days replace the
earlier copy.

`kb ebook --new 7d --all` leaves the two lists aside this once. A book that is
[kept up to date](#a-book-that-keeps-itself-up-to-date) and was sent with `--all`
stays without them.

### Every week

kb never makes such a book on its own. To have one every week, let a timer of
the system run the command. With systemd, in `~/.config/systemd/user/`:

```ini
# kb-new-book.service
[Unit]
Description=What is new in kb, as a book on the Kindle

[Service]
Type=oneshot
ExecStart=%h/.cargo/bin/kb ebook --new 7d --kindle
# 3: nothing new this week
SuccessExitStatus=3
```

```ini
# kb-new-book.timer
[Unit]
Description=Every Sunday evening

[Timer]
OnCalendar=Sun 23:55
Persistent=true

[Install]
WantedBy=timers.target
```

```sh
systemctl --user enable --now kb-new-book.timer
loginctl enable-linger                # also when nobody is logged in
```

It runs late because the days are whole: at 23:55 on Sunday the book holds Monday
to Sunday. What kb sees in the last five minutes of Sunday is in no book, and when
the machine was off and the timer runs on Monday, the book holds Tuesday to
Monday. For a daemon on another machine add `--daemon URL`.

## Folio

Folio takes the books of a program that has an import token. Its admin makes one
on the Users page, under "Programs that send books". Put it in a file that the
daemon can read, and name both in [`kb.toml`](configuration.md#ebook):

```toml
[ebook]
author = "Serena Bianchi"
language = "it"
folio_url = "https://folio.example.com"
folio_token_file = "/etc/kb/folio-token"
```

Edit the text and send it again: the book in Folio is replaced, and so is the
copy on the Kindle. It stays the same book, with its notes and reading places,
and with every correction made to it in Folio. What makes it the same book is
the kb and the path of the document (with its extension) or folder, or `id`.
`report.md` and `report.html` share `report.ebook.toml`, so an `id` in it makes
them one book.

After a replacement Folio looks for the same sentence in the new text, for the
place on its website and for the notes. The Kindle does the same when its sync
program is told to (`KEEP_PLACES`, see Folio's documentation). Otherwise it opens
the book at the place it had, a little off when text was added or removed before
it.

### A book that leaves the Kindle by itself

`--kindle-days 14` with `--kindle`, for any book: 14 days after it arrived, the
book leaves the Kindle and stays in Folio. For the books of what is new
`new_kindle_days = 14` under `[ebook]` does the same without the flag; a flag
wins over it. The number is 1 to 365.

Folio takes no book away in which somebody underlined or wrote something: that
one stays for good. While somebody is in the middle of it, Folio waits. Sent to
the Kindle again without a number of days, a book stays.

An older Folio does not know the days. The book is sent all the same, and the
answer says that it stays on the Kindle.

## A book that keeps itself up to date

`--keep` with a send, or the tick **Keep it up to date** in the web app, and kb
sends the book again by itself. It looks at the files once a minute, the pictures
too. When one has changed, and all of them have then been left alone for 15
minutes, it makes the book and sends it. A file that was only touched, with the same text, sends
nothing. For a reading list, a change of its entries, their order, their notes or
its title counts too.

```sh
kb ebook novel/ --kb books --keep       # a book that was sent before
kb ebook novel/ --kb books --no-keep    # no longer
kb ebook --sent                         # which are kept, when they went, what is wrong
```

* A book that was deleted in Folio is not made again: kb stops keeping it and
  says so. Send it by hand to have it back.
* It never asks for the Kindle. A copy that is there follows Folio; one that was
  taken off stays off.
* When Folio cannot be reached, kb tries again, first after two minutes and then
  ever less often, up to once an hour.
* When Folio refuses the book, or its `ebook.toml` is broken, kb waits for you:
  it tries again when the files or the token file change, when you tick the book
  again (`--keep`), and when the daemon starts. Sending it by hand works at any
  time.
* A folder that was moved, or a changed `id`, makes another book. kb says so
  instead of sending a second copy. Send it once by hand. After a change of the
  `id` the new book is kept in place of the old one; after a move, tick the new
  one and untick the old one.
* Nothing is sent while the source of the kb is paused, or while a document of
  the book is known to kb and not on the disk: a disk that went away makes no
  shorter book. After a day of that kb says so.

`kb ebook --sent`, the Settings page of the web app and
[`GET /api/ebooks`](http-api.md) show what is wrong with a book. The events
`ebook.sent` and `ebook.failed` can go to a [webhook](configuration.md#webhooks).

kb remembers the books it sent in `ebooks.json` in its state directory, which is
in a backup. A file that cannot be read is put aside, never written over.

## Your notes come back

With `notes_for` in [`[ebook]`](configuration.md#ebook), what you underline and
write in a book, on the Kindle or on Folio's website, becomes a comment on that
sentence of the document it came from. kb looks every five minutes.

```toml
[ebook]
notes_for = "serena"
```

It names the person whose Folio token this is, as a user of `[identity]`.

* A passage with a note is an open comment: people and agents see it, as any
  other.
* A passage that is only underlined is a private comment, for you alone: it is in
  the document's comments panel, with the whole passage, and not marked in the
  page. It is no task for anybody.
* When the sentence is no longer in the document, the comment is on the whole
  document and quotes the passage, so nothing you wrote is lost. In a book made
  from several kbs it names the book and the place in it instead, without the
  passage: that may be another kb's.
* What you do in kb wins. A comment that you edited, resolved or deleted stays as
  you left it. One you did not touch follows the note in Folio.

The rules of comments are in [`comment-workflow.md`](comment-workflow.md).
