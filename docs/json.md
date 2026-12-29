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

### Too large for the memory

Up to 256 MB, a file is changed in place. Of a larger one, or if the result gets much
larger, the result goes to a new file beside it, such as `data.formatted.json` or
`data.min.json`, which then opens. This takes only a few MB of memory, whatever the
size, and the file itself stays as it is. There has to be room for the new file on the
disk.

Until it is complete, its name ends with `.part`. If there is a mistake, or if you
change the text, close the tab or quit, it is deleted. A file that is there already is
never replaced: the next one is `data.formatted 2.json`. The file has to be saved, as
it is read from the disk.

A selection always stays in its file, so it cannot be larger than the limit.

## Settings

**JSON: Settings** in the command palette:

| Setting | |
|---|---|
| `max_size_in_memory` | The largest text that is changed in place, in MB. That may take several times as much memory for a while. The default is `256`. With `0` the result always goes to a new file |
