-- All changed files of a repository, their changes, and commits.
local run = require "Remex Git.lib.run"
local stage = require "Remex Git.lib.stage"
local M = {}

local MOST = 8 << 20

-- Shows a patch in a tab, again in the same one if it is still there.
function M.open(window, title, text)
  if text == "" then run.fail("There are no changes") end
  if #text > MOST then run.fail("The changes are too large to show") end
  local view
  for _, v in ipairs(window:views()) do
    if v:is_scratch() and v:name() == title then view = v end
  end
  if view then
    view:set_read_only(false)
    view:erase(remex.region(0, view:size()))
    window:focus_view(view)
  else
    view = window:new_file()
    view:set_scratch(true)
    view:set_name(title)
    view:assign_syntax("Packages/Diff/Diff.sublime-syntax")
    view:settings():set("translate_tabs_to_spaces", false)
  end
  view:insert(0, text)
  view:set_sel(0)
  view:set_read_only(true)
end

-- The repository of the active file, or of the first folder.
local function top_of(window)
  local view = window:active_view()
  local file = view and view:file_name()
  local folder = file and file:match("^(.*/)") or window:folders()[1]
  if not folder then run.fail("There is no file or folder open") end
  return (run.repository(folder))
end

local words = { M = "modified", T = "other type", A = "new", D = "deleted" }

-- The branch, and what is staged or not. A file with some changes staged is in
-- the list twice.
local function status(top)
  local out = run.must(top, {
    "status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=dirty",
  })
  local s = { staged = 0, conflicts = 0 }
  local first, second = {}, {}
  local function add(list, path, mode, is_staged, word)
    local f = { top = top, path = path, name = path:match("[^/]+/?$"), mode = mode }
    f.is_conflict = word == "conflict"
    table.insert(list, { file = f, is_staged = is_staged, word = word })
  end
  for line in out:gmatch("([^%z]*)%z") do
    local x, y, mode, path = line:match("^1 (.)(.) %S+ %S+ (%S+) %S+ %S+ %S+ (.*)$")
    if x then
      -- No mode in the index: a file that is staged as deleted.
      mode = mode ~= "000000" and mode or nil
      if x ~= "." then
        add(first, path, mode, true, words[x])
        s.staged = s.staged + 1
      end
      if y ~= "." then add(second, path, mode, false, words[y]) end
    elseif line:find("^u ") then
      add(second, line:match("^u %S+ %S+ %S+ %S+ %S+ %S+ %S+ %S+ %S+ (.*)$"), "100644", false, "conflict")
      s.conflicts = s.conflicts + 1
    elseif line:find("^%? ") then
      add(second, line:sub(3), nil, false, "new, not in Git")
    elseif line:find("^# branch%.head ") then
      s.branch = line:sub(15)
    end
  end
  s.list = table.move(second, 1, #second, #first + 1, first)
  return s
end

local function items(list)
  local out = {}
  for i, e in ipairs(list) do
    out[i] = { trigger = e.file.path, details = e.word, annotation = e.is_staged and "staged" or "" }
  end
  return out
end

-- Lets the user choose a file to see what has changed.
function M.show(window)
  run.task(function()
    local list = status(top_of(window)).list
    if #list == 0 then run.fail("Nothing has changed") end
    window:show_quick_panel(items(list), function(i)
      if not i then return end
      run.task(function()
        local e = list[i]
        local f = e.file
        if e.is_staged then
          M.open(window, f.path .. " (staged)", stage.staged(f, (run.head(f.top))))
        else
          M.open(window, f.path .. " (not staged)", stage.unstaged(f))
        end
      end)
    end, { placeholder = "Show the changes of a file" })
  end)
end

-- Stages or unstages files until the user leaves the list.
function M.choose(window, selected)
  run.task(function()
    local list = status(top_of(window)).list
    if #list == 0 then run.fail("Nothing has changed") end
    window:show_quick_panel(items(list), function(i)
      if not i then return end
      run.task(function()
        local e = list[i]
        local view = window:find_open_file(e.file.top .. "/" .. e.file.path)
        if not e.is_staged and view and view:is_dirty() then
          run.fail(e.file.name .. " has changes that are not saved")
        end
        if e.is_staged then stage.unstage_file(e.file) else stage.stage_file(e.file) end
        M.choose(window, i)
      end)
    end, { placeholder = "Stage or unstage a file", selected = math.min(selected or 1, #list) })
  end)
end

-- Everything that a commit would have, in one tab.
function M.show_staged(window)
  run.task(function()
    local top = top_of(window)
    local text = run.must(top, run.list("diff-index", "--cached", run.diff, (run.head(top)), "--"))
    if text == "" then run.fail("Nothing is staged") end
    M.open(window, "Staged Changes", text)
  end)
end

-- What was typed as a message but not used yet, for each repository.
local drafts = {}

local function show_problem(window, result)
  local panel = window:create_output_panel("remex_git")
  panel:insert(0, result.stdout .. result.stderr)
  window:run_command("show_panel", { panel = "output.remex_git" })
end

local function commit(window, top, message)
  if not message:find("%S") then run.fail("Without a message nothing is committed") end
  run.alone()
  remex.status_message("Git: Committing…")
  local result = run.git(top, { "commit", "-F", "-" }, { input = message .. "\n", hooks = true })
  if result.code ~= 0 then
    show_problem(window, result)
    run.fail("Nothing was committed: " .. run.reason(result))
  end
  drafts[top] = nil
  remex.status_message("Git: Committed " .. (result.stdout:match("[^\n]+") or ""))
end

function M.commit(window)
  run.task(function()
    local top = top_of(window)
    local s = status(top)
    if s.conflicts > 0 then run.fail("There are files with conflicts") end
    if s.staged == 0 then run.fail("Nothing is staged") end
    local what = ("Commit %d file%s to %s:"):format(s.staged, s.staged > 1 and "s" or "", s.branch or "?")
    window:show_input_panel(what, drafts[top] or "", function(message)
      drafts[top] = message
      run.task(commit, window, top, message)
    end, function(message) drafts[top] = message end)
  end)
end

return M
