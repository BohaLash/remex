-- The commands of this package. Nothing here starts Git by itself: only these
-- commands do, and blame follows the caret where it was switched on.
local run = require "Remex Git.lib.run"
local stage = require "Remex Git.lib.stage"
local blame = require "Remex Git.lib.blame"
local files = require "Remex Git.lib.files"

local function is_file(view) return view:file_name() ~= nil end

-- `what`: "change", "lines" or "file".
remex.text_command("remex_git_stage", function(view, args)
  run.task(function()
    if args.what == "file" then return stage.stage_file(stage.file(view)) end
    stage.stage(view, args.what == "lines")
  end)
end, { is_enabled = is_file })

remex.text_command("remex_git_unstage", function(view, args)
  run.task(function()
    if args.what == "file" then return stage.unstage_file(stage.file(view)) end
    stage.unstage(view, args.what == "lines")
  end)
end, { is_enabled = is_file })

-- `mode`: "line", "file" or "selection".
remex.text_command("remex_git_blame", function(view, args)
  run.task(blame.toggle, view, args.mode or "line")
end, { is_enabled = is_file })

remex.text_command("remex_git_hide_blame", blame.off, { is_enabled = blame.is_on })

remex.text_command("remex_git_show_commit", function(view)
  local window = view:window()
  run.task(blame.popup, view, function(title, text) files.open(window, title, text) end)
end, { is_enabled = is_file })

remex.window_command("remex_git_show_changes", files.show)
remex.window_command("remex_git_choose_files", function(window) files.choose(window) end)
remex.window_command("remex_git_show_staged", files.show_staged)
remex.window_command("remex_git_commit", files.commit)

remex.on("selection_modified", blame.moved)
remex.on("modified", blame.modified)
remex.on("post_save", blame.saved)
remex.on("close", blame.closed)
