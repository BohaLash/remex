-- Errors, warnings and hints of servers, called diagnostics in the protocol.

local html = require "Remex LSP.lib.html"
local text = require "Remex LSP.lib.text"

local M = {}

local flags = remex.region_flags
local plain = flags.no_fill | flags.no_outline
-- By severity
local kinds = {
  { name = "error", scope = "region.redish", flags = plain | flags.squiggly_underline },
  { name = "warning", scope = "region.yellowish", flags = plain | flags.squiggly_underline },
  { name = "info", scope = "region.bluish", flags = plain | flags.squiggly_underline },
  { name = "hint", scope = "region.bluish", flags = plain | flags.stippled_underline },
}

local function kind(problem) return kinds[problem.severity] or kinds[1] end

-- What is in each buffer, in the order of the text. The regions move with it.
local known = {}

local function views_of(view)
  local all = view:clones()
  all[#all + 1] = view
  return all
end

function M.clear(view)
  known[view:buffer_id()] = nil
  for _, v in ipairs(views_of(view)) do
    for i = 1, #kinds do v:erase_regions("lsp_" .. i) end
    v:erase_status("lsp_problem")
  end
end

-- Takes everything anew that the servers of a view said about it.
function M.update(view, path, sessions, underline)
  local list = {}
  for _, s in ipairs(sessions) do
    for _, p in ipairs(s.problems[path] or {}) do
      local region = text.to_region(view, p.range, s.encoding)
      if region:is_empty() then
        -- Something has to be underlined: the letter after it, or before it at
        -- the end of the line.
        local line = view:line(region[1])
        if region[1] < line[2] then region[2] = region[1] + 1 else region[1] = math.max(region[1] - 1, line[1]) end
      end
      list[#list + 1] = { region = region, severity = p.severity, message = tostring(p.message), source = p.source, code = p.code,
        raw = p, session = s }
    end
  end
  M.clear(view)
  table.sort(list, function(a, b) return a.region[1] < b.region[1] end)
  known[view:buffer_id()] = list
  local regions = { {}, {}, {}, {} }
  for _, p in ipairs(list) do
    local of_kind = regions[kinds[p.severity] and p.severity or 1]
    of_kind[#of_kind + 1] = p.region
  end
  for _, v in ipairs(views_of(view)) do
    for i, r in ipairs(regions) do
      if underline and #r > 0 then v:add_regions("lsp_" .. i, r, { scope = kinds[i].scope, flags = kinds[i].flags }) end
    end
    M.show_status(v)
  end
end

-- The text changed; the server will tell more soon.
function M.move(view, changes)
  local list = known[view:buffer_id()]
  if not list or #list == 0 then return end
  for _, c in ipairs(changes) do
    local from, to, more = c.region[1], c.region[2], (utf8.len(c.text) or 0) - c.region:size()
    for _, p in ipairs(list) do
      local region = p.region
      for i = 1, 2 do
        local at = region[i]
        if at >= to and at > from then region[i] = at + more elseif at > from then region[i] = from end
      end
    end
  end
end

function M.at(view, at)
  local out = {}
  for _, p in ipairs(known[view:buffer_id()] or {}) do
    if p.region:contains(at) then out[#out + 1] = p end
  end
  table.sort(out, function(a, b) return (a.severity or 1) < (b.severity or 1) end)
  return out
end

-- Those that a region touches, also only with its end.
function M.touching(view, region)
  local out = {}
  for _, p in ipairs(known[view:buffer_id()] or {}) do
    if p.region:from() <= region:to() and p.region:to() >= region:from() then out[#out + 1] = p end
  end
  return out
end

local function first_line(message) return message:match("^%s*([^\r\n]*)") end

function M.show_status(view)
  local list, p = known[view:buffer_id()], nil
  local caret = list and #list > 0 and view:sel()[1]
  if caret then
    for _, x in ipairs(list) do
      if (not p or (x.severity or 1) < (p.severity or 1)) and x.region:contains(caret[2]) then p = x end
    end
  end
  local now = p and kind(p).name .. ": " .. first_line(p.message) or ""
  if view:get_status("lsp_problem") ~= now then view:set_status("lsp_problem", now) end
end

function M.html(list)
  local out = {}
  for i, p in ipairs(list) do
    local from = {}
    if type(p.source) == "string" then from[1] = p.source end
    if p.code ~= nil and type(p.code) ~= "table" then from[#from + 1] = tostring(p.code) end
    out[i] = '<p><b class="' .. (p.severity == 4 and "info" or kind(p).name) .. '">' .. kind(p).name .. "</b> "
      .. html.plain(p.message:sub(1, 4000)) .. " <i>" .. html.escape(table.concat(from, " ")) .. "</i></p>"
  end
  return table.concat(out)
end

-- The next one from the caret, going around the end.
function M.next(view, forward)
  local list, at = known[view:buffer_id()] or {}, view:sel()[1][2]
  local found = forward and list[1] or list[#list]
  for i = 1, #list do
    local p = list[forward and #list + 1 - i or i]
    if forward and p.region[1] > at or not forward and p.region[1] < at then found = p end
  end
  return found
end

-- All that the servers know, also of files that are not open: a list with the
-- session, the path and the range, and items for a quick panel.
function M.all(sessions)
  local list = {}
  for _, s in pairs(sessions) do
    for path, problems in pairs(s.problems) do
      for _, p in ipairs(problems) do list[#list + 1] = { session = s, path = path, range = p.range, problem = p } end
    end
  end
  table.sort(list, function(a, b)
    local x, y = a.problem.severity or 1, b.problem.severity or 1
    if x ~= y then return x < y end
    if a.path ~= b.path then return a.path < b.path end
    return a.range.start.line < b.range.start.line
  end)
  local items = {}
  for i, l in ipairs(list) do
    local inside = l.path:sub(1, #l.session.root + 1) == l.session.root .. "/"
    items[i] = {
      trigger = first_line(tostring(l.problem.message)), annotation = kind(l.problem).name,
      details = html.escape((inside and l.path:sub(#l.session.root + 2) or l.path) .. ":" .. l.range.start.line + 1),
    }
  end
  return list, items
end

return M
