-- Moves changes between the file and the index. Never writes to the file.
local run = require "Remex Git.lib.run"
local patch = require "Remex Git.lib.patch"
local M = {}

-- As much of the file around a change as there is.
local WHOLE = "-U99999999"
-- The editor does not compare larger files, either.
local MOST = 4 << 20

-- What is not staged yet, as a patch.
function M.unstaged(f, option)
  if f.mode then return run.must(f.top, run.list("diff-files", run.diff, option or {}, "--", f.path)) end
  if run.must(f.top, { "ls-files", "-z", "-o", "--exclude-standard", "--", f.path }) ~= f.path .. "\0" then
    run.fail("Git ignores " .. f.name .. ", or knows it with capital letters elsewhere")
  end
  local args = run.list("diff", "--no-index", run.diff, option or {}, "--", "/dev/null", f.path)
  local result = run.git(f.top, args)
  if result.code > 1 or result.code < 0 then run.fail(run.reason(result)) end
  return result.stdout
end

-- What the next commit changes, or with "-R" what takes that back.
function M.staged(f, head, options)
  local args = run.list("diff-index", "--cached", run.diff, options or {}, head, "--", f.path)
  return run.must(f.top, args)
end

local function has_change(text)
  for _, sign in ipairs { "\n@@ ", "\nBinary files ", "\nold mode ", "\nnew file ", "\ndeleted file " } do
    if text:find(sign, 1, true) then return true end
  end
  return false
end

local function check(f)
  if f.is_hidden then run.fail("Git was told to skip changes of " .. f.name) end
end

local function save_first(view)
  if not view:file_name() then run.fail("The text is not in a file yet") end
  if not view:is_dirty() then return end
  run.confirm("Git only sees what is saved. Save the file first?", "Save")
  view:run_command("save")
  if not view:is_valid() or view:is_dirty() then run.fail("The file was not saved") end
end

-- Rows with a caret or something selected.
local function selected(view)
  local rows = {}
  for _, r in ipairs(view:sel()) do
    local first = view:rowcol(r:from())
    local last, column = view:rowcol(r:to())
    if last > first and column == 0 then last = last - 1 end
    for row = first, last do rows[row] = true end
  end
  return rows
end

-- The same, with all of the changes there as the gutter shows them. Git may
-- see two changes in one of them.
local function selected_changes(view)
  local rows = selected(view)
  local more = {}
  for _, c in ipairs(view:changes()) do
    local first = view:rowcol(c.region:from())
    local last = c.region:is_empty() and first or view:rowcol(c.region:to() - 1)
    for row = first, last do
      if rows[row] then
        table.insert(more, { first, last })
        break
      end
    end
  end
  for _, m in ipairs(more) do
    for row = m[1], m[2] do rows[row] = true end
  end
  return rows
end

local function unix(text) return (text:gsub("\r\n", "\n")) end

-- Begins work on single changes: the rows, the file, and how many lines the
-- editor has. The text has to be that of the file, as rows are all that Git
-- and the editor have in common.
local function begin(view, rows_of)
  save_first(view)
  local rows, version, count = rows_of(view), view:change_count(), view:rowcol(view:size()) + 1
  run.alone()
  if view:change_count() ~= version then run.fail("The text was changed meanwhile") end
  local f = run.find(view:file_name())
  check(f)
  if f.is_conflict then run.fail(f.name .. " has conflicts. Stage the whole file when they are solved") end
  if f.mode == "120000" then run.fail(f.name .. " is a link to another file") end
  local file = io.open(view:file_name(), "rb") or run.fail(f.name .. " is not on the disk")
  local is_large = file:seek("end") > MOST
  file:seek("set")
  local text = not is_large and file:read("a")
  file:close()
  if is_large then run.fail(f.name .. " is too large to stage only a part") end
  if unix(text) ~= unix(view:encoded() or "") then
    run.fail("The file on the disk is not the same as the text here")
  end
  return rows, f, count
end

local function parsed(f, text)
  local p = patch.parse(text)
  if p.is_link then run.fail(f.name .. " is a link to another file") end
  if p.is_binary then run.fail("For Git " .. f.name .. " is not text. Stage the whole file") end
  return p
end

local function check_rows(f, rows, count)
  if rows ~= count then
    run.fail("Git stores " .. f.name .. " with other lines, because of a filter. Stage the whole file")
  end
end

local function apply(f, text)
  local result = run.git(f.top, { "apply", "--cached", "-" }, { input = text })
  if result.code ~= 0 then run.fail("Nothing was changed: " .. run.reason(result)) end
end

local function tell(what, f, added, removed)
  local text = ("%s in %s: +%d −%d"):format(what, f.name, added, removed)
  remex.status_message("Git: " .. text)
end

-- Stages the changes at the carets, or with `by_line` only the selected lines.
function M.stage(view, by_line)
  local rows, f, count = begin(view, by_line and selected or selected_changes)
  local p = parsed(f, M.unstaged(f, WHOLE))
  if #p.parts == 0 and not p.is_new then run.fail("Everything in " .. f.name .. " is staged") end
  check_rows(f, p.new_rows, count)
  local text, added, removed = patch.pick(p, "new", rows, by_line)
  if not text then run.fail("Nothing to stage here") end
  apply(f, text)
  tell("Staged", f, added, removed)
end

function M.unstage(view, by_line)
  local rows, f, count = begin(view, selected)
  local nothing = "Nothing of " .. f.name .. " is staged"
  if not f.mode then run.fail(nothing) end
  local later = parsed(f, M.unstaged(f, WHOLE))
  local p = parsed(f, M.staged(f, (run.head(f.top)), { "-R", WHOLE }))
  if #p.parts == 0 and not p.is_deleted then run.fail(nothing) end
  local is_same = #later.parts == 0
  check_rows(f, is_same and p.old_rows or later.new_rows, count)
  if not is_same then rows = patch.back(later, rows) end
  local text, added, removed, gone = patch.pick(p, "old", rows, by_line)
  if not text then run.fail("Nothing is staged here") end
  if not is_same and patch.has_changed(later, gone) then
    run.confirm("Some of these lines were changed after they were staged. "
      .. "Unstaging drops the staged version, which is not in the file.", "Unstage")
  end
  apply(f, text)
  -- The patch goes back, so what comes was removed.
  tell("Unstaged", f, removed, added)
end

function M.stage_file(f)
  run.alone()
  check(f)
  if f.is_conflict then
    run.confirm(f.name .. " had conflicts. Stage it as it is now, as the solution?", "Stage")
  elseif not has_change(M.unstaged(f)) then
    run.fail("Nothing to stage in " .. f.name)
  end
  run.must(f.top, { "add", "-A", "--", f.path })
  remex.status_message("Git: Staged " .. f.name)
end

function M.unstage_file(f)
  run.alone()
  check(f)
  if f.is_conflict then run.fail(f.name .. " has conflicts") end
  local head, is_commit = run.head(f.top)
  if not has_change(M.staged(f, head)) then run.fail("Nothing of " .. f.name .. " is staged") end
  if f.mode and has_change(M.unstaged(f)) then
    run.confirm(f.name .. " was changed after it was staged. "
      .. "Unstaging drops the staged version, which is not in the file.", "Unstage")
  end
  if is_commit then
    run.must(f.top, { "reset", "-q", "HEAD", "--", f.path })
  else
    run.must(f.top, { "rm", "--cached", "-q", "-f", "--", f.path })
  end
  remex.status_message("Git: Unstaged " .. f.name)
end

-- The file of a view, saved.
function M.file(view)
  save_first(view)
  run.alone()
  return run.find(view:file_name())
end

return M
