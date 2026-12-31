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
| JavaScript, TypeScript | [typescript](https://www.typescriptlang.org) 7 or later, which has its own. With an older one, [typescript-language-server](https://github.com/typescript-language-server/typescript-language-server) as well |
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
| Fixes and other actions at the caret | `⌘K ⌘.` | LSP: Fixes and Actions |
| Format the file, or what is selected | `⌘K ⌘F` | LSP: Format |
| Symbols in the file | `⌘K ⌘O` | LSP: Symbols in This File |
| Who calls a function | `⌘K ⌘H` | LSP: Show Callers |
| Parameters of the call at the caret | `⌘K ⌘P` | LSP: Show Parameters |
| Information and errors at the caret | `⌘K ⌘I` | LSP: Show Information |
| Next and previous problem | `F8`, `⇧F8` | LSP: Next Problem, … |
| All problems | `⌘K ⌘E` | LSP: All Problems |

On Linux and Windows it is Alt for `⌥` and Ctrl for `⌘`. The commands are also in
the menu **Goto › Language Server**. More of them have no keys: **Go to Type
Definition**, **Go to Implementation**, **Symbols in the Project**, **Show What
This Calls**, **Organize Imports**, **Fix All**, **Expand Selection**, **Run** and
**Open Link**.

- Completions come while you type. Imports that belong to them are added. What the
  selected one does is shown next to the list.
- Errors and warnings are underlined. The status bar shows the one at the caret,
  and the mouse shows all about a word. **Fix…** in there leads to what the server
  can do about it.
- While you type a call, what the function takes is shown above it.
- The other places of the name at the caret are marked.
- Renaming changes all files of the project at once, or none. Files that are not
  open get a tab and are **not saved**, so you can look at the changes first and
  undo them. **File › Save All** keeps them.
- If you rename a file or folder in the side bar, what imports it is changed as
  well. Those files are not saved, either. This needs a server that can do it, such
  as those for Rust and TypeScript.
- Some servers add commands at the end of a line, such as **Run Test** of
  rust-analyzer. A click saves your files and shows the output below. **LSP: Run…**
  lists the same commands, those next to the caret first.
- Links that a server finds are in the popup of the mouse, as **Open …**.
- Some servers know colors, such as in style sheets. A small square shows each one,
  and a click on it offers other ways to write it.
- Some changes also create, rename or delete files. Remex lists those and asks
  first. Deleted files go to the trash. Files outside of the project are never
  changed.

To have the definition on `F12`, add this to your key bindings. Elsewhere the key
does what it always did:

```json
{ "keys": ["f12"], "command": "lsp_goto", "args": {"what": "definition"}, "context": [{ "key": "lsp.running" }] }
```

## Format when saving

This formats files whenever you save them, and sorts their imports before that:

```json
{
	"format_on_save": true,
	"actions_on_save": ["source.organizeImports"]
}
```

`format_on_save` can also be in the settings of a single server, so that it is
only on for its languages. If a server needs longer than a second, the file is
saved as it is, and the status bar says so. **Save All** formats, too, but not a
file that is saved because you close it or leave the window.

## Hints and colors

Two more things are off at first, as they ask the server again after each pause:

- **LSP: Toggle Inlay Hints** shows types and the names of parameters between the
  words. They are not part of the text. Far down in a long file they come once the
  caret is there.
- **LSP: Toggle Colors of the Server** colors names by what they really are, such
  as a parameter, a type, or code that is not compiled.

## Several servers for one file

All of them give completions, information and problems. Only one formats, renames,
and gives hints and colors: the first one that can, by name. To have another one do
it, tell the first what to leave out:

```json
{ "servers": { "pyright": { "except": ["hover", "format"] } } }
```

The settings list all the words for `except`. It also turns off something that you
do not want from a server at all.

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

- A file that you move or rename in another way than in the side bar, such as with
  Finder or the icon in the title bar on the Mac, does not change what imports it.
- Problems are only known for files that are open, unless the server tells about
  others by itself.
- Commands to debug a program are not shown, as Remex has no debugger.
- Formatting while you type, folding by the server, and type hierarchies
- Actions that need a part of another editor say so, and do nothing.
- Installing or removing any package starts all servers again.
