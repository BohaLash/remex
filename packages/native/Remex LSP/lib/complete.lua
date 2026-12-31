-- Completions, from the question to what a chosen one changes.

local html = require "Remex LSP.lib.html"
local text = require "Remex LSP.lib.text"

-- `inserted` is called with the view after a completion was put into the text.
local M = {}

-- What was offered last, and the question that is not answered yet.
-- A list may still be shown when its server has ended.
local offered, asked = setmetatable({}, { __mode = "k" }), {}
local last = 0

local KINDS = {
  [2] = "function", [3] = "function", [4] = "function", [5] = "variable", [6] = "variable", [7] = "type",
  [8] = "type", [9] = "namespace", [10] = "variable", [12] = "variable", [13] = "type", [14] = "keyword",
  [15] = "snippet", [17] = "navigation", [19] = "navigation", [20] = "variable", [21] = "variable",
  [22] = "type", [25] = "type",
}

local function short(s, most)
  s = tostring(s):gsub("%s+", " ")
  -- There are at least as many bytes as letters.
  if #s <= most then return s end
  return utf8.len(s) and utf8.len(s) > most and s:sub(1, utf8.offset(s, most) - 1) .. "…" or s
end

local function shown(item, id, i)
  local label, filter = text.trim(item.label), item.filterText
  -- What is typed is compared with what the list shows, so that has to fit.
  if type(filter) == "string" and filter:match("^[%w_]") and label:sub(1, #filter) ~= filter then label = filter end
  local more = type(item.labelDetails) == "table" and item.labelDetails or {}
  local note = more.description or item.detail or ""
  -- Functions of one name only differ in what they take.
  if type(more.detail) == "string" and more.detail ~= "" then note = more.detail .. " " .. tostring(note) end
  local about = type(item.documentation) == "table" and item.documentation.value or item.documentation
  return {
    trigger = label:gsub("\t", " "), annotation = short(note, 60), kind = KINDS[item.kind],
    details = type(about) == "string" and html.escape(short(about:match("^%s*([^\n]*)"), 100)) or nil,
    completion_format = "command",
    contents = 'lsp_complete {"id":' .. id .. ',"item":' .. i .. "}",
  }
end

-- Asks a server and gives `answer` what the editor wants.
function M.ask(session, view, prefix, at, answer)
  local can = session.capabilities.completionProvider
  local before = at > 0 and prefix == "" and view:substr({ at - 1, at }) or nil
  local typed
  for _, c in ipairs(type(can) == "table" and can.triggerCharacters or {}) do
    if c == before then typed = c end
  end
  session:cancel(asked[session])
  local context = { triggerKind = typed and 2 or 1, triggerCharacter = typed }
  asked[session] = session:ask("textDocument/completion", view, at, { context = context }, function(result)
    asked[session] = nil
    result = type(result) == "table" and result or {}
    local items = result.items or result
    last = last + 1
    offered[session] = { id = last, items = items, view = view, at = at, prefix = prefix, session = session }
    -- Equal matches are shown in the order of the list.
    local order, keys = {}, {}
    for i, item in ipairs(items) do
      if type(item.label) == "string" then order[#order + 1], keys[i] = i, item.sortText or item.label end
    end
    table.sort(order, function(a, b)
      if keys[a] ~= keys[b] then return keys[a] < keys[b] end
      return a < b
    end)
    local list = {}
    for n, i in ipairs(order) do list[n] = shown(items[i], last, i) end
    answer(list, { words = #list == 0 and not typed, files = not typed, dynamic = result.isIncomplete == true })
  end)
  -- Words of the text make no sense after a dot.
  return typed ~= nil
end

-- Long texts are left to the documentation itself.
local MAX = 2000

local function about(item)
  local documentation = item.documentation
  local detail = type(item.detail) == "string" and item.detail:sub(1, MAX) or ""
  local value = type(documentation) == "table" and documentation.value or documentation
  if type(value) ~= "string" or text.trim(value) == "" then
    -- A short one is in the list already.
    if #detail <= 60 then return "" end
    value = ""
  end
  if #value > MAX then value = value:sub(1, (utf8.offset(value, 0, MAX + 1) or 1) - 1) .. " …" end
  local kind = type(documentation) == "table" and documentation.kind or "plaintext"
  return html.style .. (detail ~= "" and html.code(detail) or "") .. html.contents { kind = kind, value = value }
end

-- Another completion is selected: `show` gets HTML about it. Some servers only
-- tell it for a single one.
local selected = 0
function M.describe(contents, show)
  selected = selected + 1
  local this = selected
  local id, number = contents:match('^lsp_complete {"id":(%d+),"item":(%d+)}$')
  local o
  for _, x in pairs(offered) do
    if x.id == tonumber(id) then o = x end
  end
  local item = o and o.items[tonumber(number)]
  if not item then return end
  local can = o.session.capabilities.completionProvider
  if item.documentation or o.known and o.known[number] or type(can) ~= "table" or not can.resolveProvider then
    return show(about(o.known and o.known[number] or item))
  end
  remex.set_timeout(function()
    if this ~= selected or o.session.state ~= "ready" then return end
    o.session:request("completionItem/resolve", item, function(full)
      if type(full) ~= "table" then return end
      o.known = o.known or {}
      o.known[number] = full
      if this == selected then show(about(full)) end
    end)
  end, 60)
end

function M.forget(session) asked[session] = nil end

-- A tab was closed. There may be thousands of items, so they do not stay.
function M.closed(view)
  for session, o in pairs(offered) do
    if o.view == view then offered[session] = nil end
  end
end

-- What the snippets of the editor do not know: a choice becomes its first one.
local function to_snippet(s)
  return (s:gsub("%${(%d+)|([^}]*)|}", function(n, all) return "${" .. n .. ":" .. all:match("^[^,|]*") .. "}" end))
end

-- Edits elsewhere, such as an import above. What the user did meanwhile further
-- down does not matter.
local function edit_above(o, head, edits)
  if type(edits) ~= "table" or not edits[1] or o.view:substr({ 0, head.size }) ~= head.text then return end
  local list = text.to_edits(o.view, edits, o.session.encoding)
  local above = {}
  for _, e in ipairs(list or {}) do
    if e[1]:to() <= head.size then above[#above + 1] = e end
  end
  if #above > 0 then o.view:edit(above) end
end

-- Puts a completion in place of the word, which the editor has removed.
function M.insert(view, args)
  local o
  for _, x in pairs(offered) do
    if x.id == args.id then o = x end
  end
  local item = o and o.items[args.item]
  if not item then return end
  local start = o.at - utf8.len(o.prefix)
  local before, after, keep = 0, 0, ""
  local new = item.insertText or item.label
  local e = item.textEdit
  local range = type(e) == "table" and (e.range or e.insert)
  if text.is_range(range) and type(e.newText) == "string" then
    new = e.newText
    -- The server means the text as it was, but the line has not changed before
    -- the word, nor after the caret.
    local line = view:line(view:sel()[1][2])
    local function column(position)
      if o.session.encoding == "utf-32" then return position.character end
      local rest = view:substr({ line[1], start }) .. o.prefix .. view:substr({ start, line[2] })
      return M.characters(rest, position.character, o.session.encoding)
    end
    local first = column(range.start) - (start - line[1])
    after = math.max(column(range["end"]) - (o.at - line[1]), 0)
    if first < 0 then before = -first else keep = o.prefix:sub(1, (utf8.offset(o.prefix, first + 1) or 1) - 1) end
  end
  if item.insertTextFormat == 2 then new = to_snippet(new) else new = new:gsub("[\\$]", "\\%0") end
  local can = o.session.capabilities.completionProvider
  local line = view:line(start)[1]
  local head = { size = line, text = view:substr({ 0, line }) }
  if type(item.additionalTextEdits) == "table" then
    edit_above(o, head, item.additionalTextEdits)
  elseif type(can) == "table" and can.resolveProvider and o.session.state == "ready" then
    -- Asked before the server hears of the change, as it is about the old text.
    o.session:request("completionItem/resolve", item, function(full)
      if view:is_valid() then edit_above(o, head, type(full) == "table" and full.additionalTextEdits) end
    end)
  end
  local regions = {}
  for i, r in ipairs(view:sel()) do
    regions[i] = remex.region(r:from() - before, r:to() + after)
  end
  view:set_sel(regions)
  view:run_command("insert_snippet", { contents = keep:gsub("[\\$]", "\\%0") .. new:gsub("\r\n?", "\n") })
  if M.inserted then M.inserted(view) end
end

-- How many characters of a line the units of an encoding are.
function M.characters(line, units, encoding)
  if units <= 0 then return 0 end
  if encoding == "utf-8" then return utf8.len(line, 1, math.min(units, #line)) or 0 end
  -- Only characters of four bytes are two units.
  if not line:find("[\xF0-\xF7]") then return math.min(units, utf8.len(line) or 0) end
  local n = 0
  for _, c in utf8.codes(line) do
    if units <= 0 then break end
    units = units - (c > 0xffff and 2 or 1)
    n = n + 1
  end
  return n
end

return M
