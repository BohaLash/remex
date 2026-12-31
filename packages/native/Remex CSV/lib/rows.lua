-- Reads tables: finds rows and cells in a text, and what a cell stands for.
-- All positions are those of bytes in the text, from 1.

local find, byte, sub = string.find, string.byte, string.sub

local M = {}

-- The delimiters that the syntaxes of the package CSV know. Theirs is the first
-- of these that is in the first line that is not empty, outside of quotes.
function M.guess(head)
  local line = ""
  for l in head:gmatch("[^\n]+") do
    if find(l, "%S") then
      line = l
      break
    end
  end
  line = line:gsub('"[^"]*"', "")
  for _, s in ipairs { "\t", "|", ";" } do
    if find(line, s, 1, true) then return s end
  end
  return ","
end

-- The rows of a text, one after the other. After `next` returned true:
--   first, stop  where the row begins, and just behind it (without its line break)
--   n, cuts      the number of its cells, and just behind each of them
--   kind         "row", "blank" or "comment"
--   open         where a quote begins that is never closed
local Rows = {}
Rows.__index = Rows

-- `count` is how many cells most rows have, which `M.count` finds out. Without
-- `strict`, a quote that is never closed counts as a letter.
function M.rows(text, sep, comment, count, strict)
  return setmetatable({
    text = text, sep = sep, comment = comment ~= "" and comment or nil, count = count, strict = strict,
    -- The first byte tells most rows from comments.
    mark = comment and byte(comment),
    at = 1, quote = 0, cut = 0, cuts = {}, n = 0,
  }, Rows)
end

-- Finds the end of a cell with quotes, or nothing if they are not closed.
local function behind_quotes(text, at)
  while true do
    local close = find(text, '"', at, true)
    if not close then return nil end
    if byte(text, close + 1) ~= 34 then return close + 1 end
    at = close + 2
  end
end

function Rows:next()
  local text, sep, cuts, at = self.text, self.sep, self.cuts, self.at
  local size = #text
  if at > size then return false end
  local first, n = at, 0
  local stop = find(text, "\n", at, true) or size + 1
  if self.quote < at then self.quote = find(text, '"', at, true) or size + 1 end
  if self.quote >= stop then
    while true do
      -- Kept for the next rows, as it may be far away, or nowhere.
      if self.cut < at then self.cut = find(text, sep, at, true) or size + 1 end
      local cut = self.cut
      n = n + 1
      if cut >= stop then break end
      cuts[n], at = cut, cut + 1
    end
  else
    while true do
      n = n + 1
      local from = at
      -- Most cells begin with neither of these, and no pattern is needed.
      local c, _, quote = byte(text, at), nil, nil
      if c == 34 then quote = at elseif c == 32 then _, quote = find(text, '^ *"', at) end
      if quote then
        from = behind_quotes(text, quote + 1)
        if not from then
          self.open = self.open or quote
          from = self.strict and size + 1 or quote + 1
        end
        -- Line breaks in quotes belong to the cell.
        if from > stop then stop = find(text, "\n", from, true) or size + 1 end
      end
      if self.cut < from then self.cut = find(text, sep, from, true) or size + 1 end
      local cut = self.cut
      if cut >= stop then break end
      cuts[n], at = cut, cut + 1
    end
  end
  self.at = stop + 1
  cuts[n] = stop
  self.first, self.stop, self.n = first, stop, n
  self.kind = "row"
  if n == 1 and (find(text, "[^ ]", first) or stop) >= stop then
    self.kind = "blank"
  elseif self.mark and byte(text, first) == self.mark and sub(text, first, first + #self.comment - 1) == self.comment then
    -- `# id,name,n` are names, and `#1` may be a value, but `# one, two` is none.
    if n ~= (self.count or n) or n < 3 and find(text, "^%s", first + #self.comment) then self.kind = "comment" end
  end
  return true
end

-- Where a cell begins. It ends before `cuts[i]`.
function Rows:from(i) return i == 1 and self.first or self.cuts[i - 1] + 1 end

function Rows:cell(i)
  if i > self.n then return "" end
  return sub(self.text, self:from(i), self.cuts[i] - 1)
end

-- The cell at a position.
function Rows:at_position(at)
  for i = 1, self.n do
    if at <= self.cuts[i] then return i end
  end
  return self.n
end

-- How many cells most of the first rows have.
function M.count(text, sep, comment)
  local rows, seen, best = M.rows(text, sep, comment), {}, nil
  for _ = 1, 200 do
    if not rows:next() then break end
    if rows.kind == "row" then
      local n = rows.n
      seen[n] = (seen[n] or 0) + 1
      if not best or seen[n] > seen[best] then best = n end
    end
  end
  return best or 1
end

-- Without blanks around it. One pattern for both ends is slow with many blanks.
function M.trim(s)
  local from = find(s, "%S")
  return from and s:match("^.*%S", from) or ""
end

-- What a cell says, without blanks around it and quotes.
function M.value(cell)
  local first = byte(cell)
  if first ~= 32 and first ~= 34 and byte(cell, -1) ~= 32 then return cell end
  local s = cell:match("^ *(.*)")
  if byte(s, -1) == 32 then s = s:match("^.*[^ ]") or "" end
  if byte(s) ~= 34 then return s end
  local e = behind_quotes(s, 2)
  if not e then return s end
  return (sub(s, 2, e - 2):gsub('""', '"')) .. sub(s, e)
end

-- The number that a value stands for. `1,234` is a thousand and more, unless
-- the comma cannot be anything but a decimal one.
function M.number(s, sep)
  -- The patterns are slow with many digits, and most values are words or plain numbers.
  if #s > 100 or not find(s, "^[-+%d.,]") then return nil end
  if find(s, "^-?%d+%.?%d*$") then return tonumber(s) end
  if find(s, "[^%d.,eE+%%-]") then return nil end
  if not find(s, "^[-+]?[%d.,]*%d[%d.,]*[eE]?[-+]?%d*%%?$") then return nil end
  s = s:gsub("%%$", ""):gsub("^%+", "")
  if find(s, ",", 1, true) then
    if sep ~= ";" and find(s, "^-?%d%d?%d?,%d%d%d[,%d]*%.?%d*$") then
      s = s:gsub(",", "")
    elseif find(s, "^-?[%d.]*,%d*$") then
      s = s:gsub("%.", ""):gsub(",", ".")
    end
  end
  return tonumber(s)
end

-- The first row holds the names if it has no number and no empty cell, and if
-- none of them comes again below.
function M.has_header(text, sep, comment, count)
  local rows, names = M.rows(text, sep, comment, count), nil
  for _ = 1, 100 do
    if not rows:next() then break end
    if rows.kind == "row" then
      if not names then
        names = {}
        for i = 1, rows.n do
          names[i] = M.value(rows:cell(i))
          if names[i] == "" or M.number(names[i], sep) then return false end
        end
      else
        for i = 1, math.min(rows.n, #names) do
          if M.value(rows:cell(i)) == names[i] then return false end
        end
      end
    end
  end
  return names ~= nil
end

-- Letters

-- Small letters for the others, and what they are sorted as: with an accent
-- like without, and letters of an alphabet that Unicode has elsewhere behind
-- the one before them.
local small, plain = {}, {}
local function range(from, to, by)
  for c = from, to do small[utf8.char(c)] = utf8.char(c + by) end
end
range(0xC0, 0xDE, 32)
range(0x391, 0x3A9, 32)
range(0x400, 0x40F, 80)
range(0x410, 0x42F, 32)
small["×"], small["Ґ"], small["Ÿ"], small["İ"] = nil, "ґ", "ÿ", "i"
-- Large and small letters take turns here.
for _, r in ipairs { { 0x100, 0x12E }, { 0x132, 0x136 }, { 0x139, 0x147 }, { 0x14A, 0x176 }, { 0x179, 0x17D } } do
  for c = r[1], r[2], 2 do small[utf8.char(c)] = utf8.char(c + 1) end
end
for base, letters in pairs {
  a = "àáâãäåāăą", c = "çćĉċč", d = "ďđ", e = "èéêëēĕėęě", g = "ĝğġģ", h = "ĥħ", i = "ìíîïĩīĭįı", j = "ĵ",
  k = "ķ", l = "ĺļľł", n = "ñńņň", o = "òóôõöøōŏő", r = "ŕŗř", s = "śŝşš", t = "ţťŧ", u = "ùúûüũūŭůűų", w = "ŵ",
  y = "ýÿŷ", z = "źżž", ss = "ß", ae = "æ", oe = "œ",
  ["г\u{7FF}"] = "ґ", ["е\u{7FF}"] = "ёє", ["и\u{7FF}"] = "ії",
} do
  for _, c in utf8.codes(letters) do plain[utf8.char(c)] = base end
end

function M.lower(s)
  s = s:lower()
  if find(s, "[\xC3-\xD2]") then s = s:gsub("[\xC3-\xD2][\x80-\xBF]", small) end
  return s
end

local function digits(d)
  d = d:gsub("^0+", "")
  return "0" .. string.char(math.min(#d + 1, 255)) .. d
end

-- A string that comes before that of another value if the value does: `file9`
-- before `File10`.
function M.key(s)
  s = M.lower(s)
  if find(s, "[\xC3-\xD2]") then s = s:gsub("[\xC3-\xD2][\x80-\xBF]", plain) end
  if find(s, "%d") then s = s:gsub("%d+", digits) end
  return s
end

-- The same for a number: a float with its bits in the order of its value.
function M.number_key(n)
  local bits = string.unpack(">I8", string.pack(">d", n + 0.0))
  bits = bits < 0 and ~bits or bits | math.mininteger
  return string.pack(">I8", bits)
end

-- Widths

local wide = {
  { 0x1100, 0x115F }, { 0x2E80, 0xA4CF }, { 0xAC00, 0xD7A3 }, { 0xF900, 0xFAFF }, { 0xFE30, 0xFE6F },
  { 0xFF00, 0xFF60 }, { 0xFFE0, 0xFFE6 }, { 0x1F300, 0x1F3FA }, { 0x1F400, 0x1F64F }, { 0x1F680, 0x1F6FF },
  { 0x1F900, 0x1FAFF }, { 0x20000, 0x3FFFD },
}
local marks = {
  { 0x300, 0x36F }, { 0x483, 0x489 }, { 0x591, 0x5BD }, { 0x610, 0x61A }, { 0x64B, 0x65F }, { 0x200B, 0x200F },
  { 0x20D0, 0x20FF }, { 0x3099, 0x309A }, { 0xFE00, 0xFE0F }, { 0x1F3FB, 0x1F3FF },
}
local function is_in(list, c)
  for _, r in ipairs(list) do
    if c <= r[2] then return c >= r[1] end
  end
  return false
end

-- How many characters of the usual width a text is wide.
function M.width(s, tab)
  local n = #s
  if find(s, "[\x80-\xFF]") then
    n = 0
    local joined = false
    for _, c in utf8.codes(s) do
      if c < 0x300 then
        n = n + 1
      elseif not joined and not is_in(marks, c) then
        n = n + (is_in(wide, c) and 2 or 1)
      end
      joined = c == 0x200D
    end
  end
  if find(s, "\t", 1, true) then n = n + select(2, s:gsub("\t", "")) * (tab - 1) end
  return n
end

return M
