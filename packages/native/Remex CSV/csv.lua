-- Shows CSV files as a table and changes them like one. The text itself only
-- changes where a command has to change it.

local R = require "Remex CSV.lib.rows"
local jobs = require "Remex CSV.lib.jobs"

local settings = remex.load_settings("Remex CSV.sublime-settings")
-- Larger texts take too long for all commands.
local MOST = 100 * 1000 * 1000
-- From this size on the columns follow changes only when the file is saved.
local LARGE = 4 * 1000 * 1000

-- What is known about each view:
--   count     the state of the text that the rest is about
--   sep, columns, header, widths
--   cells     cells with line breaks and comments: { { from, to }, column }
--   filters   { column, name, query }, in the order they were added
local states = {}
local function state_of(view)
  local s = states[view.id]
  if not s then
    s = { filters = {} }
    states[view.id] = s
  end
  return s
end

local function is_csv(view) return view:match_selector(0, "text.csv") end

local function delimiter(view)
  local own = view:settings():get("csv_delimiter")
  if own then return own end
  local scope = (view:syntax() or {}).scope or ""
  if scope:match("%.semicolon$") then return ";" end
  if scope:match("%.pipe$") then return "|" end
  if scope:match("%.tab$") then return "\t" end
  return R.guess(view:substr(remex.region(0, 20000)))
end

local function say(...) remex.status_message("CSV: " .. string.format(...)) end

-- The whole text with what is needed to read it, or nothing if it is too large.
local function read(view)
  local text = view:size() <= MOST and view:text()
  if not text or #text > MOST then return say("this file is too large, the most is %d MB", MOST // 1000000) end
  local t = { view = view, text = text, sep = delimiter(view), comment = settings:get("comment", "#") }
  t.plain = view:size() == #text
  t.count = R.count(text, t.sep, t.comment)
  t.header = view:settings():get("csv_header")
  if t.header == nil then t.header = R.has_header(text, t.sep, t.comment, t.count) end
  return t
end

local function rows_of(t, strict) return R.rows(t.text, t.sep, t.comment, t.count, strict) end

local function length(t, s) return t.plain and #s or utf8.len(s) end

-- Turns places in the text into positions for the editor. They have to grow.
local function to_positions(t)
  if t.plain then return function(at) return at - 1 end end
  local last, n, text = 1, 0, t.text
  return function(at)
    if at > last then n, last = n + utf8.len(text, last, at - 1), at end
    return n
  end
end

-- The other way around, for some positions in order.
local function to_places(t, positions)
  local out, place, n = {}, 1, 0
  for i, p in ipairs(positions) do
    if t.plain then
      out[i] = p + 1
    else
      place, n = utf8.offset(t.text, p - n + 1, place), p
      out[i] = place
    end
  end
  return out
end

-- Columns

local function set_columns(view, s, cells)
  local right = {}
  for i = 1, #s.widths do
    if s.kinds[i] == "number" and settings:get("numbers_at_right", true) then right[#right + 1] = i end
  end
  view:set_columns { separator = s.sep, quote = '"', gap = settings:get("gap", 2), widths = s.widths,
    right = right, plain = cells and s.cells }
end

local function is_aligned(view)
  local own = view:settings():get("csv_align")
  if own ~= nil then return own end
  return settings:get("align", true)
end

local show_place, filter, refresh, show_all

-- Makes the columns of the row wide enough. Tells whether that changed any.
local function measure(rows, s, most, tab)
  local widths, text, grown = s.widths, rows.text, false
  local from = rows.first
  for i = 1, rows.n do
    local cut = rows.cuts[i]
    local w = cut - from
    if w > (widths[i] or -1) then
      -- Bytes are at least as many as characters.
      local cell = text:sub(from, cut - 1)
      if cell:find("[\t\n\x80-\xFF]") then
        w = 0
        for line in cell:gmatch("[^\n]+") do w = math.max(w, R.width(line, tab)) end
      end
      w = math.min(w, most)
      if w > (widths[i] or -1) then widths[i], grown = w, true end
    end
    from = cut + 1
  end
  return grown
end

-- Looks through the text for the widths of the columns.
local function scan(view)
  local s = state_of(view)
  s.count = view:change_count()
  if view:size() > MOST then return end
  local t = read(view)
  if not t then return end
  jobs.run(view, "columns", nil, function(pause)
    local new = { sep = t.sep, columns = t.count, header = t.header, widths = {}, kinds = {}, cells = {} }
    local most, tab = settings:get("max_width", 60), view:settings():get("tab_size", 4)
    local rows, position, seen = rows_of(t), to_positions(t), 0
    local aligned = is_aligned(view)
    local function show(cells)
      if aligned then set_columns(view, new, cells) else view:set_columns() end
    end
    while rows:next() do
      if rows.kind == "comment" then
        table.insert(new.cells, { { position(rows.first), position(rows.stop) }, 1 })
      elseif rows.kind == "row" then
        seen = seen + 1
        measure(rows, new, most, tab)
        if seen < 1000 and (seen > 1 or not t.header) then
          for i = 1, rows.n do
            if new.kinds[i] ~= "text" then
              local value = R.value(rows:cell(i))
              if value ~= "" then new.kinds[i] = R.number(value, t.sep) and "number" or "text" end
            end
          end
        end
        -- Cells with line breaks.
        if rows.quote < rows.stop and t.text:sub(rows.first, rows.stop):find("\n", 1, true) then
          for i = 1, rows.n do
            local from, cut = rows:from(i), rows.cuts[i]
            local line = t.text:find("\n", from, true)
            if line and line < cut then
              table.insert(new.cells, { { position(from), position(cut) }, i })
            end
          end
        end
      end
      -- What is on the screen first is right before the rest is known.
      if pause() == "first" then show(true) end
    end
    for k, v in pairs(new) do s[k] = v end
    show(true)
    show_place(view)
  end, s.widths ~= nil)
end

-- Brings the columns up to date after a change.
local function follow(view)
  local s = state_of(view)
  if not s.count then return refresh(view) end
  local line = view:line(view:sel()[1][2])
  if s.widths and is_aligned(view) and line:size() < 16000 then
    local rows = R.rows(view:substr(line), s.sep, "")
    if rows:next() and measure(rows, s, settings:get("max_width", 60), view:settings():get("tab_size", 4)) then
      set_columns(view, s)
    end
  end
  if view:size() < LARGE or not s.widths then
    s.due = (s.due or 0) + 1
    local due = s.due
    remex.set_timeout(function()
      if states[view.id] == s and s.due == due and s.count ~= view:change_count() then scan(view) end
    end, view:size() < LARGE and 250 or 2000)
  end
end

function refresh(view)
  if not view or not is_csv(view) then return end
  local s = state_of(view)
  local look = tostring((view:syntax() or {}).path)
  if s.count ~= view:change_count() or s.look ~= look then
    s.look = look
    scan(view)
  end
end

-- The cell at a position

-- The row around a position, and which cell of it is there. Rows with line
-- breaks in them are those that the last look through the text found.
local function row_at(view, at)
  local s = state_of(view)
  local first, last = view:line(at):from(), view:line(at):to()
  local cells = s.cells or {}
  local lo, hi = 1, #cells
  while lo <= hi do
    local mid = (lo + hi) // 2
    if cells[mid][1][2] < first then lo = mid + 1 else hi = mid - 1 end
  end
  local i = lo
  while cells[i] and cells[i][1][1] <= last do
    first = math.min(first, view:line(cells[i][1][1]):from())
    last = math.max(last, view:line(cells[i][1][2]):to())
    i = i + 1
  end
  while lo > 1 and cells[lo - 1][1][2] >= first do
    lo = lo - 1
    first = math.min(first, view:line(cells[lo][1][1]):from())
  end
  local text = view:substr(remex.region(first, last))
  local rows = R.rows(text, s.sep or delimiter(view), settings:get("comment", "#"), s.columns)
  rows.start = first
  if not rows:next() then return nil end
  return rows, rows:at_position(utf8.offset(text, math.min(at, last) - first + 1)), text
end

local function names(view)
  local s = state_of(view)
  if not s.header then return {} end
  if s.names_of == view:change_count() then return s.names end
  local text = view:substr(remex.region(0, 100000))
  local rows, found = R.rows(text, s.sep, settings:get("comment", "#"), s.columns), {}
  while rows:next() do
    if rows.kind == "row" then
      for i = 1, rows.n do found[i] = R.value(rows:cell(i)):gsub("%s+", " ") end
      break
    end
  end
  s.names, s.names_of = found, view:change_count()
  return found
end

local function name_of(view, column)
  local name = names(view)[column] or ""
  return name == "" and "column " .. column or "“" .. name .. "”"
end

function show_place(view)
  local s = states[view.id]
  if not s or not s.columns then return end
  local sel, text = view:sel(), ""
  if #sel == 1 and view:line(sel[1][2]):size() < 16000 then
    local rows, i = row_at(view, sel[1][2])
    if rows and rows.kind == "row" then
      local name = names(view)[i] or ""
      text = "Column " .. i .. (name ~= "" and ": " .. name:sub(1, (utf8.offset(name, 41) or 0) - 1) or "")
    end
  end
  view:set_status("csv_column", text)
end

-- Changes

local pending
remex.text_command("csv_apply", function(view)
  if pending then
    local f = pending
    pending = nil
    f()
  end
end, { is_enabled = function() return pending ~= nil end })

-- Runs `f(t, pause)`, which reads the whole table and returns a function that
-- changes the text. That happens at once at the end, or not at all.
local function change(view, label, f)
  local function is_fixed()
    if view:is_read_only() then return true, say("this file cannot be changed") end
  end
  if is_fixed() then return end
  local t = read(view)
  if not t then return end
  jobs.run(view, "command", label, function(pause)
    local apply = f(t, pause)
    if not apply or is_fixed() then return end
    pending = apply
    view:run_command("csv_apply")
    pending = nil
    refresh(view)
    if #state_of(view).filters > 0 then filter(view) end
  end)
end

local function never_closed(t, rows)
  local _, line = t.text:sub(1, rows.open):gsub("\n", "")
  say("the quote in line %d is never closed, so nothing was done", line + 1)
  return false
end

-- The cells with the ends of the selection: `first` of their row and `offset` in
-- the cell, in bytes. Also all columns that the selections touch, in order.
local function cursors(t, pause)
  local positions, regions = {}, t.view:sel()
  for _, r in ipairs(regions) do
    table.insert(positions, r:from())
    table.insert(positions, r:to())
  end
  local places = to_places(t, positions)
  local found, columns, has = {}, {}, {}
  local rows, i = rows_of(t, true), 1
  while i <= #places and rows:next() do
    local last = 0
    while i <= #places and places[i] < rows.at do
      if rows.kind == "row" then
        local c = rows:at_position(places[i])
        -- Of a selection in one row, all cells.
        for k = i % 2 == 0 and last > 0 and last or c, c do has[k] = true end
        last = i % 2 == 1 and c or 0
        if i % 2 == 0 then
          local offset = math.min(places[i], rows.cuts[c]) - rows:from(c)
          table.insert(found, { first = rows.first, column = c, offset = offset, index = i // 2 })
        end
      else
        last = 0
      end
      i = i + 1
    end
    pause()
  end
  for c in pairs(has) do table.insert(columns, c) end
  table.sort(columns)
  if #columns == 0 then say("the cursor is not in a cell") end
  return columns, found
end

local NOTHING = {}

-- Changes rows one by one. `edit(rows)` returns places and new texts within the
-- row, as `{ from, to, text }` with `to` behind the end. `column_after` tells
-- where the column of a cursor is then, or that it is gone.
local function change_rows(t, pause, found, edit, column_after)
  local rows, position, edits, moved = rows_of(t, true), to_positions(t), {}, 0
  local carets, next_caret = {}, 1
  while rows:next() do
    if rows.open then return never_closed(t, rows) end
    local list = rows.kind == "row" and edit(rows) or NOTHING
    local here = found[next_caret] and found[next_caret].first == rows.first
    local start = here and position(rows.first) + moved
    local parts, from = here and {}, rows.first
    for _, e in ipairs(list) do
      local old = t.text:sub(e[1], e[2] - 1)
      if old ~= e[3] then
        table.insert(edits, { { position(e[1]), position(e[2]) }, e[3] })
        moved = moved + length(t, e[3]) - length(t, old)
        if here then
          table.insert(parts, t.text:sub(from, e[1] - 1))
          table.insert(parts, e[3])
          from = e[2]
        end
      end
    end
    if here then
      local text = table.concat(parts) .. t.text:sub(from, rows.stop - 1)
      local new = R.rows(text, t.sep, "")
      new:next()
      while found[next_caret] and found[next_caret].first == rows.first do
        local c = found[next_caret]
        local column, at = column_after(c.column), 1
        if new.first and column > new.n then
          at = new.cuts[new.n]
        elseif new.first then
          at = math.min(new:from(column) + c.offset, new.cuts[column])
        end
        table.insert(carets, remex.region(start + length(t, text:sub(1, at - 1))))
        next_caret = next_caret + 1
      end
    end
    pause(rows.at / #t.text)
  end
  return function()
    if #edits > 0 then t.view:edit(edits) end
    if #carets > 0 then t.view:set_sel(carets) end
    local filters = state_of(t.view).filters
    for i = #filters, 1, -1 do
      filters[i].column = column_after(filters[i].column, true)
      if not filters[i].column then table.remove(filters, i) end
    end
  end
end

-- Commands

local function command(name, run)
  remex.text_command(name, run, { is_enabled = is_csv })
end

local function plural(n, what) return n .. " " .. what .. (n == 1 and "" or "s") end

command("csv_delete_column", function(view)
  change(view, "Deleting", function(t, pause)
    local columns, found = cursors(t, pause)
    if #columns == 0 then return end
    local gone = {}
    for _, c in ipairs(columns) do gone[c] = true end
    local rest = 0
    for c = 1, t.count do rest = rest + (gone[c] and 0 or 1) end
    if rest == 0 then return say("there is no other column") end
    local apply = change_rows(t, pause, found, function(rows)
      local list, i = {}, 1
      while i <= rows.n do
        if gone[i] then
          local first = i
          while gone[i + 1] and i < rows.n do i = i + 1 end
          -- With the delimiter behind it, or else the one before it.
          if i < rows.n then
            table.insert(list, { rows:from(first), rows:from(i + 1), "" })
          else
            table.insert(list, { first > 1 and rows.cuts[first - 1] or rows.first, rows.stop, "" })
          end
        end
        i = i + 1
      end
      return list
    end, function(column, strict)
      if strict and gone[column] then return nil end
      local before = 0
      for _, c in ipairs(columns) do before = before + (c < column and 1 or 0) end
      return column - before
    end)
    return apply and function()
      apply()
      say("deleted %s", plural(#columns, "column"))
    end
  end)
end)

command("csv_add_column", function(view, args)
  change(view, "Adding", function(t, pause)
    local columns, found = cursors(t, pause)
    if #columns == 0 then return end
    local after = args.after ~= false and 1 or 0
    return change_rows(t, pause, found, function(rows)
      local list = {}
      for _, c in ipairs(columns) do
        -- Rows that end earlier stay as they are.
        local at = c + after
        if at <= rows.n then
          table.insert(list, { rows:from(at), rows:from(at), t.sep })
        elseif at == rows.n + 1 then
          table.insert(list, { rows.stop, rows.stop, t.sep })
        end
      end
      return list
    end, function(column, strict)
      local before = 0
      for _, c in ipairs(columns) do before = before + (c + after <= column and 1 or 0) end
      if strict then return column + before end
      -- Cursors go to the new column.
      return after == 1 and column + before + 1 or column + before - 1
    end)
  end)
end)

command("csv_move_column", function(view, args)
  change(view, "Moving", function(t, pause)
    local columns, found = cursors(t, pause)
    if #columns == 0 then return end
    local right = args.forward ~= false
    -- Which of the old columns each new one is.
    local order, chosen = {}, {}
    for c = 1, math.max(t.count, columns[#columns]) do order[c] = c end
    for _, c in ipairs(columns) do chosen[c] = true end
    local function swap(i, with)
      if chosen[order[i]] and not chosen[order[with]] then order[i], order[with] = order[with], order[i] end
    end
    if right then
      for i = #order - 1, 1, -1 do swap(i, i + 1) end
    else
      for i = 2, #order do swap(i, i - 1) end
    end
    local new, low, high = {}, nil, nil
    for i, c in ipairs(order) do
      new[c] = i
      if i ~= c then low, high = low or i, i end
    end
    if not low then return say("there is no column further to the %s", right and "right" or "left") end
    return change_rows(t, pause, found, function(rows)
      if rows.n < low then return {} end
      local cells, last = {}, low - 1
      for i = low, high do
        if order[i] <= rows.n then last = i end
      end
      for i = low, last do cells[#cells + 1] = rows:cell(order[i]) end
      return { { rows:from(low), rows.cuts[math.min(high, rows.n)], table.concat(cells, t.sep) } }
    end, function(column) return new[column] or column end)
  end)
end)

command("csv_sort", function(view, args)
  change(view, "Sorting", function(t, pause)
    local columns, found = cursors(t, pause)
    if #columns == 0 then return end
    local down = args.reverse == true
    -- `parts` is one table for all rows, as each has a part for each column.
    local rows, first, stop, keys, parts = rows_of(t, true), {}, {}, {}, {}
    local header = t.header
    while rows:next() do
      if rows.open then return never_closed(t, rows) end
      if rows.kind == "row" then
        if header then
          header = false
        else
          for i, c in ipairs(columns) do
            local value = R.value(rows:cell(c))
            local number = value ~= "" and R.number(value, t.sep)
            if value == "" then
              -- At the end, also when the order is turned around.
              parts[i] = down and "\1" or "\4"
            elseif number then
              parts[i] = "\2" .. R.number_key(number)
              -- Longer ones than a float can tell apart.
              if math.type(number) == "integer" and (number > 2 ^ 53 or number < -2 ^ 53) then
                parts[i] = parts[i] .. string.pack(">I8", number ~ math.mininteger)
              end
            else
              parts[i] = "\3" .. R.key(value) .. "\0"
            end
          end
          local n = #first + 1
          first[n], stop[n] = rows.first, rows.stop
          -- Equal ones keep their order, also when it is turned around.
          keys[n] = table.concat(parts) .. string.pack(">I4", down and 0xFFFFFFFF - n or n)
        end
      end
      pause(rows.at / #t.text * 0.5)
    end
    local n = #first
    jobs.sort(keys, pause)
    local order = {}
    for i = 1, n do
      local old = string.unpack(">I4", keys[i], -4)
      if down then order[n + 1 - i] = 0xFFFFFFFF - old else order[i] = old end
    end
    keys = nil
    local low, high = 1, n
    while low <= n and order[low] == low do low = low + 1 end
    while high > low and order[high] == high do high = high - 1 end
    local by = name_of(view, columns[1]) .. (#columns > 1 and " and " .. plural(#columns - 1, "other") or "")
    local note = t.header and ", without the header" or ""
    if low > n then return say("already sorted by %s%s", by, note) end
    -- Rows change places. Line breaks, blank lines and comments between them stay.
    local pieces, carets, wanted = {}, view:sel(), {}
    for _, c in ipairs(found) do
      wanted[c.first] = wanted[c.first] or {}
      table.insert(wanted[c.first], c)
    end
    local position = to_positions(t)
    local at = position(first[low])
    local start = at
    for i = low, high do
      local from = first[order[i]]
      local row = t.text:sub(from, stop[order[i]] - 1)
      for _, c in ipairs(wanted[from] or {}) do
        local cells = R.rows(row, t.sep, "")
        cells:next()
        c.new = at + length(t, row:sub(1, cells:from(c.column) + c.offset - 1))
      end
      local gap = i < high and t.text:sub(stop[i], first[i + 1] - 1) or ""
      pieces[#pieces + 1] = row
      pieces[#pieces + 1] = gap
      at = at + length(t, row) + length(t, gap)
      pause(0.8 + 0.2 * i / high)
    end
    local whole = table.concat(pieces)
    local last = position(stop[high])
    for _, c in ipairs(found) do
      if c.new then carets[c.index] = remex.region(c.new) end
    end
    return function()
      view:edit { { { start, last }, whole } }
      view:set_sel(carets)
      view:show(carets[1])
      say("sorted by %s%s", by, note)
    end
  end)
end)

-- The part of a cell to select: without quotes.
local function inside(text, from, cut)
  local a, b = text:sub(from, cut - 1):match('^ *"().*()" *$')
  if a then return from + a - 1, from + b - 1 end
  return from, cut
end

-- Calls `f(rows, columns)` for all rows that are shown.
local function each_shown(t, pause, f)
  local columns = cursors(t, pause)
  if #columns == 0 then return false end
  local hidden, i = t.view:hidden_lines(), 1
  local rows, position = rows_of(t, true), to_positions(t)
  while rows:next() do
    if rows.open then return never_closed(t, rows) end
    if rows.kind == "row" then
      local at = position(rows.first)
      while hidden[i] and hidden[i][2] <= at do i = i + 1 end
      if not hidden[i] or at < hidden[i][1] then f(rows, columns, position) end
    end
    pause(rows.at / #t.text)
  end
  return true
end

command("csv_select_column", function(view)
  local t = read(view)
  if not t then return end
  jobs.run(view, "command", "Selecting", function(pause)
    local regions = {}
    local done = each_shown(t, pause, function(rows, columns, position)
      for _, c in ipairs(columns) do
        if c <= rows.n then
          local from, to = inside(t.text, rows:from(c), rows.cuts[c])
          regions[#regions + 1] = { position(from), position(to) }
        end
      end
    end)
    if #regions > 200000 then return say("%d cells are too many to select", #regions) end
    if done then view:set_sel(regions) end
  end)
end)

command("csv_copy_column", function(view)
  local t = read(view)
  if not t then return end
  jobs.run(view, "command", "Copying", function(pause)
    local lines = {}
    local done = each_shown(t, pause, function(rows, columns)
      local cells = {}
      for i, c in ipairs(columns) do cells[i] = rows:cell(c) end
      lines[#lines + 1] = table.concat(cells, t.sep)
    end)
    if not done then return end
    remex.set_clipboard(table.concat(lines, "\n") .. "\n")
    say("copied %s", plural(#lines, "cell"))
  end)
end)

-- Goes to the next or the last cell and selects it, so that typing replaces it.
command("csv_move", function(view, args)
  if not state_of(view).count then refresh(view) end
  local new, back = {}, args.forward == false
  local hidden = view:hidden_lines()
  for i, r in ipairs(view:sel()) do
    local rows, c, text = row_at(view, r[2])
    c = (c or 0) + (back and -1 or 1)
    if not rows or rows.kind ~= "row" or c < 1 or c > rows.n then
      -- To the row above or below, past hidden lines and those without cells.
      local line = view:line(r[2])
      local to = back and (rows and rows.start or line:from()) - 1
        or (rows and rows.start + utf8.len(text) or line:to()) + 1
      repeat
        rows = nil
        for _, h in ipairs(hidden) do
          if to >= h[1] and to < h[2] then to = back and h[1] - 1 or h[2] end
        end
        if to < 0 or to >= view:size() then break end
        rows, _, text = row_at(view, to)
        c = back and rows and rows.n or 1
        to = to + (back and -1 or 1)
      until rows and rows.kind == "row"
    end
    if rows then
      local from, cut = inside(text, rows:from(c), rows.cuts[c])
      local start = rows.start + utf8.len(text, 1, from - 1)
      new[i] = remex.region(start, start + utf8.len(text, from, cut - 1))
    else
      new[i] = r
    end
  end
  view:set_sel(new)
  view:show(new[#new])
end)

command("csv_toggle_align", function(view)
  local on = not is_aligned(view)
  view:settings():set("csv_align", on)
  scan(view)
  if on and view:settings():get("word_wrap") == true then
    say("lines that are wrapped have no columns: turn off “word_wrap”")
  end
end)

command("csv_toggle_header", function(view)
  local t = read(view)
  if not t then return end
  view:settings():set("csv_header", not t.header)
  say(t.header and "the first row is data" or "the first row has the names")
  scan(view)
  if #state_of(view).filters > 0 then filter(view) end
end)

local delimiters = { { "Comma", "," }, { "Semicolon", ";" }, { "Tab", "\t" }, { "Pipe", "|" } }
command("csv_set_delimiter", function(view, args)
  local function choose(name, sep)
    local rainbow = view:match_selector(0, "text.csv.rainbow")
    -- The one for commas guesses, so its colors may be others.
    local kind = rainbow and (name == "Comma" and " (Rainbow)" or " (Rainbow, " .. name .. ")")
      or name == "Comma" and "" or " (" .. name .. ")"
    view:settings():set("csv_delimiter", sep)
    view:assign_syntax("Packages/CSV/CSV" .. kind .. ".sublime-syntax")
    -- Those for one delimiter have no settings of their own.
    view:settings():set("word_wrap", false)
    show_all(view)
    scan(view)
  end
  local names, now = {}, 1
  for i, d in ipairs(delimiters) do
    if args.delimiter == d[2] then return choose(d[1], d[2]) end
    names[i] = d[1]
    if d[2] == delimiter(view) then now = i end
  end
  view:window():show_quick_panel(names, function(i)
    if i then choose(delimiters[i][1], delimiters[i][2]) end
  end, { selected = now, placeholder = "What is between the cells" })
end)

-- Filter

local entities = { ["&"] = "&amp;", ["<"] = "&lt;", [">"] = "&gt;" }
local function escape(s) return (s:gsub("[&<>]", entities)) end

-- A function that tells whether a value is wanted.
local function test_of(query, sep)
  local op, wanted = query:match("^([<>!]?=?)(.*)$")
  wanted = R.trim(wanted)
  local low, number = R.lower(wanted), R.number(wanted, sep)
  if op == "" then return function(v) return R.lower(v):find(low, 1, true) ~= nil end end
  if op == "!" then return function(v) return R.lower(v):find(low, 1, true) == nil end end
  local function same(v)
    return R.trim(R.lower(v)) == low or number ~= nil and R.number(v, sep) == number
  end
  if op == "=" then return same end
  if op == "!=" then return function(v) return not same(v) end end
  local key = R.key(wanted)
  return function(v)
    if v == "" then return false end
    local a, b = R.number(v, sep), number
    if b and not a then return false end
    if not b then a, b = R.key(v), key end
    if op == "<" then return a < b elseif op == ">" then return a > b end
    if op == "<=" then return a <= b end
    return a >= b
  end
end

function show_all(view)
  local s = state_of(view)
  s.filters = {}
  jobs.stop(view, "filter")
  view:hide_lines {}
  view:erase_phantoms("csv_filter")
  view:erase_status("csv_filter")
end

-- Shows what the filters are, below the header.
local function show_filters(view, shown, all, at)
  local parts = {}
  for _, f in ipairs(state_of(view).filters) do
    parts[#parts + 1] = escape(f.name) .. " <b>" .. escape(f.query) .. "</b>"
  end
  local html = "<div><b>Filter</b>: " .. table.concat(parts, ", ") .. " — " .. shown .. " of "
    .. plural(all, "row") .. " · <a href='all'>Show All</a></div>"
  view:set_phantoms("csv_filter", { { region = remex.region(at), html = html, place = "block",
    on_navigate = function() show_all(view) end } })
  view:set_status("csv_filter", "Filter: " .. shown .. " of " .. plural(all, "row"))
end

function filter(view)
  local s = state_of(view)
  if #s.filters == 0 then return show_all(view) end
  local t = read(view)
  if not t then return end
  jobs.run(view, "filter", "Filtering", function(pause)
    local tests = {}
    for i, f in ipairs(s.filters) do tests[i] = { f.column, test_of(f.query, t.sep) } end
    local rows, position, hidden = rows_of(t), to_positions(t), {}
    local header, from, shown, all, top = t.header, 1, 0, 0, nil
    while rows:next() do
      local wanted = false
      if rows.kind == "row" then
        wanted = header
        if not header then
          wanted, all = true, all + 1
          for _, test in ipairs(tests) do
            wanted = wanted and test[2](R.value(rows:cell(test[1])))
          end
          if wanted then shown = shown + 1 end
        end
        header = false
      end
      if wanted then
        if from < rows.first then hidden[#hidden + 1] = { position(from), position(rows.first) } end
        top, from = top or position(rows.stop), rows.at
      end
      pause(rows.at / #t.text)
    end
    if from <= #t.text then hidden[#hidden + 1] = { position(from), position(#t.text + 1) } end
    -- Cursors in lines that disappear go up to the last one that stays.
    local sel, moved = view:sel(), false
    for i, r in ipairs(sel) do
      local lo, hi = 1, #hidden
      while lo <= hi do
        local mid = (lo + hi) // 2
        if hidden[mid][2] <= r[2] then lo = mid + 1 else hi = mid - 1 end
      end
      local h = hidden[lo]
      if h and h[1] <= r[2] then
        local at = h[1] > 0 and h[1] - 1 or h[2]
        sel[i], moved = remex.region(at), true
      end
    end
    if moved then view:set_sel(sel) end
    view:hide_lines(hidden)
    show_filters(view, shown, all, top or 0)
  end)
end

-- Sets the filter of a column; an empty one takes it away.
local function set_filter(s, column, name, query)
  for i = #s.filters, 1, -1 do
    if s.filters[i].column == column then table.remove(s.filters, i) end
  end
  if query ~= "" then table.insert(s.filters, { column = column, name = name, query = query }) end
end

command("csv_filter", function(view, args)
  local t = read(view)
  if not t then return end
  local s = state_of(view)
  if not s.count then refresh(view) end
  local row, i = row_at(view, view:sel()[1][2])
  if not row or row.kind ~= "row" then return say("the cursor is not in a cell") end
  local name = (names(view)[i] or "") ~= "" and names(view)[i] or "Column " .. i
  if args.this then args.query = "= " .. R.value(row:cell(i)) end
  if args.query then
    set_filter(s, i, name, args.query)
    return filter(view)
  end
  local before, query = { table.unpack(s.filters) }, ""
  for _, f in ipairs(before) do
    if f.column == i then query = f.query end
  end
  local typed = 0
  view:window():show_input_panel("Show rows where " .. name .. " has:", query, function(text)
    typed = typed + 1
    set_filter(s, i, name, text)
    filter(view)
  end, view:size() < LARGE and function(text)
    typed = typed + 1
    local now = typed
    remex.set_timeout(function()
      if now ~= typed then return end
      set_filter(s, i, name, text)
      filter(view)
    end, 150)
  end or nil, function()
    typed = typed + 1
    s.filters = before
    filter(view)
  end)
end)

remex.text_command("csv_show_all", show_all, {
  is_enabled = function(view) return states[view.id] ~= nil and #states[view.id].filters > 0 end,
})

-- Events

-- Also after a file was read again.
remex.on("load", function(view)
  refresh(view)
  if states[view.id] and #states[view.id].filters > 0 then filter(view) end
end)
remex.on("activated", refresh)
remex.on("close", function(view) states[view.id] = nil end)
remex.on("modified", function(view)
  if is_csv(view) then follow(view) end
end)
remex.on("selection_modified", function(view)
  if is_csv(view) then show_place(view) end
end)
remex.on("post_save", refresh)
remex.on("post_command", function(view, name)
  if not view or not is_csv(view) then
    if view and states[view.id] then
      view:set_columns()
      show_all(view)
      view:erase_status("csv_column")
      states[view.id] = nil
    end
    return
  end
  if name == "undo" or name == "redo" or name == "redo_or_repeat" or name == "soft_undo" or name == "soft_redo" then
    -- Rows may have been elsewhere.
    if #state_of(view).filters > 0 then filter(view) end
  elseif name == "set_file_type" then
    refresh(view)
  end
end)

remex.set_timeout(function()
  for _, window in ipairs(remex.windows()) do
    for group = 0, window:num_groups() - 1 do refresh(window:active_view_in_group(group)) end
  end
end, 0)
