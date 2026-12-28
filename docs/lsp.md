# Language servers

The package **LSP** connects Remex with [language
servers](https://microsoft.github.io/language-server-protocol/): programs that
know a language and give completions, errors, definitions and more. Install it with
**Tools › Packages › Install**.

It brings no servers, and never downloads one. Install those that you want in the
usual way, so that they are in the `PATH` of your terminal:

| Language | Server |
|---|---|
| Rust | [rust-analyzer](https://rust-analyzer.github.io), such as with `rustup component add rust-analyzer` |
| C, C++, Objective-C | [clangd](https://clangd.llvm.org) |
| Go | [gopls](https://go.dev/gopls/) |
| JavaScript, TypeScript | [typescript-language-server](https://github.com/typescript-language-server/typescript-language-server), which also needs `typescript` |
| Python | [pyright](https://github.com/microsoft/pyright) |

If one is missing, the status bar says so once. After you installed it, use
**LSP: Restart Servers**.

## Remex asks first

Language servers may run code of a project: rust-analyzer, for example, runs its
build scripts. So nothing starts until you agree. When you open a file that has a
server, Remex asks once for the main folder of its project:

- **Allow** starts servers for this folder, now and later.
- **Never in This Folder** is remembered, too.
- **Not Now** asks again after a restart.

The answers are in your settings, as `trusted_folders` and `ignored_folders`. If
all your own projects are in one folder, add it with `/*` at the end:

```json
{ "trusted_folders": ["~/code/*"] }
```

**LSP: Allow Servers in the Folder of This File** takes back an answer and asks
again. Servers never start for your whole home folder.

The main folder is the outermost one with a file such as `Cargo.toml` or
`package.json` in the folder that you opened. Without an opened folder it is the
nearest one.

What a project says about servers does not count: commands only come from the
package and from your own settings, and a program inside of an opened folder is
never started by its name.

## Use

| | Key | Command palette |
|---|---|---|
| Go to the definition | `⌥F12` | LSP: Go to Definition |
| Find all uses | `⌥⇧F12` | LSP: Find References |
| Rename | `⌘K ⌘R` | LSP: Rename Symbol |
| Information and errors at the caret | `⌘K ⌘I` | LSP: Show Information |
| Next and previous problem | `F8`, `⇧F8` | LSP: Next Problem, … |
| All problems | `⌘K ⌘E` | LSP: All Problems |

On Linux and Windows it is Alt for `⌥` and Ctrl for `⌘`. The commands are also in
the menu **Goto › Language Server**. **Go to Type Definition** and **Go to
Implementation** have no keys.

- Completions come while you type. Imports that belong to them are added.
- Errors and warnings are underlined. The status bar shows the one at the caret,
  and the mouse shows all about a word.
- Renaming changes all files of the project at once, or none. Files that are not
  open get a tab and are **not saved**, so you can look at the changes first and
  undo them. **File › Save All** keeps them.

To have the definition on `F12`, add this to your key bindings. Elsewhere the key
does what it always did:

```json
{ "keys": ["f12"], "command": "lsp_goto", "args": {"what": "definition"}, "context": [{ "key": "lsp.running" }] }
```

## Settings

**LSP: Settings** shows all of them with explanations. Give only what is
different, and use **LSP: Restart Servers** afterwards. This changes one server,
turns another off, and adds a third:

```json
{
	"servers": {
		"rust-analyzer": {
			"initialization_options": { "check": { "command": "clippy" } }
		},
		"pyright": { "enabled": false },
		"zls": {
			"command": ["zls"],
			"selector": "source.zig",
			"root_files": ["build.zig"]
		}
	}
}
```

`selector` is a [scope](https://www.sublimetext.com/docs/scope_naming.html): the
command **Show Scope Name** tells the one of a file. Settings of a project do not
change servers.

## If something is wrong

A server that crashes starts again, but not more than three times in three
minutes. The console shows what it said last. With `"log": true` it shows all
messages, which contain your texts.

## What is missing

Fixes and other code actions, formatting, help with parameters, and symbols do not
work yet. A server does not hear of files that other programs change, unless they
are open, or it looks itself. Renaming is refused if a server wants to rename
files, too. Installing or removing any package starts all servers again.
