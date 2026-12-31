# Git

Remex marks changed lines in the gutter by itself. The package **Remex Git** adds
who changed a line, and staging and commits. Install it with **Packages: Install**.
It uses the program `git`, which has to be installed.

The commands are in the command palette under *Git*, and the most used ones in
the context menu of the text.

## Stage single changes

| Command | |
|---|---|
| **Stage Change** | The changes at the carets, as the gutter shows them |
| **Stage Selected Lines** | Only the selected lines of them |
| **Unstage Change**, **Unstage Selected Lines** | Take them back out of the next commit |
| **Stage File**, **Unstage File** | All of the file, with its mode |
| **Stage or Unstage Files…** | Lists all changed files. The list stays open |
| **Show Changes…** | Lists them to see what changed |
| **Show Staged Changes** | What the next commit has |
| **Commit…** | Asks for a message in one line, and commits what is staged |

If some lines replace others, the first new line belongs to the first old one and
so on. Further old lines belong to the last new one. *Stage Selected Lines* takes
a new line together with its old ones.

The gutter compares with what is staged, so staged changes disappear from it. To
see them until the commit, set `"git_diff_target": "head"`. *Unstage Change* works
in lines that are staged, whether the gutter shows them or not.

### What it does not do

- It never writes to your files. Git only sees what is saved, so it asks before
  it saves an edited file.
- It asks before it drops a staged version that is not in the file any more.
- Links, files that are not text, files over 4 MB, and files that a filter stores
  with other lines, such as those of Git LFS, can only be staged as a whole. Files
  that an editor shows with other lines than Git, as they have a single `\r`
  somewhere, too.
- It does not discard changes, push or pull. It does not get missing objects of a
  partial clone from the server.

## Blame

| Command | |
|---|---|
| **Blame Line** | Shows at the end of the line who changed it last, when and why. It follows the caret until you run the command again |
| **Blame File** | The same for the whole file, in the first line of each group of lines from one commit |
| **Blame Selected Lines** | The same for the selected lines, until the text is edited |
| **Hide Blame** | |
| **Show Commit of Line** | Shows the whole message, and leads to the changes |

Edits count although they are not saved. After an edit it looks again as soon as
you pause; with a long history, *Blame File* does so when the file is saved.

## Keys

There are none to begin with. For example, in **Preferences › Key Bindings**:

```json
[
	{ "keys": ["primary+k", "primary+s"], "command": "remex_git_stage", "args": { "what": "change" } },
	{ "keys": ["primary+k", "primary+i"], "command": "remex_git_blame", "args": { "mode": "line" } }
]
```

`what` is `change`, `lines` or `file`, also for `remex_git_unstage`. `mode` is
`line`, `selection` or `file`.

## Repositories of others

The settings of a repository can name programs that Git runs. The package never
runs Git when a file or folder is opened, only for its commands and while blame is
on. It switches off hooks, monitors, pagers, and programs for comparing and for
servers. These are left:

- **Clean filters**, such as Git LFS. What Git stores depends on them. A filter
  runs when its files are compared, staged or blamed.
- **Hooks and signatures** for **Commit…**, as in the terminal.

So look at `.git/config` first if you got a folder with its `.git` from somebody
you do not trust. A repository that you cloned has none of their settings.
