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
[{ "keys": ["super+shift+u"], "command": "shout", "args": {"mark": "?"} }]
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
- `post_command(view, name, args)` after a command that the user ran. `view` is
  `nil` if there was none.
- With a window: `new_window`, `pre_close_window`.
- `query_completions(view, prefix, points)` returns a list of completions, as in
  a `.sublime-completions` file, and `true` to hide all others.
- `query_context(view, key, operator, operand, match_all)` returns whether a
  condition of a key binding holds, or `nil` if it is not yours.
- `text_command(view, name, args)` returns another name and other arguments to
  run instead.

## Views and windows

Positions count characters from 0. A region is `{a, b}` with the methods
`from`, `to`, `size`, `is_empty`, `contains`, `cover` and `intersects`; make
one with `remex.region(a, b)`.

The methods of views and windows have the names of the API of Sublime Text:
`view:substr`, `view:replace`, `view:insert`, `view:erase`, `view:find_all`,
`view:line`, `view:word`, `view:scope_name`, `view:run_command`,
`window:open_file`, `window:folders` and so on. These differ:

- `view:text()` is the whole text, `view:rowcol(at)` returns two numbers, and
  `view:set_sel(regions)` replaces the selection. No method takes an `edit`.
- `view:edit({ { region, text }, ... })` makes several changes at once. The
  regions are those before all of them, and must not overlap. Unlike `insert`
  and `replace`, it never turns tabs into spaces. It returns `false` if the text is
  read-only.
- `view:settings()` has `get`, `set`, `has`, `erase` and `all`.
- `view:show_popup(html, { at, max_width, max_height, on_navigate, on_hide })`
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
  the numbers in `remex.region_flags`.
- `window:show_quick_panel(items, on_select, { selected, placeholder,
  on_highlight })` counts items from 1, and passes `nil` if nothing was chosen.
- `window:show_input_panel(caption, text, on_done, on_change, on_cancel)`

## Everything else

| Function | |
|---|---|
| `remex.active_window()`, `active_view()`, `windows()`, `new_window()` | |
| `remex.load_settings("Shout.sublime-settings")` | has `get`, `set` and `save` |
| `remex.set_timeout(f, ms)` | runs `f` later |
| `remex.spawn(command, { cwd, input, env }, f)` | runs a program in the background and passes `{code, stdout, stderr}` |
| `remex.ask(text, buttons, f)` | passes the number of the button |
| `remex.file_dialog(options, f)` | |
| `remex.run_command`, `status_message`, `get_clipboard`, `set_clipboard`, `open_url`, `find_resources`, `load_resource`, `encode_value`, `decode_value`, … | as in `sublime` |
| `require "Shout.util"` | loads `Packages/Shout/util.lua` |

A plugin runs on the thread of the editor. One that does not return for 10
seconds is stopped; use `remex.spawn` for work that takes long.
