-- Formats JSON, or puts it into one line. Large files are done in slices, so that
-- the editor stays usable, with a bar that shows how far it is.

local format = require "Remex JSON.lib.format"

local MB = 1 << 20
-- Larger texts would take too much memory, before or after.
local MOST = 256 * MB
-- Seconds that the work may take at once: at first, and then in each slice.
local FIRST, SLICE = 0.03, 0.008
-- How much text is replaced at once, which cannot wait in between.
local PART = 2 * MB

local BLANKS = "[ \n\r\t]+"

local function say(...) remex.status_message("JSON: " .. string.format(...)) end

-- The work for each buffer. A new command takes the place of the last one.
local running = {}

-- Runs `f(pause)`, which has to call `pause(part)` often with how much is done, from
-- 0 to 1. It ends if someone else changes the text while it waits there.
local function run(view, label, f)
  local id, me, shown = view:buffer_id(), { view = view }, nil
  if running[id] and running[id].view:is_valid() then running[id].view:erase_status("json") end
  running[id] = me
  local count, size, stop = view:change_count(), view:size(), os.clock() + FIRST
  local co = coroutine.create(f)
  local function pause(part)
    if os.clock() >= stop then coroutine.yield(part) end
  end
  local function step()
    if running[id] ~= me then return end
    if not view:is_valid() then
      running[id] = nil
      return
    end
    -- The size also changes while the characters of a file on the disk are counted.
    if view:change_count() ~= count or view:size() ~= size then
      running[id] = nil
      view:erase_status("json")
      -- What was replaced already is still the same JSON, and one step for undo.
      view:run_command("glue_marked_undo_groups")
      return say("stopped, because the text has changed")
    end
    local fine, part = coroutine.resume(co, pause)
    if coroutine.status(co) == "dead" then
      running[id] = nil
      if shown then view:erase_status("json") end
      if not fine then error(part, 0) end
      return
    end
    count, size = view:change_count(), view:size()
    local percent = math.floor(part * 100)
    if percent ~= shown then
      -- A message would hide the bar for some seconds.
      if not shown then remex.status_message("") end
      shown = percent
      local full = percent // 5
      view:set_status("json", ("%s %s%s %d%%"):format(label, ("█"):rep(full), ("░"):rep(20 - full), percent))
    end
    remex.set_timeout(function()
      stop = os.clock() + SLICE
      step()
    end, 1)
  end
  step()
end

-- Where a cursor in the text `old` belongs in `new`, which has other blanks: at the
-- same token. Both count characters from the start of these texts.
local function follow(old, new, at)
  local stop = utf8.offset(old, at + 1)
  local before = #old:sub(1, stop - 1):gsub(BLANKS, "")
  local on_token = not old:find("^" .. BLANKS, stop)
  local place = #new + 1
  for from, to in new:gmatch("()[^ \n\r\t]+()") do
    if before < to - from or before == to - from and not on_token then
      place = from + before
      break
    end
    before = before - (to - from)
  end
  return utf8.len(new, 1, place - 1)
end

-- Where a cursor is after the changes.
local function moved(view, edits, at)
  local longer = 0
  for _, e in ipairs(edits) do
    local from, to = e[1][1], e[1][2]
    if at <= from then break end
    if at <= to then return from + longer + follow(view:substr(remex.region(from, to)), e[2], at - from) end
    longer = longer + e.longer
  end
  return at + longer
end

local function change(view, label, indent)
  if view:is_read_only() then return say("this file cannot be changed") end
  if view:size() > MOST then return say("this file is too large, the most is %d MB", MOST // MB) end
  -- What is selected, or all.
  local from, to = 0, view:size()
  -- Only files that stay on the disk have others in the text.
  local first = view:substr(remex.region(0, 1000)):find("\r\n", 1, true) and "\r\n" or "\n"
  local on_disk = to * 4 >= view:settings():get("huge_file_size", 128 * MB)
  local caret = view:sel()[1]
  local selected = caret and not caret:is_empty()
  if selected then
    from, to = caret:from(), caret:to()
    local line = view:line(from):from()
    first = first .. view:substr(remex.region(line, math.min(from, line + 1000))):match("^[ \t]*")
  end

  run(view, label, function(pause)
    -- What was read, what of it was written, and how much longer the result is.
    local read, written, longer = from, from, 0
    local edits = {}
    local problem, rest = format(function(n)
      pause((read - from) / (to - from + 1) * 0.9)
      local start = read
      read = math.min(read + n, to)
      return start < read and view:substr(remex.region(start, read)) or ""
    end, function(new, old, behind)
      -- Bytes that are no text come as this character, and would be lost.
      if on_disk and old:find("\u{FFFD}", 1, true) then return "there are characters that cannot be read" end
      local start = written
      written = read - utf8.len(behind)
      if new ~= old then
        -- Only blanks change, which have one byte each.
        edits[#edits + 1] = { { start, written }, new, longer = #new - #old }
        longer = longer + #new - #old
      end
      if longer > MOST then return "the result would be too large" end
    end, first, indent)

    if problem then
      local at = read - utf8.len(rest)
      view:set_sel(at)
      view:show(at)
      return say("line %d: %s", view:rowcol(at) + 1, problem)
    end
    if #edits == 0 then return say("nothing to change") end
    -- From the end, so that the places of the others stay right.
    pause(0.9)
    -- The cursor may be somewhere else by now.
    local now = view:sel()[1]
    local target = selected and remex.region(from, to + longer) or moved(view, edits, now and now[2] or 0)
    view:run_command("mark_undo_groups_for_gluing")
    local last = #edits
    while last > 0 do
      local i, size = last, #edits[last][2]
      while i > 1 and size < PART do
        i = i - 1
        size = size + #edits[i][2]
      end
      view:edit(table.move(edits, i, last, 1, {}))
      last = i - 1
      if last > 0 then pause(1 - 0.1 * last / #edits) end
    end
    view:set_sel(target)
    view:run_command("glue_marked_undo_groups")
    if not selected then view:show(target) end
    say(indent and "formatted" or "in one line")
  end)
end

remex.text_command("json_format", function(view)
  local settings = view:settings()
  local spaces = settings:get("translate_tabs_to_spaces", false) == true
  change(view, "Formatting", spaces and (" "):rep(settings:get("tab_size", 4)) or "\t")
end)

remex.text_command("json_minify", function(view) change(view, "Minifying") end)
