-- Places in texts and files as the protocol has them.

local M = {}

-- Servers count columns in units of UTF-16, unless they agree to something else.
local points = { ["utf-8"] = "text_point_utf8", ["utf-16"] = "text_point_utf16", ["utf-32"] = "text_point" }
local columns = { ["utf-8"] = "rowcol_utf8", ["utf-16"] = "rowcol_utf16" }

-- Without blanks around it. One pattern for both ends is slow with many blanks.
function M.trim(s) return s:match("^%s*(.*)"):match("^.*%S") or "" end

function M.to_point(view, position, encoding)
  local row, column = position.line, position.character
  if row >= (1 << 31) then return view:size() end
  -- A column behind the end of a line stands for its end.
  return view[points[encoding]](view, row, math.min(column, 1 << 31), true)
end

function M.to_region(view, range, encoding)
  return remex.region(M.to_point(view, range.start, encoding), M.to_point(view, range["end"], encoding))
end

function M.to_position(view, at, encoding)
  if encoding == "utf-32" then
    local row, column = view:rowcol(at)
    return { line = row, character = column }
  end
  local place = view[columns[encoding]](view, at)
  return { line = place[1], character = place[2] }
end

function M.to_range(view, region, encoding)
  return { start = M.to_position(view, region:from(), encoding), ["end"] = M.to_position(view, region:to(), encoding) }
end

local names = { ["utf-8"] = "utf8", ["utf-16"] = "utf16", ["utf-32"] = "col" }

-- A change that the editor tells of.
function M.to_change(change, encoding)
  local name = names[encoding]
  local place = function(p) return { line = p.row, character = p[name] } end
  return { range = { start = place(change.from), ["end"] = place(change.to) }, text = change.text }
end

function M.is_range(r)
  local is_place = function(p)
    return type(p) == "table" and math.type(p.line) == "integer" and math.type(p.character) == "integer"
  end
  return type(r) == "table" and is_place(r.start) and is_place(r["end"])
end

function M.to_uri(path)
  return "file://" .. path:gsub("[^%w/._~-]", function(c) return ("%%%02X"):format(c:byte()) end)
end

-- Only files have a path. One that goes up again could pretend to be elsewhere.
function M.to_path(uri)
  local path = type(uri) == "string" and uri:match("^file://[^/]*(/.*)$")
  if not path then return nil end
  path = path:gsub("[?#].*$", ""):gsub("%%(%x%x)", function(x) return string.char(tonumber(x, 16)) end)
  return not path:find("\0", 1, true) and not (path .. "/"):find("/%.%.?/") and path or nil
end

-- Edits of a server for a view, as `view:edit` wants them, or what is wrong.
function M.to_edits(view, edits, encoding)
  local list, order, from, to = {}, {}, {}, {}
  for i, e in ipairs(edits) do
    if type(e) ~= "table" or not M.is_range(e.range) or type(e.newText) ~= "string" then
      return nil, "one of its changes makes no sense"
    end
    local region, new = M.to_region(view, e.range, encoding), e.newText
    if new:find("\r", 1, true) then new = new:gsub("\r\n?", "\n") end
    list[i], order[i], from[i], to[i] = { region, new }, i, region:from(), region:to()
  end
  table.sort(order, function(a, b)
    if from[a] ~= from[b] then return from[a] < from[b] end
    if to[a] ~= to[b] then return to[a] < to[b] end
    return a < b
  end)
  local out = {}
  for n, i in ipairs(order) do
    if n > 1 and to[order[n - 1]] > from[i] then return nil, "its changes overlap" end
    out[n] = list[i]
  end
  return out
end

-- The same edits without what stays as it is, so that carets and folds do, too.
-- Some servers send the whole text.
function M.smaller(view, edits)
  local out = {}
  for _, e in ipairs(edits) do
    local region, new = e[1], e[2]
    local old = view:substr(region)
    if old ~= new then
      -- Lines are compared, as this is quick and never cuts a letter.
      local first, from = 1, region:from()
      while true do
        local stop = old:find("\n", first, true)
        if not stop or new:sub(first, stop) ~= old:sub(first, stop) then break end
        from, first = from + utf8.len(old, first, stop), stop + 1
      end
      old, new = old:sub(first), new:sub(first)
      local breaks = {}
      for at in old:gmatch("()\n") do breaks[#breaks + 1] = at end
      local a, b, to = #old, #new, region:to()
      for i = #breaks, 1, -1 do
        local last, size = breaks[i], a - breaks[i] + 1
        if size > b or old:sub(last, a) ~= new:sub(b - size + 1, b) then break end
        if size > 0 then to = to - utf8.len(old, last, a) end
        a, b = last - 1, b - size
      end
      out[#out + 1] = { remex.region(from, to), new:sub(1, b) }
    end
  end
  return out
end

return M
