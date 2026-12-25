# Ebooks

`kb ebook` makes an EPUB from one document or from a folder of them, and can
send it to [Folio](https://github.com/nicolasacchi/folio), which keeps it with
the family's other books and puts it on a Kindle. The web app has the same as
**Make an ebook** in the More menu of a document and of a folder.

```sh
kb ebook stories/the-lighthouse.md --kb books            # what the book would hold
kb ebook stories/the-lighthouse.md --kb books -o .       # write the file here
kb ebook novel/ --kb books --folio                       # send it to Folio
kb ebook novel/ --kb books --kindle                      # and on to the Kindle
```

Without a flag nothing is made: the plan names the title, the author, the
language, the chapters with their words, and in its notes everything that was
decided or left out. Read it first.

## What becomes a book

* **A document**: a Markdown or HTML file. Its headings are the chapters. A
  heading that stands right above another one, without text of its own, is a
  part.
* **A folder**: the documents directly in it, one chapter each, in natural
  order (`chapter_2` before `chapter_10`), with `index` or `README` first.
  Documents in sub-folders are left out until an `ebook.toml` names them.

Only documents of the kb are in a book, so what is excluded from the index is
excluded from the book too. The `[kb.<name>.outbound]` rules and the removal of
the generation prompt always apply.

A story is set like a printed book, with indented paragraphs and scene breaks.
A text with tables, code or many lists is set like a manual. A table too wide
for the page is set row by row, each cell with the name of its column. Drawings
of the page (SVG) become pictures.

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
| `cover` | A `png`, `jpg` or `svg`, as seen from this file. Without it one is drawn from the title and the author: the same one each time. |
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
the kb and the path of the document or folder, or `id`.

After a replacement the Kindle opens the book at the place it had. When text was
added or removed before that place, it is a little off.
