-- Shows who changed lines last, at their ends.
local run = require "Remex Git.lib.run"
local M = {}

local KEY = "remex_git_blame"

-- What is on for a view, by its number: `mode` is "line" for the one with the
-- caret, "file" or "selection".
local shown = {}

local names = { ["\\"] = "\\", ['"'] = '"', a = "\a", b = "\b", f = "\f", n = "\n", r = "\r", t = "\t", v = "\v" }

-- Git puts names with special characters into quotes.
local function unquote(name)
  local inside = name:match('^"(.*)"$')
  if not inside then return name end
  return (inside:gsub("\\(.)(%d?%d?)", function(c, more)
    if c:find("%d") then return string.char(tonumber(c .. more, 8) & 255) end
    return names[c] .. more
  end))
end

-- What is shown of a commit. All that Git tells would stay in memory.
local wanted = { author = true, ["author-mail"] = true, ["author-time"] = true, summary = true, filename = true }

-- Reads the porcelain format: a commit for each row, counted from 0.
local function parse(text)
  local commits, rows, commit, at = {}, {}, nil, 1
  while true do
    local stop = text:find("\n", at, true)
    if not stop then return rows end
    -- The lines of the file itself, which begin with a tab, are not needed.
    if text:byte(at) ~= 9 then
      local line = text:sub(at, stop - 1)
      local id, row = line:match("^(%x+) %d+ (%d+)")
      if id and #id >= 40 then
        commit = commits[id] or { id = id, is_new = not id:find("[^0]") }
        commits[id], rows[tonumber(row) - 1] = commit, commit
      elseif commit then
        local key, value = line:match("^(%S+) (.*)$")
        if wanted[key] then commit[key] = value end
      end
    end
    at = stop + 1
  end
end

local units = { { 365 * 86400, "year" }, { 30 * 86400, "month" }, { 7 * 86400, "week" }, { 86400, "day" },
  { 3600, "hour" }, { 60, "minute" } }

function M.ago(time, now)
  local seconds = now - time
  for _, u in ipairs(units) do
    local n = seconds // u[1]
    if n > 0 then return ("%d %s%s ago"):format(n, u[2], n > 1 and "s" or "") end
  end
  return "just now"
end

local function short(text, most)
  local length = utf8.len(text)
  if not length then return (text:gsub("[\128-\255]", "?"):sub(1, most)) end
  if length <= most then return text end
  return text:sub(1, utf8.offset(text, most) - 1) .. "…"
end

local function describe(commit)
  if commit.is_new then return "Not committed yet" end
  local when = M.ago(tonumber(commit["author-time"]) or 0, os.time())
  return ("%s, %s: %s"):format(short(commit.author or "", 30), when, short(commit.summary or "", 72))
end

-- Asks Git about rows, or all. Text that is not saved counts as well.
local function ask(view, first, last)
  local folder, name = (view:file_name() or run.fail("The text is not in a file yet")):match("^(.*/)([^/]+)$")
  local args, input = { "blame", "--porcelain", "--no-textconv", "--encoding=UTF-8" }, nil
  if first then args = run.list(args, "-L", first + 1 .. "," .. last + 1) end
  if view:is_dirty() then
    input = view:encoded() or run.fail("The encoding of the file lacks some of the characters")
    args = run.list(args, "--contents", "-")
  end
  return parse(run.must(folder, run.list(args, "--", name), { input = input }))
end

-- Finds out with a clear message why there can be nothing to show.
local function check(view)
  local f = run.find(view:file_name())
  if not f.mode then run.fail("Git does not know " .. f.name .. " yet") end
  if f.mode == "120000" then run.fail(f.name .. " is a link to another file") end
  local _, is_commit = run.head(f.top)
  if not is_commit then run.fail("There is no commit yet") end
  return f
end

local function row_of(view) return (view:rowcol(view:sel()[1][2])) end

-- The last row with text. After the last end of a line there is an empty one.
local function last_row(view)
  local row, column = view:rowcol(view:size())
  return column == 0 and row - 1 or row
end

local function draw(view, notes)
  local regions, texts = {}, {}
  for _, n in ipairs(notes) do
    regions[#regions + 1] = remex.region(view:line(view:text_point(n[1], 0)):to())
    texts[#texts + 1] = run.html(describe(n[2]))
  end
  view:add_regions(KEY, regions, { scope = "comment", flags = remex.region_flags.hidden, annotations = texts })
end

local function off(view)
  shown[view.id] = nil
  view:erase_regions(KEY)
end

local update

-- Updates a view, once at a time. Whoever comes meanwhile makes it run again
-- afterwards.
local function refresh(view)
  local s = shown[view.id]
  if not s or not view:is_valid() then return end
  if s.is_busy then
    s.again = true
    return
  end
  s.is_busy, s.again = true, false
  run.task(function()
    local fine, problem = pcall(update, view, s)
    s.is_busy = false
    if shown[view.id] ~= s then return end
    if not fine then
      off(view)
      error(problem, 0)
    end
    if s.again then refresh(view) end
  end)
end

update = function(view, s)
  local version, began = view:change_count(), os.time()
  local first, last
  if s.mode == "line" then
    local row = row_of(view)
    if row > last_row(view) then return view:erase_regions(KEY) end
    if s.known[row] then return draw(view, { { row, s.known[row] } }) end
    first, last = row, row
  elseif s.mode == "selection" then
    first, last = s.first, s.last
  end
  if last_row(view) < 0 then return end
  local rows = ask(view, first, last)
  s.is_slow = os.time() - began > 2
  -- A new edit has asked for another look already.
  if shown[view.id] ~= s or not view:is_valid() or view:change_count() ~= version then return end
  if s.mode == "line" then
    s.known[first] = rows[first]
    if rows[first] and row_of(view) == first then draw(view, { { first, rows[first] } }) end
    return
  end
  local notes, before = {}, nil
  for row = first or 0, last or last_row(view) do
    if rows[row] and rows[row] ~= before then notes[#notes + 1] = { row, rows[row] } end
    before = rows[row]
  end
  draw(view, notes)
end

-- Looks again after a pause, so that typing does not start a program each time.
local function later(view, s, pause)
  s.turn = s.turn + 1
  local turn = s.turn
  remex.set_timeout(function()
    if shown[view.id] == s and s.turn == turn then refresh(view) end
  end, pause)
end

-- Switches a mode on, or off if it is on already.
function M.toggle(view, mode)
  local before = shown[view.id]
  off(view)
  if before and before.mode == mode and mode ~= "selection" then return end
  local s = { mode = mode, known = {}, turn = 0 }
  if mode == "selection" then
    local r = view:sel()[1]
    local column
    s.first = view:rowcol(r:from())
    s.last, column = view:rowcol(r:to())
    if column == 0 and s.last > s.first then s.last = s.last - 1 end
    s.last = math.min(s.last, last_row(view))
    if s.last < s.first then run.fail("There is nothing in this line") end
  end
  check(view)
  if not view:is_valid() then return end
  shown[view.id] = s
  refresh(view)
end

function M.is_on(view) return shown[view.id] ~= nil end
M.off = off

function M.moved(view)
  local s = shown[view.id]
  if not s or s.mode ~= "line" then return end
  local row = row_of(view)
  if row == s.row then return end
  s.row = row
  view:erase_regions(KEY)
  if s.known[row] then refresh(view) else later(view, s, 150) end
end

function M.modified(view)
  local s = shown[view.id]
  if not s then return end
  if s.mode == "selection" then return off(view) end
  s.known = {}
  if s.mode == "line" then view:erase_regions(KEY) end
  -- With a long history the whole file waits until it is saved.
  if s.mode == "line" or not s.is_slow then later(view, s, 700) end
end

function M.saved(view)
  local s = shown[view.id]
  if s and s.mode ~= "selection" then later(view, s, 0) end
end

function M.closed(view) shown[view.id] = nil end

-- A popup with the commit of the line at the caret.
function M.popup(view, open)
  local f = check(view)
  local at, row, version = view:sel()[1][2], row_of(view), view:change_count()
  if row > last_row(view) then run.fail("There is nothing in this line") end
  local commit = ask(view, row, row)[row] or run.fail("Git does not know this line")
  if commit.is_new then run.fail("This line is not committed yet") end
  local message = run.must(f.top, {
    "show", "-s", "--no-show-signature", "--no-notes", "--encoding=UTF-8", "--format=%B", commit.id,
  })
  if not view:is_valid() or view:change_count() ~= version then return end
  local lines = {}
  -- Not `gsub("%s+$", "")`, which takes very long if there are many blanks.
  for line in (message:match("^.*%S") or ""):gmatch("[^\n]+") do lines[#lines + 1] = run.html(line) end
  local time = math.min(tonumber(commit["author-time"]) or 0, 0xffffffff)
  local html = ([[<p><b>%s</b> %s<br>%s, %s</p><p>%s</p>
    <p><a href="show">Show Changes</a> &nbsp; <a href="copy">Copy %s</a></p>]]):format(
    run.html(commit.author or ""), run.html(commit["author-mail"] or ""), os.date("%Y-%m-%d %H:%M", time),
    M.ago(time, os.time()), table.concat(lines, "<br>"), commit.id:sub(1, 10))
  view:show_popup(html, {
    at = at,
    max_width = 640,
    max_height = 400,
    on_navigate = function(href)
      if href == "copy" then
        remex.set_clipboard(commit.id)
        remex.status_message("Git: Copied " .. commit.id)
      elseif href == "show" then
        run.task(function()
          local name = unquote(commit.filename or f.path)
          local args = { "show", "--no-show-signature", "--no-notes", "--encoding=UTF-8", "--format=fuller" }
          open(name .. " in " .. commit.id:sub(1, 10),
            run.must(f.top, run.list(args, run.diff, commit.id, "--", name)))
        end)
      end
      view:hide_popup()
    end,
  })
end

return M
