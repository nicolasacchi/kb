---
description: Print the full kb CLI surface (every verb + synopsis + example) so you can drive the kb daemon without reading docs.
---

Run the kb CLI manifest, then use it to drive the user's request:

```bash
kb tools
```

`kb tools` walks the live clap command tree, so the manifest always matches
the installed binary. Read the output, then use the relevant `kb` verbs to
author, index, search, and explore artifacts — for example:

- `kb add <folder> --kb <name>` — register (or re-point) a corpus's whole
  source folder in `kb.toml`; a one-time setup step, not per-artifact. To add
  one new artifact, just drop the file into an already-registered corpus's
  source folder — the watcher indexes it automatically (`kb reindex --kb
  <name>` forces a full re-scan).
- `kb search "<words>"` — look something up: documents, past conversations,
  memories, boards (`--kind` for one; `--also` for the same words in the other
  language; `--project` and `--since` for a part of them). Each hit prints the `kb show <ref>` command that opens it. Before a
  risky attempt, `--kind boards` shows what already failed.
- `kb find <name>` / `kb search "<query>" --kb <name>` — locate artifacts of one
  kb.
- `kb similar <id|path>` — true nearest neighbours in the embedding space
  (`kb related <id|path>` is the link-graph neighbours instead).
- `kb comments list` — open review comments (see the `kb-comments` plugin).
- `kb why <file>` — why is a file the way it is? The past sessions that
  touched it + the prompt/decisions/commits that produced it (episodic
  memory — what actually happened, distinct from `kb recall`'s curated facts).

If the user asked you to author a research artifact, pair this with the
`kb-artifact` skill (the authoring contract).

$ARGUMENTS
