-- Turns Markdown into HTML: CommonMark, and what GitHub adds to it (tables,
-- lists of tasks, struck text and bare links). The two steps are those of
-- the reference implementation: first the blocks, line by line, and then the
-- text in them.
local entities = require "Remex Markdown Preview.entities"
local clean = require "Remex Markdown Preview.clean"

local M = {}

local byte, sub, find, match, rep = string.byte, string.sub, string.find, string.match, string.rep
local TAB, SPACE = 9, 32

local special = { ["&"] = "&amp;", ["<"] = "&lt;", [">"] = "&gt;", ['"'] = "&quot;" }
local function escape(s) return (s:gsub('[&<>"]', special)) end
M.escape = escape

local function entity(s)
  local name = match(s, "^&(%w+);$")
  if name then return entities[name] end
  local code = match(s, "^&#(%d%d?%d?%d?%d?%d?%d?);$")
  code = code and tonumber(code) or tonumber(match(s, "^&#[xX](%x%x?%x?%x?%x?%x?);$") or "", 16)
  if not code then return nil end
  local bad = code == 0 or code > 0x10FFFF or (code >= 0xD800 and code < 0xE000)
  return utf8.char(bad and 0xFFFD or code)
end

-- Replaces entities, but not escapes.
local function decode(s)
  return (s:gsub("&#?%w+;", entity))
end
M.decode = decode

-- Without blanks around it. `(.-)%s*$` would try every blank in the text, which
-- takes minutes if there are many.
local function trim(s) return match(s, "^%s*(.*%S)") or "" end

local ESCAPABLE = "[!-/:-@[-`{-~]"

local function unescape(s)
  if not find(s, "[\\&]") then return s end
  local out, at = {}, 1
  while at <= #s do
    local c = sub(s, at, at)
    if c == "\\" and match(s, "^" .. ESCAPABLE, at + 1) then
      out[#out + 1] = sub(s, at + 1, at + 1)
      at = at + 2
    else
      local e = c == "&" and match(s, "^&#?%w+;", at)
      out[#out + 1] = e and (entity(e) or e) or c
      at = at + (e and #e or 1)
    end
  end
  return table.concat(out)
end

local function encode_url(s)
  s = s:gsub("%%(%x?%x?)", function(x) return (#x == 2 and "%" or "%25") .. x end)
  return (s:gsub("[^%w;/?:@&=+$,%-_.!~*'()#%%]", function(c) return ("%%%02X"):format(byte(c)) end))
end

-- Small letters, also of the Latin, Greek and Cyrillic alphabets.
local function lower(s)
  s = s:lower()
  if not find(s, "[\195\206\207\208]") then return s end
  return (s:gsub("[\195\206\208][\128-\191]", function(x)
    local c = utf8.codepoint(x)
    if c >= 0xC0 and c <= 0xDE and c ~= 0xD7 or c >= 0x391 and c <= 0x3A9 or c >= 0x410 and c <= 0x42F then
      return utf8.char(c + 32)
    end
    return c >= 0x400 and c <= 0x40F and utf8.char(c + 80) or x
  end))
end

-- Blocks

-- Which blocks have lines of text, and which have other blocks.
local has_lines = { paragraph = true, code = true, html = true, table = true }
local has_blocks = { document = true, quote = true, list = true, item = true }

-- For all that have none. Nothing is ever put into it.
local NOTHING = {}

local function new_node(t, line)
  return {
    t = t, open = true, line = line, children = has_blocks[t] and {} or NOTHING, text = has_lines[t] and {} or NOTHING,
  }
end

local Blocks = {}
Blocks.__index = Blocks

local function can_contain(parent, child)
  if parent == "list" then return child == "item" end
  return (parent == "document" or parent == "quote" or parent == "item") and child ~= "item"
end

local function is_blank_at(c) return c == SPACE or c == TAB end

function Blocks:advance(count, columns)
  while count > 0 do
    local c = byte(self.text, self.at)
    if not c then break end
    if c == TAB then
      local to_tab = 4 - self.column % 4
      if columns then
        self.in_tab = to_tab > count
        local by = math.min(count, to_tab)
        self.column = self.column + by
        self.at = self.at + (self.in_tab and 0 or 1)
        count = count - by
      else
        self.in_tab = false
        self.column, self.at, count = self.column + to_tab, self.at + 1, count - 1
      end
    else
      self.in_tab = false
      self.column, self.at, count = self.column + 1, self.at + 1, count - 1
    end
  end
end

-- Finds the first character of the line that is not blank.
function Blocks:look()
  local text, at, column = self.text, self.at, self.column
  while true do
    local c = byte(text, at)
    if c == SPACE then
      at, column = at + 1, column + 1
    elseif c == TAB then
      at, column = at + 1, column + 4 - column % 4
    else
      self.blank = c == nil
      break
    end
  end
  self.next, self.next_column = at, column
  self.indent = column - self.column
end

function Blocks:skip_blanks()
  self.at, self.column, self.in_tab = self.next, self.next_column, false
end

function Blocks:add_line()
  local text = sub(self.text, self.at)
  if self.in_tab then
    text = rep(" ", 4 - self.column % 4) .. sub(text, 2)
  end
  local lines = self.tip.text
  lines[#lines + 1] = text
  -- Where each line of code comes from.
  if self.tip.t == "code" then self.tip.last = self.line end
end

function Blocks:add_child(t)
  while not can_contain(self.tip.t, t) do self:finalize(self.tip) end
  local node = new_node(t, self.line)
  node.parent = self.tip
  table.insert(self.tip.children, node)
  self.tip = node
  return node
end

function Blocks:close_unmatched()
  if self.all_closed then return end
  while self.old_tip ~= self.last_matched do
    local parent = self.old_tip.parent
    self:finalize(self.old_tip)
    self.old_tip = parent
  end
  self.all_closed = true
end

-- Takes definitions of links from the beginning of a paragraph.
function Blocks:take_references(node)
  if byte(node.text[1] or "") ~= 91 then return #node.text > 0 end
  local text = table.concat(node.text, "\n")
  local found = false
  while byte(text) == 91 do
    local rest = M.reference(text, self.references)
    if not rest then break end
    text, found = rest, true
  end
  if found then
    local lines = {}
    for l in (text .. "\n"):gmatch("(.-)\n") do lines[#lines + 1] = l end
    if match(text, "^%s*$") then lines = {} end
    node.line = node.line + #node.text - #lines
    node.text = lines
  end
  return #node.text > 0
end

local function ends_blank(node)
  while node do
    if node.last_blank then return true end
    if node.t ~= "list" and node.t ~= "item" then return false end
    node = node.children[#node.children]
  end
  return false
end

local finalizers = {}

function finalizers.paragraph(self, node)
  if not self:take_references(node) then
    local all = node.parent.children
    for i = #all, 1, -1 do
      if all[i] == node then table.remove(all, i) end
    end
  end
end

function finalizers.code(_, node)
  if node.fence then
    node.info = unescape(trim(table.remove(node.text, 1) or ""))
    node.first = node.line + 1
  else
    while #node.text > 0 and match(node.text[#node.text], "^[ \t]*$") do table.remove(node.text) end
    node.first = node.line
  end
end

function finalizers.html(_, node)
  while #node.text > 0 and match(node.text[#node.text], "^[ \t]*$") do table.remove(node.text) end
end

function finalizers.list(_, node)
  node.tight = true
  for i, item in ipairs(node.children) do
    local last = i == #node.children
    if ends_blank(item) and not last then node.tight = false end
    for j, child in ipairs(item.children) do
      if ends_blank(child) and not (last and j == #item.children) then node.tight = false end
    end
  end
end

function Blocks:finalize(node)
  node.open = false
  local f = finalizers[node.t]
  if f then f(self, node) end
  self.tip = node.parent
end

-- Does a block go on in this line? 0 is yes, 1 no, and 2 that the line is done.
local continue = {}
function continue.document() return 0 end
continue.list = continue.document
function continue.heading() return 1 end
continue.rule = continue.heading

function continue.quote(self)
  if self.indent < 4 and byte(self.text, self.next) == 62 then
    self:skip_blanks()
    self:advance(1)
    if is_blank_at(byte(self.text, self.at)) then self:advance(1, true) end
    return 0
  end
  return 1
end

function continue.item(self, node)
  local width = node.data.offset + node.data.padding
  if self.blank then
    if #node.children == 0 then return 1 end
    self:skip_blanks()
  elseif self.indent >= width then
    self:advance(width, true)
  else
    return 1
  end
  return 0
end

function continue.code(self, node)
  if node.fence then
    local close = self.indent < 4 and match(self.text, "^(" .. node.fence .. "+)[ \t]*$", self.next)
    if close and #close >= node.fence_length then
      self:finalize(node)
      return 2
    end
    local n = node.fence_offset
    while n > 0 and is_blank_at(byte(self.text, self.at)) do
      self:advance(1, true)
      n = n - 1
    end
  elseif self.indent >= 4 then
    self:advance(4, true)
  elseif self.blank then
    self:skip_blanks()
  else
    return 1
  end
  return 0
end

function continue.html(self, node)
  return self.blank and node.kind >= 6 and 1 or 0
end

function continue.paragraph(self) return self.blank and 1 or 0 end
continue.table = continue.paragraph

local function set(names)
  local out = {}
  for name in names:gmatch("%S+") do out[name] = true end
  return out
end

local html_blocks = set [[address article aside base basefont blockquote body caption center col colgroup dd
  details dialog dir div dl dt fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head
  header hr html iframe legend li link main menu menuitem nav noframes ol optgroup option p param search
  section summary table tbody td tfoot th thead title tr track ul]]
local html_raw = set "script pre style textarea"

-- The end of a tag or comment that begins at a position, or nil.
local function html_tag(s, at)
  local e = match(s, "^</%a[%w%-]*%s*>()", at)
  if e then return e end
  local p = match(s, "^<%a[%w%-]*()", at)
  if p then
    while true do
      local q = match(s, "^%s+[%a_:][%w_.:%-]*()", p)
      if not q then break end
      p = q
      local v = match(s, "^%s*=%s*()", p)
      if v then
        p = match(s, "^'[^']*'()", v) or match(s, '^"[^"]*"()', v) or match(s, "^[^%s\"'=<>`]+()", v)
        if not p then return nil end
      end
    end
    return match(s, "^%s*/?>()", p)
  end
  e = match(s, "^<!%-%-%-?>()", at)
  if e then return e end
  for _, pair in ipairs { { "<!--", "-->" }, { "<?", "?>" }, { "<![CDATA[", "]]>" } } do
    if sub(s, at, at + #pair[1] - 1) == pair[1] then
      local _, to = find(s, pair[2], at + #pair[1], true)
      return to and to + 1
    end
  end
  return match(s, "^<!%a[^>]*>()", at)
end

-- The kind of block that some HTML begins, as in the specification.
local function html_kind(s, after_text)
  local name = (match(s, "^<(%a+)") or ""):lower()
  if html_raw[name] and match(s, "^<%a+[%s>]") or html_raw[match(s:lower(), "^<(%a+)$") or ""] then return 1 end
  if sub(s, 1, 4) == "<!--" then return 2 end
  if sub(s, 1, 2) == "<?" then return 3 end
  if match(s, "^<!%a") then return 4 end
  if sub(s, 1, 9) == "<![CDATA[" then return 5 end
  local tag, after = match(s, "^</?(%a%w*)(.?.?)")
  if tag and html_blocks[tag:lower()] and (match(after, "^[%s>]") or after == "" or after == "/>") then return 6 end
  if not after_text and match(s, "^</?%a") then
    local e = html_tag(s, 1)
    if e and match(s, "^%s*$", e) then return 7 end
  end
end

local html_ends = { nil, "-->", "?>", ">", "]]>" }
local function html_ends_in(s, kind)
  if kind == 1 then
    s = s:lower()
    for name in pairs(html_raw) do
      if find(s, "</" .. name .. ">", 1, true) then return true end
    end
    return false
  end
  return kind < 6 and find(s, html_ends[kind], 1, true) ~= nil
end

local function list_marker(self, container)
  if self.indent >= 4 or not find(self.text, "^[*+%d-]", self.next) then return nil end
  local rest = sub(self.text, self.next)
  local data = { offset = self.indent }
  local marker = match(rest, "^[*+-]")
  if marker then
    data.mark = marker
  else
    local number, mark = match(rest, "^(%d+)([.)])")
    if not number or #number > 9 or (container.t == "paragraph" and tonumber(number) ~= 1) then return nil end
    marker, data.mark, data.start = number .. mark, mark, tonumber(number)
  end
  local after = byte(rest, #marker + 1)
  if after and not is_blank_at(after) then return nil end
  -- An empty item does not end a paragraph.
  if container.t == "paragraph" and match(rest, "^%s*$", #marker + 1) then return nil end
  self:skip_blanks()
  self:advance(#marker, true)
  local column, at = self.column, self.at
  repeat
    self:advance(1, true)
    after = byte(self.text, self.at)
  until self.column - column >= 5 or not is_blank_at(after)
  local spaces = self.column - column
  if spaces >= 5 or spaces < 1 or not after then
    data.padding = #marker + 1
    self.column, self.at, self.in_tab = column, at, false
    if is_blank_at(byte(self.text, self.at)) then self:advance(1, true) end
  else
    data.padding = #marker + spaces
  end
  return data
end

-- Splits a line at `|`, and leaves out those at the ends.
local function cells(line)
  line = trim(line)
  local out, from, at = {}, 1, 1
  if byte(line) == 124 then from, at = 2, 2 end
  while at <= #line do
    local c = byte(line, at)
    if c == 92 then
      at = at + 1
    elseif c == 124 then
      out[#out + 1] = sub(line, from, at - 1)
      from = at + 1
    end
    at = at + 1
  end
  if from <= #line then out[#out + 1] = sub(line, from) end
  for i, c in ipairs(out) do out[i] = trim(c):gsub("\\|", "|") end
  return out
end

local function table_columns(line)
  if not find(line, "|", 1, true) or find(line, "[^%s|:%-]") then return nil end
  local out = cells(line)
  for i, c in ipairs(out) do
    local a, b = match(c, "^(:?)%-+(:?)$")
    if not a then return nil end
    out[i] = a ~= "" and b ~= "" and "center" or b ~= "" and "right" or a ~= "" and "left" or "none"
  end
  return #out > 0 and out or nil
end

-- Does a line begin a block? 0 is no, 1 one with other blocks, 2 one with text.
local starts = {
  function(self) -- A quote.
    if self.indent >= 4 or byte(self.text, self.next) ~= 62 then return 0 end
    self:skip_blanks()
    self:advance(1)
    if is_blank_at(byte(self.text, self.at)) then self:advance(1, true) end
    self:close_unmatched()
    self:add_child("quote")
    return 1
  end,
  function(self) -- A heading with `#`.
    local marks = self.indent < 4 and match(self.text, "^#+", self.next)
    if not marks or #marks > 6 or not match(self.text, "^[ \t]", self.next + #marks)
      and self.next + #marks <= #self.text then return 0 end
    self:close_unmatched()
    local node = self:add_child("heading")
    node.level = #marks
    local text = trim(sub(self.text, self.next + #marks))
    -- Marks at the end, after a blank, are not part of it.
    local n = #text
    while byte(text, n) == 35 do n = n - 1 end
    if n == 0 or is_blank_at(byte(text, n)) then text = trim(sub(text, 1, n)) end
    node.text = { text }
    self.at = #self.text + 1
    return 2
  end,
  function(self) -- Code between fences.
    if self.indent >= 4 then return 0 end
    local fence = match(self.text, "^```+", self.next) or match(self.text, "^~~~+", self.next)
    if not fence or sub(fence, 1, 1) == "`" and find(self.text, "`", self.next + #fence, true) then return 0 end
    self:close_unmatched()
    local node = self:add_child("code")
    node.fence, node.fence_length, node.fence_offset = sub(fence, 1, 1), #fence, self.indent
    self:skip_blanks()
    self:advance(#fence)
    return 2
  end,
  function(self, container)
    if self.indent >= 4 or byte(self.text, self.next) ~= 60 then return 0 end
    local lazy = not self.all_closed and not self.blank and self.tip.t == "paragraph"
    local kind = html_kind(sub(self.text, self.next), container.t == "paragraph" or lazy)
    if not kind then return 0 end
    self:close_unmatched()
    self:add_child("html").kind = kind
    return 2
  end,
  function(self, container) -- A heading with a line below it.
    if self.indent >= 4 or container.t ~= "paragraph" then return 0 end
    local mark = match(self.text, "^(=+)[ \t]*$", self.next) or match(self.text, "^(%-+)[ \t]*$", self.next)
    if not mark then return 0 end
    self:close_unmatched()
    if not self:take_references(container) then return 0 end
    container.t, container.level = "heading", byte(mark) == 61 and 1 or 2
    self.at = #self.text + 1
    return 2
  end,
  function(self, container) -- A table. Its first line looked like a paragraph.
    if self.indent >= 4 or container.t ~= "paragraph" then return 0 end
    local columns = table_columns(self.text)
    local head = columns and container.text[#container.text]
    if not head or #cells(head) ~= #columns then return 0 end
    self:close_unmatched()
    table.remove(container.text)
    local node = container
    if #container.text > 0 then
      self:finalize(container)
      node = self:add_child("table")
      node.line = self.line - 1
    else
      container.t = "table"
    end
    node.columns, node.text = columns, { head }
    self.at = #self.text + 1
    return 2
  end,
  function(self) -- A line across.
    local c = match(self.text, "^[*_-]", self.next)
    if self.indent >= 4 or not c then return 0 end
    local marks = sub(self.text, self.next):gsub("[ \t]", "")
    if #marks < 3 or marks ~= rep(c, #marks) then return 0 end
    self:close_unmatched()
    self:add_child("rule")
    self.at = #self.text + 1
    return 2
  end,
  function(self, container)
    if self.indent >= 4 and container.t ~= "list" then return 0 end
    local data = list_marker(self, container)
    if not data then return 0 end
    self:close_unmatched()
    local old = container.data
    if self.tip.t ~= "list" or not old or old.mark ~= data.mark or (old.start == nil) ~= (data.start == nil) then
      self:add_child("list").data = data
    end
    self:add_child("item").data = data
    return 1
  end,
  function(self) -- Code that is indented.
    if self.indent < 4 or self.tip.t == "paragraph" or self.blank then return 0 end
    self:advance(4, true)
    self:close_unmatched()
    self:add_child("code")
    return 2
  end,
}

function Blocks:add(text)
  local tip = self.tip
  -- Most lines are more words of a paragraph that is in nothing else.
  if tip.t == "paragraph" and tip.parent == self.root and find(text, "^[%a\128-\255]") then
    self.line = self.line + 1
    tip.text[#tip.text + 1] = text
    return
  end
  self.text, self.at, self.column, self.in_tab, self.blank = text, 1, 0, false, false
  self.line = self.line + 1
  self.old_tip = self.tip
  local container = self.root
  while true do
    local last = container.children[#container.children]
    if not last or not last.open then break end
    self:look()
    local r = continue[last.t](self, last)
    if r == 2 then return end
    if r == 1 then break end
    container = last
  end
  self.all_closed = container == self.old_tip
  self.last_matched = container
  local leaf = container.t == "code" or container.t == "html"
  while not leaf do
    self:look()
    local r = 0
    -- Most lines are plain text.
    if self.indent >= 4 or match(self.text, "^[#`~*+_=<>0-9|:%-]", self.next) then
      for _, start in ipairs(starts) do
        r = start(self, container)
        if r ~= 0 then break end
      end
    end
    if r == 0 then
      self:skip_blanks()
      break
    end
    container, leaf = self.tip, r == 2
  end
  if not self.all_closed and not self.blank and self.tip.t == "paragraph" then
    return self:add_line()
  end
  self:close_unmatched()
  local last = container.children[#container.children]
  if self.blank and last then last.last_blank = true end
  local blank = self.blank and container.t ~= "quote" and not (container.t == "code" and container.fence)
    and not (container.t == "item" and not last and container.line == self.line)
  local up = container
  while up do
    up.last_blank, up = blank, up.parent
  end
  if has_lines[container.t] then
    if container.t == "table" and #container.text == 1 and self.at > #self.text then return end
    self:add_line()
    if container.t == "html" and html_ends_in(sub(self.text, self.at), container.kind) then
      self:finalize(container)
    end
  elseif self.at <= #self.text and not self.blank then
    self:add_child("paragraph")
    self:skip_blanks()
    self:add_line()
  end
end

-- Text

-- Characters that are more than ASCII, as far as emphasis needs them.
local function is_space(c)
  return c == nil or c <= SPACE or c == 0xA0 or c == 0x1680 or (c >= 0x2000 and c <= 0x200A) or c == 0x202F
    or c == 0x205F or c == 0x3000
end

local symbols = {
  0x21, 0x2F, 0x3A, 0x40, 0x5B, 0x60, 0x7B, 0x7E, 0xA1, 0xA9, 0xAB, 0xB1, 0xB4, 0xB4, 0xB6, 0xB8, 0xBB, 0xBB,
  0xBF, 0xBF, 0xD7, 0xD7, 0xF7, 0xF7, 0x2010, 0x2027, 0x2030, 0x205E, 0x20A0, 0x20CF, 0x2190, 0x2BFF, 0x3001,
  0x3003, 0x3008, 0x3020, 0xFF01, 0xFF0F, 0xFF1A, 0xFF20, 0xFF3B, 0xFF40, 0xFF5B, 0xFF65, 0x1F300, 0x1FAFF,
}
local function is_punctuation(c)
  for i = 1, #symbols, 2 do
    if c < symbols[i] then return false end
    if c <= symbols[i + 1] then return true end
  end
  return false
end

local function code_at(s, at)
  if at > #s then return nil end
  local ok, c = pcall(utf8.codepoint, s, at)
  return ok and c or 0xFFFD
end

local function code_before(s, at)
  if at <= 1 then return nil end
  local from = at - 1
  while from > 1 and byte(s, from) >= 0x80 and byte(s, from) < 0xC0 do from = from - 1 end
  return code_at(s, from)
end

local Inlines = {}
Inlines.__index = Inlines

-- Nodes are in a list, as emphasis moves some of them into others.
local function append(parent, node)
  node.parent, node.prev, node.next = parent, parent.last, nil
  if parent.last then parent.last.next = node else parent.first = node end
  parent.last = node
end

local function unlink(node)
  local p = node.parent
  if node.prev then node.prev.next = node.next else p.first = node.next end
  if node.next then node.next.prev = node.prev else p.last = node.prev end
  node.parent, node.prev, node.next = nil, nil, nil
end

local function insert_after(node, new)
  new.parent, new.prev, new.next = node.parent, node, node.next
  if node.next then node.next.prev = new else node.parent.last = new end
  node.next = new
end

function Inlines:put(t, text)
  local node = { t = t, text = text }
  append(self.root, node)
  return node
end

-- The pattern has to begin with `^`.
function Inlines:take(pattern)
  local s = match(self.s, pattern, self.at)
  if s then self.at = self.at + #s end
  return s
end

-- Blanks with at most one line break.
function Inlines:spaces()
  self:take("^[ \t]*\n?[ \t]*")
  return true
end

function Inlines:code()
  local ticks = self:take("^`+")
  local from = self.at
  -- Once none of a length was found, there is none further on.
  if (self.no_ticks[#ticks] or math.huge) > from then
    local at = from
    while true do
      local a, b = find(self.s, "`+", at)
      if not a then
        self.no_ticks[#ticks] = from
        break
      end
      if b - a + 1 == #ticks then
        local text = sub(self.s, from, a - 1):gsub("\n", " ")
        if match(text, "^ .* $") and match(text, "[^ ]") then text = sub(text, 2, -2) end
        self.at = b + 1
        return self:put("code", text)
      end
      at = b + 1
    end
  end
  self:put("text", ticks)
end

local runs = { ["*"] = "^%*+", _ = "^_+", ["~"] = "^~+" }

function Inlines:delimiter(c)
  local s, from = self.s, self.at
  local run = self:take(runs[c])
  local before, after = code_before(s, from), code_at(s, self.at)
  local space_after, mark_after = is_space(after), after and is_punctuation(after)
  local space_before, mark_before = is_space(before), before and is_punctuation(before)
  local left = not space_after and (not mark_after or space_before or mark_before)
  local right = not space_before and (not mark_before or space_after or mark_after)
  local opens, closes = left, right
  if c == "_" then
    opens, closes = left and (not right or mark_before), right and (not left or mark_after)
  end
  local node = self:put("text", run)
  if c == "~" and #run > 2 then return end
  local d = { c = c, n = #run, all = #run, node = node, prev = self.delimiters, opens = opens, closes = closes }
  if d.prev then d.prev.next = d end
  self.delimiters = d
end

function Inlines:forget(d)
  if d.prev then d.prev.next = d.next end
  if d.next then d.next.prev = d.prev else self.delimiters = d.prev end
end

-- Finds pairs among the delimiters after `bottom`.
function Inlines:emphasis(bottom)
  local bottoms = {}
  local closer = self.delimiters
  while closer and closer.prev ~= bottom do closer = closer.prev end
  while closer do
    if not closer.closes then
      closer = closer.next
    else
      local c = closer.c
      local key = c .. (c == "~" and closer.n or (closer.opens and "o" or "") .. closer.all % 3)
      local opener, found = closer.prev, false
      while opener and opener ~= bottom and opener ~= bottoms[key] do
        if opener.c == c and opener.opens then
          if c == "~" then
            found = opener.n == closer.n
          else
            local odd = (closer.opens or opener.closes) and closer.all % 3 ~= 0
              and (opener.all + closer.all) % 3 == 0
            found = not odd
          end
        end
        if found then break end
        opener = opener.prev
      end
      if not found then
        local old = closer
        closer = closer.next
        bottoms[key] = old.prev
        if not old.opens then self:forget(old) end
      else
        local used = c == "~" and closer.n or (closer.n >= 2 and opener.n >= 2) and 2 or 1
        opener.n, closer.n = opener.n - used, closer.n - used
        opener.node.text = sub(opener.node.text, 1, -used - 1)
        closer.node.text = sub(closer.node.text, 1, -used - 1)
        local new = { t = c == "~" and "strike" or used == 2 and "strong" or "emphasis" }
        local node = opener.node.next
        while node and node ~= closer.node do
          local after = node.next
          unlink(node)
          append(new, node)
          node = after
        end
        insert_after(opener.node, new)
        opener.next, closer.prev = closer, opener
        if opener.n == 0 then
          unlink(opener.node)
          self:forget(opener)
        end
        if closer.n == 0 then
          local after = closer.next
          unlink(closer.node)
          self:forget(closer)
          closer = after
        end
      end
    end
  end
  while self.delimiters and self.delimiters ~= bottom do self:forget(self.delimiters) end
end

function Inlines:bracket(image)
  local node = self:put("text", image and "![" or "[")
  if self.brackets then self.brackets.followed = true end
  self.brackets = {
    node = node, prev = self.brackets, delimiters = self.delimiters, at = self.at, image = image, active = true,
  }
end

function Inlines:destination()
  local s = self.s
  if byte(s, self.at) == 60 then
    local at = self.at + 1
    while true do
      local c = byte(s, at)
      if not c or c == 10 or c == 60 then return nil end
      if c == 62 then break end
      at = at + (c == 92 and match(s, "^" .. ESCAPABLE, at + 1) and 2 or 1)
    end
    local text = sub(s, self.at + 1, at - 1)
    self.at = at + 1
    return encode_url(unescape(text))
  end
  local at, depth = self.at, 0
  while true do
    local c = byte(s, at)
    if not c or c <= SPACE or c == 127 then break end
    if c == 92 and match(s, "^" .. ESCAPABLE, at + 1) then
      at = at + 1
    elseif c == 40 then
      depth = depth + 1
      if depth > 32 then return nil end
    elseif c == 41 then
      if depth == 0 then break end
      depth = depth - 1
    end
    at = at + 1
  end
  if depth ~= 0 or at == self.at and byte(s, at) ~= 41 then return nil end
  local text = sub(s, self.at, at - 1)
  self.at = at
  return encode_url(unescape(text))
end

function Inlines:title()
  local s, open = self.s, byte(self.s, self.at)
  local close = open == 40 and 41 or (open == 34 or open == 39) and open
  if not close then return nil end
  local at = self.at + 1
  while true do
    local c = byte(s, at)
    if not c or c == 40 and open == 40 then return nil end
    if c == close then break end
    at = at + (c == 92 and 2 or 1)
  end
  local text = sub(s, self.at + 1, at - 1)
  self.at = at + 1
  return unescape(text)
end

-- The length of a label with its brackets, or 0.
function Inlines:label()
  local s, at = self.s, self.at
  if byte(s, at) ~= 91 then return 0 end
  at = at + 1
  while at - self.at < 1001 do
    local c = byte(s, at)
    if not c or c == 91 then return 0 end
    if c == 93 then
      local n = at + 1 - self.at
      self.at = at + 1
      return n
    end
    at = at + (c == 92 and 2 or 1)
  end
  return 0
end

local function normal(label)
  return lower((trim(label):gsub("%s+", " ")))
end

function Inlines:close_bracket()
  self.at = self.at + 1
  local start, opener = self.at, self.brackets
  if not opener then return self:put("text", "]") end
  if not opener.active then
    self.brackets = opener.prev
    return self:put("text", "]")
  end
  local target, title
  if byte(self.s, self.at) == 40 then
    self.at = self.at + 1
    self:spaces()
    target = self:destination()
    if target then
      if match(self.s, "^%s", self.at) then
        self:spaces()
        title = self:title()
      end
      self:spaces()
      if byte(self.s, self.at) == 41 then self.at = self.at + 1 else target = nil end
    end
    if not target then self.at, title = start, nil end
  end
  if not target then
    local before = self.at
    local n = self:label()
    local label
    if n > 2 then
      label = sub(self.s, before, before + n - 1)
    elseif not opener.followed then
      label = sub(self.s, opener.at - 1, start - 1)
    end
    if n == 0 then self.at = before end
    local known = label and self.references[normal(sub(label, 2, -2))]
    if known then target, title = known.target, known.title end
  end
  if not target then
    self.brackets, self.at = opener.prev, start
    return self:put("text", "]")
  end
  local node = { t = opener.image and "image" or "link", target = target, title = title }
  local inner = opener.node.next
  while inner do
    local after = inner.next
    unlink(inner)
    append(node, inner)
    inner = after
  end
  append(self.root, node)
  self:emphasis(opener.delimiters)
  self.brackets = opener.prev
  unlink(opener.node)
  -- There are no links in links.
  if not opener.image then
    local b = self.brackets
    while b do
      if not b.image then b.active = false end
      b = b.prev
    end
  end
end

function Inlines:less()
  local s = self.s
  local mail = match(s, "^<([%w.!#$%%&'*+/=?^_`{|}~%-]+@[%w%-.]+)>", self.at)
  local url = match(s, "^<(%a[%w.+%-]+:[^<>%c ]*)>", self.at)
  if url and #match(url, "^[^:]+") > 32 then url = nil end
  if mail or url then
    self.at = self.at + #(mail or url) + 2
    local node = self:put("link")
    node.target = encode_url(mail and "mailto:" .. mail or url)
    return append(node, { t = "text", text = mail or url })
  end
  local to = html_tag(s, self.at)
  if to then
    self:put("html", sub(s, self.at, to - 1))
    self.at = to
  else
    self:put("text", "<")
    self.at = self.at + 1
  end
end

function Inlines:parse()
  local s = self.s
  while self.at <= #s do
    local stop = find(s, "[\n\\`*_~%[%]!<&]", self.at) or #s + 1
    if stop > self.at then
      self:put("text", sub(s, self.at, stop - 1))
      self.at = stop
    end
    local c = sub(s, stop, stop)
    if c == "\n" then
      self.at = self.at + 1
      local last = self.root.last
      local hard = false
      if last and last.t == "text" and sub(last.text, -1) == " " then
        hard = sub(last.text, -2) == "  "
        last.text = match(last.text, "^.*[^ ]") or ""
      end
      self:put(hard and "break" or "newline")
      self:take("^ *")
    elseif c == "\\" then
      local after = sub(s, self.at + 1, self.at + 1)
      if after == "\n" then
        self:put("break")
        self.at = self.at + 2
        self:take("^ *")
      elseif match(after, ESCAPABLE) then
        self:put("text", after).fixed = true
        self.at = self.at + 2
      else
        self:put("text", "\\")
        self.at = self.at + 1
      end
    elseif c == "`" then
      self:code()
    elseif c == "*" or c == "_" or c == "~" then
      self:delimiter(c)
    elseif c == "[" then
      self.at = self.at + 1
      self:bracket(false)
    elseif c == "!" then
      self.at = self.at + 1
      if self:take("^%[") then self:bracket(true) else self:put("text", "!") end
    elseif c == "]" then
      self:close_bracket()
    elseif c == "<" then
      self:less()
    elseif c == "&" then
      local e = match(s, "^&#?%w+;", self.at)
      self:put("text", e and entity(e) or e or "&")
      self.at = self.at + (e and #e or 1)
    end
  end
  self:emphasis(nil)
  return self.root
end

local function inlines(text, references)
  local s = trim(text)
  return setmetatable({ s = s, at = 1, root = {}, references = references, no_ticks = {} }, Inlines)
end

-- Reads a definition such as `[name]: address "title"`, and returns the rest.
function M.reference(text, references)
  local p = setmetatable({ s = text, at = 1 }, Inlines)
  local n = p:label()
  if n == 0 or byte(text, p.at) ~= 58 then return nil end
  local label = normal(sub(text, 2, n - 1))
  if label == "" then return nil end
  p.at = p.at + 1
  p:spaces()
  if p.at > #text then return nil end
  local target = p:destination()
  if not target then return nil end
  local before, title = p.at, nil
  p:spaces()
  if p.at ~= before then title = p:title() end
  if not title then p.at = before end
  local ends = p:take("^[ \t]*\n") or p.at + #match(text, "^[ \t]*", p.at) > #text and p:take("^[ \t]*")
  if not ends and title then
    -- What looked like a title is on a line of its own.
    title, p.at = nil, before
    ends = p:take("^[ \t]*\n")
  end
  if not ends then return nil end
  references[label] = references[label] or { target = target, title = title }
  return sub(text, p.at)
end

-- HTML

local Writer = {}
Writer.__index = Writer

-- Most calls have few strings, and this one is called more than any other.
function Writer:put(a, b, c, ...)
  local out, n = self.out, self.n + 1
  out[n] = a
  if b then
    n = n + 1
    out[n] = b
    if c then
      n = n + 1
      out[n] = c
    end
  end
  self.n = n
  if ... then return self:put(...) end
end

function Writer:line()
  local last = self.out[self.n]
  if last and sub(last, -1) ~= "\n" then self:put("\n") end
end

-- Where the next link of a kind begins, where it ends, and its target.
local bare = {}

function bare.url(text, at, start)
  local from = find(text, start, at)
  while from and from > 1 and match(text, "^[%w_/]", from - 1) do from = find(text, start, from + 1) end
  if not from then return nil end
  local url = match(text, "^[^%s<]+", from)
  local n = #url
  local _, opened = url:gsub("%(", "")
  local _, closed = url:gsub("%)", "")
  -- Marks at the end belong to the text, and so does what was opened there.
  while n > 0 do
    local c = sub(url, n, n)
    if c == ")" then
      if closed <= opened then break end
      closed = closed - 1
    elseif not find("?!.,:*_~'\"", c, 1, true) then
      break
    end
    n = n - 1
  end
  url = sub(url, 1, n)
  return from, from + n - 1, (sub(url, 1, 1) == "w" and "http://" or "") .. url
end

function bare.mail(text, at)
  local from = at
  while true do
    local mark = find(text, "@", from, true)
    if not mark then return nil end
    local name = match(sub(text, math.max(at, mark - 64), mark - 1), "[%w._+%-]+$")
    local host = name and match(sub(text, mark + 1, mark + 255), "^[%w%-]+%.[%w.%-]*%w")
    if host then return mark - #name, mark + #host, "mailto:" .. name .. "@" .. host end
    from = mark + 1
  end
end

-- Text with its bare links, as on GitHub.
function Writer:bare(text)
  if not find(text, "://", 1, true) and not find(text, "www.", 1, true) and not find(text, "@", 1, true) then
    return self:put(escape(text))
  end
  local at, found = 1, { {}, {}, {} }
  while true do
    local first
    for i, f in ipairs(found) do
      if f[1] ~= math.huge and (f[1] or 0) < at then
        if i == 3 then
          f[1], f[2], f[3] = bare.mail(text, at)
        else
          f[1], f[2], f[3] = bare.url(text, at, i == 1 and "https?://%w" or "www%.%w")
        end
        f[1] = f[1] or math.huge
      end
      if f[1] < (first and first[1] or math.huge) then first = f end
    end
    if not first then return self:put(escape(sub(text, at))) end
    self:put(escape(sub(text, at, first[1] - 1)), self:link(encode_url(first[3])))
    self:put(escape(sub(text, first[1], first[2])), "</a>")
    at = first[2] + 1
  end
end

function Writer:link(target, title)
  local tip = title and title ~= "" and ' title="' .. escape(title) .. '"' or ""
  return '<a href="' .. escape(target) .. '"' .. tip .. ">"
end

local function plain(node)
  local out = {}
  local n = node.first
  while n do
    out[#out + 1] = n.first and plain(n) or (n.t == "newline" or n.t == "break") and " " or n.t ~= "html" and n.text or ""
    n = n.next
  end
  return table.concat(out)
end

local tags = { emphasis = "em", strong = "strong", strike = "del" }

function Writer:inline(parent, in_link)
  local node = parent.first
  while node do
    local t = node.t
    if t == "text" then
      local text = node.text
      if node.next and node.next.t == "text" then
        local parts = { text }
        repeat
          node = node.next
          parts[#parts + 1] = node.text
        until not node.next or node.next.t ~= "text"
        text = table.concat(parts)
      end
      if in_link or self.o.strict then self:put(escape(text)) else self:bare(text) end
    elseif t == "newline" then
      self:put("\n")
    elseif t == "break" then
      self:put("<br />\n")
    elseif t == "code" then
      self:put("<code>", escape(node.text), "</code>")
    elseif t == "html" then
      self:put(self.o.strict and node.text or clean(node.text, self.o, decode, escape))
    elseif t == "link" then
      self:put(self:link(node.target, node.title))
      self:inline(node, true)
      self:put("</a>")
    elseif t == "image" then
      local attrs = { src = node.target, alt = plain(node), title = node.title ~= "" and node.title or nil }
      if self.o.image then
        self:put(self.o.image(attrs, in_link))
      else
        self:put('<img src="', escape(attrs.src), '" alt="', escape(attrs.alt), '"')
        if attrs.title then self:put(' title="', escape(attrs.title), '"') end
        self:put(" />")
      end
    else
      self:put("<", tags[t], ">")
      self:inline(node, in_link)
      self:put("</", tags[t], ">")
    end
    node = node.next
  end
end

function Writer:text(s)
  self:inline(inlines(s, self.references):parse(), false)
end

-- An id for the line that a block begins in.
function Writer:open(tag, node, more)
  self:put("<", tag)
  if self.o.ids and node then
    self:put(' id="line-', tostring(node.line), '"')
    self.lines[#self.lines + 1] = node.line
  end
  self:put(more or "", ">")
end

-- The name of a heading in links, as on GitHub.
function Writer:slug(node, content)
  local s = lower(plain(content))
  s = s:gsub("[%z\1-\31!-,./:-@%[-^`{-\127]", ""):gsub("\u{2019}", ""):gsub(" ", "-")
  local n = self.used[s]
  self.used[s] = (n or 0) + 1
  if n then s = s .. "-" .. n end
  self.anchors[s] = node.line
end

local write = {}

function write.document(self, node)
  for _, c in ipairs(node.children) do self:block(c) end
end

function write.paragraph(self, node, tight)
  local text = table.concat(node.text, "\n")
  if tight then return self:text(text) end
  self:line()
  local up = node.parent
  local last = self.o.ids and up and up.t == "quote" and up.children[#up.children] == node
  self:open("p", node, last and ' class="last"' or "")
  self:text(text)
  self:put("</p>\n")
end

function write.heading(self, node)
  self:line()
  local content = inlines(table.concat(node.text, "\n"), self.references):parse()
  self:slug(node, content)
  local tag = "h" .. node.level
  self:open(tag, node)
  self:inline(content, false)
  self:put("</", tag, ">\n")
end

function write.rule(self, node)
  self:line()
  if self.o.ids then
    self:open("hr", node)
    self:put("\n")
  else
    self:put("<hr />\n")
  end
end

function write.quote(self, node)
  self:line()
  self:open("blockquote", node)
  self:put("\n")
  write.document(self, node)
  self:line()
  self:put("</blockquote>\n")
end

function write.code(self, node)
  self:line()
  self:open("pre", node)
  local language = match(node.info or "", "^%S+")
  self:put(language and '<code class="language-' .. escape(language) .. '">' or "<code>")
  local text = #node.text > 0 and table.concat(node.text, "\n") .. "\n" or ""
  self:put(self.o.code and self.o.code(node, language) or escape(text), "</code></pre>\n")
end

function write.html(self, node)
  self:line()
  local text = table.concat(node.text, "\n")
  if self.o.strict then return self:put(text, "\n") end
  -- What it opens may go on in later blocks, so there is nothing around it.
  if self.o.ids then
    self:open("span", node)
    self:put("</span>")
  end
  self:put(clean(text, self.o, decode, escape), "\n")
end

function write.table(self, node)
  self:line()
  self:open("table", node)
  self:put("\n<thead>\n")
  for i, line in ipairs(node.text) do
    if i == 2 then self:put("<tbody>\n") end
    local row = cells(line)
    self:put("<tr>\n")
    for j, side in ipairs(node.columns) do
      local tag = i == 1 and "th" or "td"
      self:put("<", tag, side ~= "none" and ' style="text-align: ' .. side .. '">' or ">")
      self:text(row[j] or "")
      self:put("</", tag, ">\n")
    end
    self:put("</tr>\n")
    if i == 1 then self:put("</thead>\n") end
  end
  if #node.text > 1 then self:put("</tbody>\n") end
  self:put("</table>\n")
end

function write.list(self, node)
  self:line()
  local start = node.data.start
  local tag = start and "ol" or "ul"
  self:open(tag, nil, start and start ~= 1 and ' start="' .. start .. '"' or "")
  self:put("\n")
  for _, item in ipairs(node.children) do
    local first = item.children[1]
    local mark = not self.o.strict and first and first.t == "paragraph" and match(first.text[1], "^%[([ xX])%]%s")
    if mark then first.text[1] = sub(first.text[1], 5) end
    self:open("li", item, mark and (mark == " " and ' class="todo"' or ' class="done"') or "")
    for i, c in ipairs(item.children) do
      if c.t ~= "paragraph" or not node.tight then self:line() end
      if i > 1 and c.t == "paragraph" and node.tight then self:line() end
      self:block(c, node.tight)
    end
    self:put("</li>\n")
  end
  self:put("</", tag, ">\n")
end

function Writer:block(node, tight)
  write[node.t](self, node, tight)
end

-- Options:
--   ids     blocks get ids such as `line-12`
--   code    a function that turns a block of code into HTML
--   image   a function for pictures, which gets their attributes
--   link    a function that returns the target of a link in HTML, or nil
--   strict  nothing but CommonMark, with all HTML in the text
-- Returns the HTML, the lines that have an id, and those of headings by name.
function M.render(text, options)
  text = text:gsub("\r\n?", "\n"):gsub("%z", "\u{FFFD}")
  local root = new_node("document", 1)
  local b = setmetatable({ root = root, tip = root, line = 0, references = {} }, Blocks)
  local at = 1
  if not options.strict then
    -- Values at the beginning, as many websites use them.
    local values, to = match(text, "^%-%-%-[ \t]*\n(.-)\n%-%-%-[ \t]*\n()")
    if values and not match(values, "^%s*\n") and match(values, "^[%w_#-]+") then
      local node = new_node("code", 1)
      node.open, node.info, node.first, node.parent = false, "yaml", 2, root
      for l in (values .. "\n"):gmatch("(.-)\n") do node.text[#node.text + 1] = l end
      root.children[1], at = node, to
      b.line = #node.text + 2
    end
  end
  while at <= #text do
    local to = find(text, "\n", at, true) or #text + 1
    b:add(sub(text, at, to - 1))
    at = to + 1
  end
  while b.tip do b:finalize(b.tip) end
  local w = setmetatable({
    out = {}, n = 0, o = options, references = b.references, lines = {}, anchors = {}, used = {},
  }, Writer)
  w:block(root)
  return table.concat(w.out), w.lines, w.anchors
end

return M
