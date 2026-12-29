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
  local out = {}
  for i, e in ipairs(edits) do
    if type(e) ~= "table" or not M.is_range(e.range) or type(e.newText) ~= "string" then
      return nil, "one of its changes makes no sense"
    end
    out[i] = { M.to_region(view, e.range, encoding), (e.newText:gsub("\r\n?", "\n")), i }
  end
  table.sort(out, function(a, b)
    if a[1]:from() ~= b[1]:from() then return a[1]:from() < b[1]:from() end
    if a[1]:to() ~= b[1]:to() then return a[1]:to() < b[1]:to() end
    return a[3] < b[3]
  end)
  for i, e in ipairs(out) do
    if i > 1 and out[i - 1][1]:to() > e[1]:from() then return nil, "its changes overlap" end
    e[3] = nil
  end
  return out
end

return M
