# CSV

The package **Remex CSV** shows CSV files as a table and lets you work with them
like one. Install it with **Packages: Install**. The colors of the columns are part
of Remex and need no package.

It works in all files with a CSV syntax: with commas, semicolons, tabs or `|`
between the cells. Remex takes the first of tab, `|` and `;` that is in the first
line, or else the comma. **CSV: Choose Delimiter…** is for files where that is wrong.

All commands are in the command palette, where they begin with `CSV:`, and in the
menu **Tools › CSV**.

## Columns

Cells are shown below each other, and numbers at the right edge of their column.
This is only how they look: the file does not change, and has no more blanks when
you copy from it. The status bar shows the number and the name of the column at the
cursor. **Toggle Aligned Columns** shows the text as it is.

Lines are not aligned while they are wrapped, which they are not in CSV files
unless you turn `word_wrap` on.

## Commands

They work on the column of the cursor, or on several with more cursors or a
selection within a row. Each is one step for undo.

| Command | |
|---|---|
| Sort Column Ascending, Descending | Numbers come before text, and `file9` before `file10`. Empty cells are always last. Rows with the same value keep their order. With several cursors, the first column counts most |
| Filter by Column… | Shows only some rows, see below |
| Move Column Left, Right | |
| Add Column Before, After | |
| Delete Column | |
| Select Column, Copy Column | Selects the cells without their quotes, and copies them with them |
| Next Cell, Previous Cell | Selects the cell: Control-Option-Right and -Left, or `ctrl+alt+right` and `ctrl+alt+left` |
| Toggle Header Row | Says whether the first row has names, if that was guessed wrong |

The first row counts as names if it has no number and no empty cell, and none of
its cells comes again below. It stays at the top when you sort. The status bar says
“without the header” then.

Only what has to change does: quotes, blanks, blank lines, line endings and rows
with fewer or more cells stay as they are. Moving a column behind the end of a short
row adds empty cells to it. If a quote is never closed, nobody can tell where the
cells are, so the commands do nothing and name the line.

Lines that begin with `#` are comments and stay in their place. They are rows if they
have as many cells as the others, as in `#id,name` or `# id,name,price`. The sign
is the setting `comment`.

To go through the cells with Tab, add this to your key bindings. Tab does not
insert anything in CSV files then:

```json
{ "keys": ["tab"], "command": "csv_move", "args": {"forward": true},
  "context": [{ "key": "selector", "operand": "text.csv" }] },
{ "keys": ["shift+tab"], "command": "csv_move", "args": {"forward": false},
  "context": [{ "key": "selector", "operand": "text.csv" }] }
```

## Filter

**Filter by Column…** asks what the cells of the column should have:

| | |
|---|---|
| `berlin` | contain it, in large or small letters |
| `!berlin` | do not contain it |
| `=berlin`, `!=berlin` | are exactly this, or are not |
| `>10`, `>=10`, `<10`, `<=10` | are more or less |
| `=` , `!=` | are empty, or are not |

**Filter by Value of This Cell** shows the rows with the same value. Filters of
several columns count together. An empty one goes away.

The other rows are still in the file. A line below the names says which filter is on
and how many rows it shows; **Show All** in it ends the filter, as does **CSV: Show
All Rows**. While rows are hidden, typing, searching and copying leave them alone,
but the commands for columns and sorting change the whole table.

## Large files

Everything works up to 100 MB. A command that takes longer shows how far it is, and
stops without any change if you type meanwhile. In files over 4 MB, only the line of
the cursor makes its columns wider at once. The others are measured when you save.

## Settings

They are in `Remex CSV.sublime-settings`. To change them, make a file with this name
in the folder `User` of your packages:

```json
{
	"align": true,
	"numbers_at_right": true,
	"gap": 2,
	"max_width": 60,
	"comment": "#"
}
```
