# Keys and passwords for agents

An agent often needs a key: to deploy, to call an API, to open a database.
Pasted into the chat, the key stays in the saved conversation and goes to
whoever runs the model. With `kb secret` the agent says the *name* of a key, and
the value goes from the password manager to the one program that needs it.

```bash
kb secret ls                                          # which names there are
kb secret run STRIPE_KEY='shop test' -- ./deploy.sh   # use one
kb secret new 'shop webhook'                          # make one and save it
some-tool --print-key | kb secret save 'shop test'    # save one that exists
```

The keys stay in the password manager. kb keeps none of them: not in a file, a
log, an event or its daemon, which has no part in this at all.

## What it does

`kb secret run ENV=NAME[/FIELD] … -- COMMAND` reads each field (`password` when
none is named), starts the command with the values in its environment, and passes
on what the command prints with `[hidden]` in the place of each value. That
covers the value itself, also when it arrives in pieces; its base64, also broken
into lines or inside a longer text; URL-encoded, JSON-escaped, HTML-escaped and
shell-quoted forms; each line of a key with several lines; and each text in a
key that is a JSON file, such as the private key of a service account (lines and
texts shorter than 6 characters are left alone). The exit code is the command's,
and a signal to kb reaches the command. When kb or the command crashes, no core
file is written and the system's collector of crashes is not started, so neither
keeps the key (Linux; not where the core limit of the shell is fixed at 0, which
kb cannot raise).

Let the command read the variable by itself. If a shell has to fill it in, quote
it so that the *inner* shell does: `-- sh -c 'tool --key "$KEY"'`. The value is
then in the arguments of `tool`, which other programs of the machine can read;
prefer a tool that takes the variable or stdin.

The command sees no terminal on its stdout and stderr, because the filter is in
between; its stdin is yours. kb says so when you start it in a terminal. A
program that opens the terminal by itself (`/dev/tty`, as `ssh` does to ask for
a password) still can, and what it writes there is not filtered.

`kb secret new` and `kb secret save` put the value into the `password` of an
entry, read it back to compare, and print only the name. An entry that is there
is left alone unless you add `--replace`.

## What it protects from, and what it does not

It protects from **accidents**: a key that lands in the chat, in a saved
conversation, or with the provider of the model.

It is **not a wall** against an agent that was talked into something:

- An agent that a web page or a document has deceived can use a key it may use,
  and send it somewhere, with a command of its own.
- A program can print a part of a key, a hash, or a form the filter does not
  know, or write it to a file. Nobody hides that.
- While the program runs, other programs of the same user can read its
  environment.
- What the program leaves running in the background keeps the key and passes it
  on, and nobody filters what that prints later. So do not start a terminal
  server such as `tmux`, a build daemon or another agent with `kb secret run`.

So give the agents a vault of their own, with a login that sees only that one,
and keep out of it what must never be lost: bank, mail, the password manager
itself, keys that move real money. If a key was in a chat after all, change it
where it came from; deleting the message is not enough.

## When something is missing

Every failure is one line that says what to do, and never to paste a key.

| Exit | Meaning | What to do |
|---|---|---|
| 115 | not set up: no program, a mistake in `secret.toml`, no such vault | the person looks at the configuration |
| 116 | no login, or it is over | the person runs the command the line names |
| 117 | no answer in time, or no network | what the line says: try again later, or look first |
| 118 | no such entry or field, or two entries of one name | ask the person to create it with exactly this name, and to say when it is done |
| 119 | the entry is there already | another name, or `--replace` |
| 125 | anything else | read the line |
| 126, 127 | the command cannot be started, or is not there | as in a shell |

When the connection or the login ends just after a key was sent (116, 117), the
line says that the key may have been saved and was not checked, or that there may
be two entries of the name now. Then look with `kb secret ls` before anything
else.

With any other code the command was started, and the code is its own.

Agents learn of this at the start of a session: the kb-memory plugin adds the
line that `kb secret ls --hint` prints, for Claude Code, omp and every other
program that runs its `kb-wake.sh`, and only on a machine where the password
manager is installed or `secret.toml` exists.

## Setting it up

1. In the password manager, create a vault for the agents (kb looks for
   `Agents`) and a login for them that sees only that vault and may write to it.
2. Install the program of the password manager (`pass-cli` for Proton Pass) on
   the machine where the agents run, and log in once with the agents' login, not
   with your own account, which would open all your vaults to them. With Proton
   Pass that is an access token for this one vault. Put it in a file of mode 600
   and name the file as `token_file`; kb then logs in by itself. By hand:
   `PROTON_PASS_PERSONAL_ACCESS_TOKEN="$(cat FILE)" pass-cli login`, with the
   same `PROTON_PASS_SESSION_DIR` and `PROTON_PASS_KEY_PROVIDER` as in the next
   step.
3. Write `~/.config/kb/secret.toml` if the defaults do not fit: another vault
   name, a session folder, a token file to log in again by itself. All keys are in
   [configuration.md](configuration.md#secrettoml-keys-and-passwords).
4. Try it: `kb secret new test`, then
   `kb secret run KEY=test -- sh -c 'echo "it is $KEY"'` prints `it is [hidden]`.

With Proton Pass an entry is a login. Its program can change a field only with
the value on the command line, so `--replace` makes a new entry and puts the old
one in the trash; for the same reason it refuses an entry that holds more than a
password, such as a user name or a place in a folder, which would be lost.

## Another password manager

kb is not tied to Proton Pass. What agents type, the filter, the exit codes and
the texts know only a vault, entries and fields. Behind them is one interface,
`Vault` in `crates/kb-cli/src/commands/secret/vault.rs`: is the program there,
list the entries, name the fields of one, read a field, create, replace. Adding
a provider takes:

- one file that implements it, and the line in `mod.rs` that takes it in;
- in `config.rs` its table, the arm that picks it by `provider`, its name in the
  error for an unknown one, and the default if that changes;
- a fake of its program for the tests, and its line in `on_each_provider` in
  `tests.rs`, which runs the same tests against every provider;
- its table in [configuration.md](configuration.md#secrettoml-keys-and-passwords)
  and what is special to it above.

The comment in `vault.rs` says which calls of 1Password's `op` would do the work.
There is no plugin system, and only Proton Pass is built.
