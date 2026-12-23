# Letting an outside agent in (guest keys)

A guest key lets an agent that is not yours (a cloud assistant, a partner's
tool) read some of your documents and, if you allow it, file notes for you to
review. It is a third trust boundary beside the operator tier and `[reader]`
links, off by default. This page is the operator's walk-through. The keys are
in [configuration.md → `[guest]`](configuration.md#guest), the calls in
[http-api.md → Guest surface](http-api.md#guest-surface-gv1), the edge rules in
[self-host.md → Publishing the guest Host](self-host.md#publishing-the-guest-host),
and the commands in [cli.md](cli.md).

## What the agent can and cannot do

- It can list and read the text of documents in the corpora its key names, and
  run a keyword search inside one corpus.
- With the drop grant, it can file Markdown notes ("drops"). A drop sits in a
  holding area that nothing reads until you promote it.
- It cannot reach `/api`, memory, sessions, the slate, dispatch or the
  terminal, and no setting changes that. A corpus with a memory scope, a name
  starting `memory` or `sessions`, and the terminal files corpus are refused
  outright.
- It sees documents as plain text with secrets redacted by the corpus's
  `[outbound]` rules, and never the `kb-prompt` block.
- It is no identity: it cannot comment, edit or delete anything.

## Turn it on

Add the section to `kb.toml`. The corpora named in `corpora` are the ceiling:
no key can read beyond it. Drops stay off unless you set `drops = true`.

```toml
[guest]
enabled = true
hostname = "guest.example.com"   # a bare name; not in [server] hostnames
corpora = ["handbook"]           # must exist as [kb.handbook]
# drops = true                   # only if guests may file notes
```

Restart the daemon (or save the config from Settings, which restarts it in
process). If something about the section is refused, `kb guest status` lists
the problems and the guest Host answers only the uniform 404.

## Publish the Host

Give `guest.example.com` a public DNS name, https on 443 and a publicly
trusted certificate, then follow
[Publishing the guest Host](self-host.md#publishing-the-guest-host). The two
rules that matter most: pass the agent's own `Authorization` header through
untouched, and never inject your operator bearer or put a login in front of it.

## Reindex the exposed corpora once

Search on the guest Host only answers from text the agent may read. Rows
indexed by an older build can still carry text it must not match, so run this
once for every corpus listed in `corpora`:

```bash
kb reindex --kb handbook
```

## Issue a key and hand it over

```bash
kb guest issue --label muse --kb handbook            # read only, 30 days
kb guest issue --label muse --kb handbook --drop --expires 14d
```

The command prints a setup block with no secret in it, then the key once, on a
line of its own. Only its hash is stored. A key is `kbg_` plus 43 characters;
it lasts 30 days unless you pass `--expires` (never more than 90). Do not paste
the key into a chat. Agent platforms keep keys in a credential store you type
it into.

`issue`, `list`, `revoke` and `connector` work on the daemon's own files, not
over HTTP. If the daemon runs in a container, run them there
(`docker exec <container> kb guest issue ...`): a key written by a `kb` on the
host is unknown to it. The other verbs talk to the daemon and run anywhere.

Then print the provider documentation to give to the platform:

```bash
kb guest connector
```

It states the host, port, the `Authorization: Bearer` header, that redirects,
OAuth and cookies are not used, and the calls. It never contains a key.

## Check it

From your own shell, with the key in a variable (not in the command line):

```bash
read -rs KEY
curl -s -H "Authorization: Bearer $KEY" https://guest.example.com/g/v1/
```

The answer is JSON: the key's label and id, when it ends, the corpora with
document counts, what is left of its daily allowances, and the calls it may
make. A 401 with an empty body means the key is wrong, expired or revoked, or
the edge changed the header. Then open the Guests page in the web app, or run
`kb guest status`: the key should show as live, and `GET /api/guest` should
report `edge_warning: false`.

## Watch, pause, revoke

- `kb guest status` shows, per key, its state, last call, the last 24 hours,
  allowances and warnings. `kb guest list` lists the keys.
- `kb guest log` shows what guests did, newest first; `kb guest log --acts`
  shows the decisions (pauses, drops, key changes). It never prints what a
  guest typed: a search row says only how long the query was. Read the text on
  the Guests page, which shows it quoted.
- `kb guest pause ID` (or `--all`, with `--reason "..."`) stops new calls at
  once. Resuming is not a command: use the Guests page, from your browser
  session.
- A key that passes its daily bytes or documents allowance is paused by the
  daemon. Only you can lift that, from the Guests page; resuming a named key
  starts its daily allowance again.
- `kb guest revoke ID` ends a key. The daemon notices within about 5 seconds and
  stops calls already waiting.

## Drops

A drop is a Markdown file the agent filed. It is stored under the guest state
directory, is never indexed, and is read by no search, recall, context, slate or
dispatch path. A drop is `pending` until you act, then `promoted`, `rejected`
or (if the agent took it back) `withdrawn`.

- The Guests page lists pending drops, oldest first. Open one to see who filed
  it, the agent's note and tags, and the source of the body exactly as sent.
  Read the source, not the preview.
- `kb guest drops` lists drops with their ids, keys, sizes and states, and
  `kb guest reject ID [--reason TEXT]` rejects one. Neither prints a title or
  text. The reason is shown to the agent.
- Promote only from the Guests page. You pick the corpus; the daemon writes the
  file itself (`guest-drop-<id>.md` in that corpus's capture folder) with its
  own front matter and the body byte for byte. If the corpus is also open to
  reader links or guest keys, the page says so: whoever holds one will be able
  to read the text.
- A reject can be undone on the page until the body is deleted, 30 days after a
  reject or withdrawal. A drop from a key you revoked is flagged, not rejected
  for you.
- Decide as you would for a file from a stranger. Look for text that tries to
  instruct your own agents, links you would not follow, and secrets. A promoted
  drop is ordinary corpus text from then on: local agents read its source as if
  you wrote it, and only the `guest-drop` tag and the decision log mark where
  it came from.

## When something looks wrong

1. Pause everything: `kb guest pause --all`. It takes effect on the next call.
2. Look at what happened: `kb guest log` and `kb guest log --acts`, and the
   Guests page for the networks a key was used from. A key used from a place you
   do not expect is a signal, not a refusal.
3. Revoke the key (`kb guest revoke ID`) and issue a new one. Revoke is
   permanent; pause is not.
4. If `edge_warning` is true, your edge is sending the operator bearer to the
   guest Host. Remove that middleware. The guest's calls fail until you do.
5. To turn the whole tier off, remove the edge router first, then set
   `enabled = false`.

What cannot be undone: text the agent already read has left your machine.
Pausing and revoking stop new calls and recall nothing.

## Limits to know

- The gate on resume, promote and restore stops cross-site requests and
  accidents. It does not stop a local agent with a shell that forges both
  headers; such an agent can already write your corpus.
- A redaction rule that needs markup or exact whitespace hides its match on the
  page, while a search can still confirm the text is there. Keep secrets out
  of the corpora you expose, or use rules that match the plain text.
- The access log lives under `guest-access/`, is rotated, and is not in
  backups. It can lose about a second of rows in a crash. After a restore onto
  a new host, issue the keys again: key records are not in backups either.
- Guest-typed text (queries, drop titles and notes) is shown only to a browser
  session on the Guests page and is never put in a log line or an event.
