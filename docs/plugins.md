# Plugins in Lua

A plugin is a file `Packages/<Package>/<name>.lua`. Remex runs it at once and
again whenever the file is saved. **Preferences › Browse Packages…** opens the
folder. Lua (5.4) only starts if there is a plugin, so an editor without
plugins does not pay for it. To share a plugin, see [Packages](packages.md).

```lua
-- Packages/Shout/shout.lua
remex.text_command("shout", function(view, args)
  for _, region in ipairs(view:sel()) do
    view:replace(region, view:substr(region):upper() .. (args.mark or "!"))
  end
end)

remex.on("post_save", { selector = "source.rust" }, function(view)
  remex.spawn({ "rustfmt", view:file_name() }, function(result)
    remex.status_message(result.code == 0 and "Formatted" or result.stderr)
  end)
end)
```

Bind the command like any other, in a `.sublime-keymap`:

```json
[{ "keys": ["primary+shift+u"], "command": "shout", "args": {"mark": "?"} }]
```

Try things out in the console (`ctrl+` `` ` ``), where `view` and `window` are
the active ones.

## Commands

| Function | `run` gets |
|---|---|
| `remex.text_command(name, run, options)` | `view, args` |
| `remex.window_command(name, run, options)` | `window, args` |
| `remex.app_command(name, run, options)` | `args` |

All that a command changes is undone in one step. `options` may have
`is_enabled`, a function with the same arguments, and `selector`, which the
scope at the first cursor has to match (text commands only).

## Events

`remex.on(event, options, f)`; `options` may be left out, or have a `selector`.

- With a view: `new`, `load`, `activated`, `deactivated`, `modified`,
  `selection_modified`, `pre_save`, `post_save`, `pre_close`, `close`, `hover`.
- `modified(view, changes)` gets a list if the options have `changes = true`.
  Each change has `region`, which was replaced, the new `text`, and where the
  region began and ended, `from` and `to`, with `row`, `col`, and the column in
  other units, `utf16` and `utf8`. Each counts in the text that the ones before it
  left. A small file that another program changed is `modified`, while a large
  one gets another `load`, which has no changes.
- `pre_save(view, wait)`: to do something slow before the file is saved, such as
  formatting it, call `wait(ms)`. It returns a function that saves, which you have to
  call later, and one that tells whether the file still waits. Ask that before you
  change the text: after `ms` milliseconds, 1000 if left out, or if the user closes
  the tab, the file is saved anyway. Several plugins can wait. `wait` is `nil` if
  nobody can, as when a plugin or a build saves the file.
- `post_command(view, name, args)` after a command that the user ran. `view` is
  `nil` if there was none.
- With a window: `new_window`, `pre_close_window`.
- `files_changed(files)`: files in opened folders were changed, also by other
  programs. Each has a `path` and a `kind`: `created`, `changed` or `deleted`.
- `pre_rename(old, new, wait)`: the user gives a file or folder another name in the
  side bar. To do something slow before that, call `wait()`: it returns a function
  that renames, which you have to call later. That returns what is wrong, or `nil`.
- `completion_selected(view, contents, show)`: a completion that runs a command
  was selected in the list. `show(html)` shows something about it next to the
  list, now or later. It does nothing if another one is selected by then.
- `query_completions(view, prefix, points, answer)` returns a list of
  completions, as in a `.sublime-completions` file, and `true` to hide all
  others. If it takes longer, return `nil` and call `answer(items, options)`
  later. It does nothing if the list was closed meanwhile, or if there was
  another question. `options` may have `words = false` to hide words of the text,
  `files = false` to hide snippets and completions from files, `dynamic = true`
  to be asked again with each letter, and `ordered = true` to keep the order.
- `query_context(view, key, operator, operand, match_all)` returns whether a
  condition of a key binding holds, or `nil` if it is not yours.
- `text_command(view, name, args)` returns another name and other arguments to
  run instead.
- `unload()`: the plugin is about to be loaded again, or was removed. `exit()`:
  the editor quits.

## Views and windows

Positions count characters from 0. A region is `{a, b}` with the methods
`from`, `to`, `size`, `is_empty`, `contains`, `cover` and `intersects`; make
one with `remex.region(a, b)`.

The methods of views and windows have the names of the API of Sublime Text:
`view:substr`, `view:replace`, `view:insert`, `view:erase`, `view:find_all`,
`view:line`, `view:word`, `view:scope_name`, `view:run_command`,
`window:open_file`, `window:folders` and so on. These differ:

- `view:text()` is the whole text, and `view:encoded()` the same as bytes with the
  encoding and line endings of the file, for the `input` of a program. It is `nil`
  if the encoding lacks a character.
- `view:rowcol(at)` returns two numbers, and
  `view:set_sel(regions)` replaces the selection. No method takes an `edit`.
- `view:edit({ { region, text }, ... })` replaces several regions at once. All
  regions are those before the change, and must not overlap. Outside of a command,
  as when a program has answered, it is still undone in one step. Unlike `insert`
  and `replace`, it never turns tabs into spaces. It returns `false` if the text is
  read-only.
- `view:pipe(command, { cwd, env, limit }, f)` sends the text through a program, such as
  a formatter, and never makes the editor wait, however large the file is. `f` gets
  `{code, stderr, stopped, places, apply}`. Call `apply()` there to change the text: only
  what differs is replaced, at so many `places`, so that cursors, folds and marks stay.
  It returns `false` if that is not possible. `stopped` is `"changed"` if someone changed
  the text meanwhile, and `"late"` if it took more than `limit` milliseconds. `pipe`
  returns a function that stops the program.
- `view:settings()` has `get`, `set`, `has`, `erase` and `all`.
- `view:changes()` lists the changes that the gutter shows: `region` has the
  lines, and is empty where some were deleted. `old` is the text from before.
- `view:show_popup(html, { at, above, max_width, max_height, on_navigate, on_hide })`.
  With `above = true` it leaves the place below the line to completions.
- `view:set_phantoms(key, { { region, html, place, on_navigate }, ... })` shows
  HTML in the text. `place` is `"inline"`, `"below"` or `"block"`. They replace
  the earlier ones with this key; `view:erase_phantoms(key)` removes them.
- `view:set_columns({ separator, quote, widths, right, gap, plain })` shows the
  text as a table, without changing it: each cell begins where its column does,
  also while someone types. `widths` has the width of each column in characters;
  what is wider moves the next cells of its line. `right` lists the columns with
  cells at the right edge, by number from 1. `gap` is the space between columns.
  A separator between `quote`s does not count, nor does one in `plain`, a list of
  `{ region, column }` for cells with line breaks and lines that are no rows. Lines
  that begin in such a region start at that column. A later call only needs what
  has changed, and one without arguments ends it. Wrapped lines and those over
  16 KB have no columns.
- `view:hide_lines(regions)` hides the lines that the regions touch, and shows all
  others; `{}` shows all. One line always stays. Cursors, search and copying skip
  what is hidden, and commands do not change it. Plugins can, and so does undo. If
  a cursor is set into a hidden line, it is shown. `view:hidden_lines()` returns the
  regions.
- `view:add_regions(key, regions, { scope, icon, flags, annotations })`, with
  the numbers in `remex.region_flags`. `annotations` has a text for each region,
  shown at the right end of its line. It is HTML without its tags, so escape `<`
  and `&`.
- `window:new_html_sheet(name, html, { group, transient, on_navigate, on_close })`
  opens a tab with [HTML](#html) and returns a sheet. `sheet:set_contents(html)`
  replaces what it shows and keeps its place, and `sheet:show(id, top)` scrolls to
  an element: only as far as needed, or until it is at the `top`. Otherwise it has
  `set_name`, `close`, `is_valid` and `window`, like a view.
- `window:open_file(path, flags)` adds the numbers in `remex.open_flags`:
  `position` for a path such as `a.txt:3:1`, `transient` for a preview,
  `side_by_side`, `new_view`, and `background` for a tab that is not shown. A file
  of more than 8 MB is read later: `view:is_loading()` tells so, and then there is
  the event `load`.
- `window:show_quick_panel(items, on_select, { selected, placeholder,
  on_highlight })` counts items from 1, and passes `nil` if nothing was chosen.
- `window:show_input_panel(caption, text, on_done, on_change, on_cancel)`

## HTML

Popups, phantoms and sheets show the tags and styles of
[minihtml](https://www.sublimetext.com/docs/minihtml.html). Remex adds:

- `<table>` with `<tr>`, `<th>` and `<td>`, which can have borders, padding and a
  background. Columns are as wide as they need to be, and share the room if there
  is not enough.
- `<ol>` with numbers, `start`, and `list-style-type`, which is also a character in
  quotes
- `<del>` and `text-decoration: line-through`
- `max-width: 100%` for pictures, and `alt` for those that cannot be shown
- `href="#id"`, which scrolls a sheet to an element

Links open in the browser, and those with `subl:` run a command. If the HTML has
text from others, set `on_navigate`: it gets all links instead. Pictures come
from packages (`res://`), the disk (`file://`) and `data:`, never from the web.

## Everything else

| Function | |
|---|---|
| `remex.active_window()`, `active_view()`, `windows()`, `new_window()` | |
| `remex.load_settings("Shout.sublime-settings")` | has `get`, `set` and `save` |
| `remex.set_timeout(f, ms)` | runs `f` later |
| `remex.spawn(command, { cwd, input, env }, f)` | runs a program in the background and passes `{code, stdout, stderr}`. Input and output are bytes that nothing changes. In `env`, `false` removes a variable |
| `remex.start(command, options)` | starts a program that [keeps running](#programs-that-keep-running) |
| `remex.find_program(name, { outside }, f)` | passes the whole path of a program, or `nil`. It is looked up like in your terminal, but not in the folders of the list `outside`. Without `f` it is returned, which can take a moment after the start. Use it for programs that run in an opened folder, as a bare name can lead to one in there |
| `remex.create_file(path)`, `move_file(old, new)` | never replace a file, and create folders that are missing. Tabs follow a file that is moved. They return what is wrong, or `nil` |
| `remex.trash(path)` | moves a file to the trash |
| `remex.ask(text, buttons, f)` | passes the number of the button |
| `remex.file_dialog(options, f)` | |
| `remex.run_command`, `status_message`, `get_clipboard`, `set_clipboard`, `open_url`, `find_resources`, `load_resource`, `encode_value`, `decode_value`, … | as in `sublime` |
| `require "Shout.util"` | loads `Packages/Shout/util.lua` |

In JSON, and wherever the editor gets a table, an empty one is an object. Use
`remex.list()` for an empty list, and `remex.null` for `null` inside of a table.
Empty lists that come from the editor or from JSON stay lists, while `null` in
objects is left out.

### Programs that keep running

```lua
local server = remex.start({ "/usr/bin/some-server" }, {
  cwd = "/tmp",
  env = { LANG = "C" },
  on_output = function(bytes) print(#bytes) end,
  on_error = function(bytes) print("it says " .. bytes) end,
  on_exit = function(code, problem) print(code, problem) end,
})
server:write("hello\n")
```

All options may be left out. `on_output` and `on_error` get the bytes as they
come, so a line or a letter may be split between two calls. `code` is `nil` if
the program was killed or did not start; then `problem` says why.

`write` never waits. It returns `false` if the program has ended, or if more than
64 MB are waiting because it does not read. `close` ends its input. `stop` ends
the program, together with those that it started: none of the functions is called
after that. `is_running` tells whether it is still there. Programs are also
stopped when the editor quits and when the plugin is loaded again.

A command is looked for in the `PATH`, which may have folders that depend on
`cwd`. If a folder of the user is not to be trusted, use `find_program` first. It
only looks in whole paths, and not in the folders in `outside`.

## How it runs

When a plugin is loaded again, nothing of the old one is called any more: no
command, event, timer or other function.

A plugin runs on the thread of the editor. One that does not return for 10
seconds is stopped; use `remex.spawn` or `remex.start` for work that takes long.

## Fast and small

Lua is quick at calling the editor, and at the functions that come with it. Loops
over each character are slow.

- Get a text once with `view:text()` or `view:substr`, instead of many small parts,
  and change it once with `view:edit`.
- Use `string.find`, `gmatch` and `gsub` instead of loops over characters.
  `string.find(text, "\n", at, true)` is the quickest way to the next line.
- Put parts into a list and join them with `table.concat`, as `s = s .. part` copies
  all of `s` each time.
- With `changes = true`, `modified` tells what is new, so that the text does not have
  to be read again.
- Do long work in slices, with a coroutine and `remex.set_timeout`, so that typing goes
  on meanwhile. [Remex JSON](../packages/native/Remex%20JSON/json.lua) does this.
- Each table takes 56 bytes and more. For many thousands of things, lists of numbers
  are much smaller than a table for each.
- Forget what belongs to a view with the event `close`.

Once no plugin has done anything for two seconds, the editor collects the garbage of a
large job, so there is no need to call `collectgarbage`.
