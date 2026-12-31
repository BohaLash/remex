# Markdown preview

Shows Markdown beside the text while you write. Install it with **Packages:
Install** › *Markdown Preview*, see [Packages](packages.md).

**View › Markdown Preview** shows and hides it, and so does `cmd+k`, `v` in a
Markdown file. Each window has one preview. It

- changes as you type, and keeps its place
- shows the part that you work on, and goes along when you use another Markdown file
- colors code like the editor does
- opens links to other files as tabs, those to headings (`#name`) in place, and
  those to the web in the browser

It knows [CommonMark](https://commonmark.org), and what GitHub adds to it: tables,
lists of tasks, struck text and bare links. Footnotes, formulas, diagrams and
boxes such as `[!NOTE]` are shown as plain text.

HTML in the text works as far as Remex can show it. Its styles and scripts are left
out, and links in a document can never run commands of the editor.

Nothing is loaded from the web, so pictures from there are only links. Those on the
disk are shown if the system can read them. A path that begins with `/` may also start
at the folder of the project.

## Settings

**Preferences: Markdown Preview Settings** in the command palette:

| Setting | |
|---|---|
| `follow_cursor` | Shows the part of the preview that belongs to the line of the cursor |
| `style` | More CSS, for instance `"body { font-size: 1.2em }"`, with [what Remex knows of it](plugins.md#html) |
