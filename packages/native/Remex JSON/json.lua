-- Formats JSON, or puts it into one line. Large files are done in slices, so that
-- the editor stays usable, with a bar that shows how far it is. If the result would
-- take too much memory, it goes to a new file.

local format = require "Remex JSON.lib.format"

local MB = 1 << 20
local BOM = "\u{FEFF}"
-- Seconds that the work may take at once: at first, and then in each slice.
local FIRST, SLICE = 0.03, 0.008
-- How much text is replaced at once, which cannot wait in between.
local PART = 2 * MB

local TOO_LARGE = "the result would be too large"
local BLANKS = "[ \n\r\t]+"

local function say(...) remex.status_message("JSON: " .. string.format(...)) end

-- The largest text that is changed in place, as a setting in MB.
local settings, LIMIT = remex.load_settings("Remex JSON.sublime-settings"), 256
local function limit()
  local n = settings:get("max_size_in_memory", LIMIT)
  return (type(n) == "number" and n >= 0 and n or LIMIT) * MB
end

-- The work for each buffer. A new command takes the place of the last one.
local running = {}

local function finish(id, early)
  local job = running[id]
  if not job then return end
  running[id] = nil
  if job.view:is_valid() then job.view:erase_status("json") end
  if early and job.cancel then job.cancel() end
end

local function stop_all()
  for id in pairs(running) do finish(id, true) end
end
remex.on("unload", stop_all)
remex.on("exit", stop_all)

-- Runs `f(pause)`, which has to call `pause(part)` often with how much is done, from
-- 0 to 1. It ends if someone else changes the text while it waits there, and then
-- `cancel` is called, if there is one: it takes back what goes to a file.
local function run(view, label, f, cancel)
  local id, me, shown = view:buffer_id(), { view = view, cancel = cancel }, nil
  finish(id, true)
  running[id] = me
  local count, size, stop = view:change_count(), view:size(), os.clock() + FIRST
  local co = coroutine.create(f)
  local function pause(part)
    if os.clock() >= stop then coroutine.yield(part) end
  end
  local function step()
    if running[id] ~= me then return end
    if not view:is_valid() then return finish(id, true) end
    local changed = view:change_count() ~= count
    -- The size also changes while the characters of a file on the disk are counted.
    -- That does not matter if the text does not come from the editor.
    if changed or not cancel and view:size() ~= size then
      finish(id, true)
      -- What was replaced already is still the same JSON, and one step for undo.
      view:run_command("glue_marked_undo_groups")
      return say("stopped, because %s", changed and "the text has changed" or "the file was still being read")
    end
    local fine, part = coroutine.resume(co, pause)
    if coroutine.status(co) == "dead" then
      finish(id, not fine)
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

local function exists(path)
  local f = io.open(path, "rb")
  return f ~= nil and f:close()
end

-- Creates an empty file beside another one, for a result that is not complete yet.
-- Returns its path and the final one, or nil and what is wrong.
local function new_file(path, mark)
  local folder, name = path:match("^(.*/)([^/]*)$")
  local stem, ending = name:match("^(.+)(%.[^.]*)$")
  for i = 1, 1000 do
    local final = folder .. (stem or name) .. mark .. (i > 1 and " " .. i or "") .. (ending or "")
    local part = final .. ".part"
    if not exists(final) and not exists(part) then
      local problem = remex.create_file(part)
      return not problem and part or nil, problem or final
    end
  end
  return nil, "there are too many files like this"
end

-- The line of a byte in a file, and how many bytes of the line are before it.
local function place(file, at, pause)
  local line, column = 0, 0
  file:seek("set")
  while at > 0 do
    local text = file:read(math.min(at, 1 << 15))
    if not text then break end
    local _, n = text:gsub("\n", "")
    line, column = line + n, n > 0 and #text - text:match("^.*()\n") or column + #text
    at = at - #text
    pause(1)
  end
  return line, column
end

-- Reads the file itself, so that neither it nor the result has to fit into the
-- memory. All bytes stay as they are, also those that are no text.
local function to_file(view, label, indent)
  local path = view:file_name()
  if not path or view:is_dirty() then
    return say("this is too large to be changed in place. Save it, and the result goes to a new file")
  end
  local file, problem = io.open(path, "rb")
  if not file then return say("%s", problem) end
  local part, final = new_file(path, indent and ".formatted" or ".min")
  local out
  if part then out, final = io.open(part, "wb"), final end
  if not out then
    file:close()
    return say("no new file: %s", final)
  end
  local function cancel()
    if io.type(file) == "file" then file:close() end
    if io.type(out) == "file" then out:close() end
    os.remove(part)
  end

  run(view, label, function(pause)
    local size, read, same, failed = math.max(file:seek("end"), 1), 0, true, nil
    file:seek("set")
    local start = file:read(1000) or ""
    if start:sub(1, #BOM) == BOM then
      read = #BOM
      out:write(BOM)
    end
    file:seek("set", read)
    local first = start:find("\r\n", 1, true) and "\r\n" or "\n"
    local wrong, rest = format(function(n)
      pause(math.min(read / size, 1))
      local text, why = file:read(n)
      failed = failed or why
      read = read + #(text or "")
      return text or ""
    end, function(new, old)
      same = same and new == old
      local _, why = out:write(new)
      failed = failed or why
      return failed
    end, first, indent)
    local fine, why = out:close()
    failed = failed or not fine and why

    if failed or wrong or same then
      local line, column
      if wrong and not failed then line, column = place(file, read - #rest, pause) end
      cancel()
      if failed then return say("no new file: %s", failed) end
      if same and not wrong then return say("nothing to change") end
      -- As long as there are only ASCII letters, no line has to be read.
      local at = view:size() == size and read - #rest or view:text_point_utf8(line, column)
      view:set_sel(at)
      view:show(at)
      return say("line %d: %s", line + 1, wrong)
    end
    file:close()
    local problem = remex.move_file(part, final)
    if problem then
      cancel()
      return say("no new file: %s", problem)
    end
    -- Who does something else by now is not to be interrupted.
    local window = view:window() or remex.active_window()
    local here = remex.active_view() == view
    if window then window:open_file(final, here and 0 or remex.open_flags.background) end
    say("the result is in the new file %s", final:match("[^/]*$"))
  end, cancel)
end

local function change(view, label, indent)
  -- What is selected, or all.
  local from, to, most = 0, view:size(), limit()
  -- Only files that stay on the disk have others in the text.
  local first = view:substr(remex.region(0, 1000)):find("\r\n", 1, true) and "\r\n" or "\n"
  local on_disk = to * 4 >= view:settings():get("huge_file_size", 128 * MB)
  local caret = view:sel()[1]
  local selected = caret and not caret:is_empty()
  if selected then
    from, to = caret:from(), caret:to()
    if to - from > most then return say("the selection is larger than “max_size_in_memory” in the settings") end
    local line = view:line(from):from()
    first = first .. view:substr(remex.region(line, math.min(from, line + 1000))):match("^[ \t]*")
  elseif to > most then
    return to_file(view, label, indent)
  elseif view:substr(0) == BOM then
    from = 1
  end
  if view:is_read_only() then return say("this file cannot be changed") end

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
      if longer > most then return TOO_LARGE end
    end, first, indent)

    if problem == TOO_LARGE and not selected then
      -- Once this has ended.
      return remex.set_timeout(function()
        if view:is_valid() then to_file(view, label, indent) end
      end)
    end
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
