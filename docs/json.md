# JSON

The package **Remex JSON** formats JSON, also in very large files. Install it with
**Packages: Install**. It has two commands, in the command palette and in the menu
**Tools › JSON**:

| Command | |
|---|---|
| **JSON: Format** | One value in each line, with the indentation that the status bar shows. `cmd+k`, `cmd+f` in JSON files, unless a language server there has these keys |
| **JSON: Minify** | All in one line, without blanks |

They change the selected text, or else the whole file, in any kind of file: a new tab
with an answer that you pasted, or JSON in the middle of a log.

Only blanks and line breaks between the tokens change. Numbers, escapes, the order of
names and names that come twice stay as they are, and the cursor stays at its place.
Each command is one step for undo.

Comments and a comma after the last value are fine, as many settings files have them.
A comment that ends with its line keeps the line break also when all else goes into
one line. Several values after each other are fine, too: each begins in a new line, so
that **Minify** makes a log with one value in each line.

If something is wrong, nothing changes. The cursor goes to the first mistake, and the
status bar says what is expected there. This does not replace a validator: names that
come twice, wrong escapes and line breaks in quotes are not reported.

## Large files

What takes longer runs in small steps, and the status bar shows how far it is:

```
Formatting ████████████░░░░░░░░ 61%
```

You can go on working meanwhile. If you change this text, the command stops.

The most are 256 MB, as the new text has to fit into the memory. That is also so for
files that stay on the disk. Those are refused if they have bytes that are no text, as
these would be lost.
