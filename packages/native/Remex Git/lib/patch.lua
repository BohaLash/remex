-- Takes some of the changes out of a patch.
--
-- The patches have the whole file as context. So Git only applies them if the
-- index still is what they were made from, and there is no guessing of places.
local M = {}

local byte, find, sub = string.byte, string.find, string.sub

local BARE = "\\ No newline at end of file\n"

-- Reads what `git diff` tells about one file. The `parts` of it are of two kinds:
--   lines that stay  how many there are (`count`), and all of them as they are in the
--                    patch (`text`). Most files have many, so there is no table for each
--   changes          lines that go away (`minus`) and come (`plus`), and the numbers of
--                    the lines from 0 where they are before (`old`) and after (`new`)
-- The last line of a side may have no end (`bare`, `bare_minus` and `bare_plus`).
function M.parse(text)
  local p = { header = {}, parts = {}, old = 0, new = 0 }
  local group, in_header, at = nil, true, 1
  -- Where the lines begin that stay, and how many there are.
  local from, count = nil, 0
  -- Whether the last line of each side has no end, and the sign of the last line.
  local bare_old, bare_new, last = false, false, nil
  local function stay(to)
    if count > 0 then p.parts[#p.parts + 1] = { count = count, text = sub(text, from, to) } end
    from, count = nil, 0
  end
  while true do
    local stop = find(text, "\n", at, true)
    if not stop then break end
    local sign = byte(text, at)
    if in_header then
      local line = sub(text, at, stop - 1)
      if find(line, "^Binary files ") or line == "GIT binary patch" then p.is_binary = true end
      if find(line, "^new file mode ") then p.is_new = true end
      if find(line, "^deleted file mode ") then p.is_deleted = true end
      if find(line, "^new file mode 120000") then p.is_link = true end
      if find(line, "^@@ ") then
        in_header = false
      elseif not find(line, "^index ") and not find(line, "^old mode ") and not find(line, "^new mode ") then
        table.insert(p.header, line)
      end
    elseif sign == 32 then
      group, last, from, count = nil, sign, from or at, count + 1
      bare_old, bare_new = false, false
      p.old, p.new = p.old + 1, p.new + 1
    elseif sign == 43 or sign == 45 then -- + -
      stay(at - 1)
      if not group then
        group = { minus = {}, plus = {}, old = p.old, new = p.new }
        p.parts[#p.parts + 1] = group
      end
      last = sign
      local line = sub(text, at + 1, stop - 1)
      if sign == 43 then
        group.plus[#group.plus + 1] = line
        p.new, bare_new = p.new + 1, false
      else
        group.minus[#group.minus + 1] = line
        p.old, bare_old = p.old + 1, false
      end
    elseif sign == 92 then -- \
      if last == 32 then
        stay(at - 1)
        p.parts[#p.parts].bare = true
        bare_old, bare_new = true, true
      elseif last == 43 then
        group.bare_plus, bare_new = true, true
      else
        group.bare_minus, bare_old = true, true
      end
    else
      -- Such as a file that became a link, which has two patches.
      p.is_binary = true
      break
    end
    at = stop + 1
  end
  stay(at - 1)
  -- How many lines an editor shows. After the end of a line is another one.
  p.old_rows = p.old + (bare_old and 0 or 1)
  p.new_rows = p.new + (bare_new and 0 or 1)
  return p
end

-- Does a change touch one of these rows of a side? Deleted lines were before
-- the line where they are missing.
local function is_touched(group, lines, first, count, rows)
  for i = first, first + #lines - 1 do
    if rows[i] then return true end
  end
  return #lines == 0 and (rows[first] or first >= count and rows[count - 1]) or false
end

-- A patch with the changes that touch some rows of the side "old" or "new", or
-- with `by_line` only the parts of them in these rows. Then the first new line
-- belongs to the first old one and so on, and what is left to the last.
-- Returns nothing if there are none, or else the patch, how many lines come and
-- go, and the old rows that go.
function M.pick(p, side, rows, by_line)
  local out, gone, old, new, added, removed = {}, {}, 0, 0, 0, 0
  -- The last line of the new side if it has no end: its place in `out`, its text,
  -- and whether it stays.
  local is_all, open = true, nil
  -- A line without an end cannot be followed by another one.
  local function close()
    if not open then return end
    if open.stays then
      out[open.at] = "-" .. open.text .. "\n"
      out[#out + 1] = "+" .. open.text .. "\n"
    else
      out[open.at + 1] = ""
    end
    open = nil
  end
  local function put(sign, line, bare)
    if sign ~= "-" then close() end
    local at = #out + 1
    out[at] = sign .. line .. "\n"
    if bare then
      out[at + 1] = BARE
      if sign ~= "-" then open = { at = at, text = line, stays = sign == " " } end
    end
    if sign ~= "-" then new = new + 1 end
    if sign ~= "+" then old = old + 1 end
  end
  for _, part in ipairs(p.parts) do
    if part.text then
      -- What has no end here is the last line of both sides.
      close()
      out[#out + 1] = part.text
      if part.bare then out[#out + 1] = BARE end
      old, new = old + part.count, new + part.count
    else
      local minus, plus = part.minus, part.plus
      local own = side == "new" and plus or minus
      local first, count = part[side], p[side]
      local whole = is_touched(part, own, first, count, rows)
      for i = 1, math.max(#minus, #plus) do
        local wanted = whole
        if by_line and #own > 0 then wanted = rows[first + math.min(i, #own) - 1] end
        local bare = part.bare_minus and i == #minus
        if wanted then
          if minus[i] then
            put("-", minus[i], bare)
            gone[part.old + i - 1] = true
          end
          if plus[i] then put("+", plus[i], part.bare_plus and i == #plus) end
          removed, added = removed + (minus[i] and 1 or 0), added + (plus[i] and 1 or 0)
        else
          is_all = false
          if minus[i] then put(" ", minus[i], bare) end
        end
      end
    end
  end
  -- Empty files come and go without any lines.
  local is_empty = #p.parts == 0 and (p.is_new or p.is_deleted)
  if added + removed == 0 and not is_empty then return nil end
  local text = {}
  for _, line in ipairs(p.header) do
    if p.is_deleted and not is_all then
      -- Some of it stays, so the file does, too.
      if line:find("^deleted file mode ") then
        line = nil
      elseif line == "+++ /dev/null" then
        line = text[#text]:gsub('^%-%-%- ("?)[ab]/', "+++ %1b/")
      end
    end
    text[#text + 1] = line
  end
  if #out > 0 then
    text[#text + 1] = ("@@ -%d,%d +%d,%d @@"):format(math.min(old, 1), old, math.min(new, 1), new)
  end
  return table.concat(text, "\n") .. "\n" .. table.concat(out), added, removed, gone
end

-- Are some of these old rows different in the new text?
function M.has_changed(p, rows)
  for _, part in ipairs(p.parts) do
    for i = 0, #(part.minus or {}) - 1 do
      if rows[part.old + i] then return true end
    end
  end
  return false
end

-- The rows of the side "old" where these rows of the side "new" come from.
-- Lines that are gone belong to the one before, or the line after them.
function M.back(p, rows)
  local out, old, new = {}, 0, 0
  for _, part in ipairs(p.parts) do
    if part.text then
      for i = 0, part.count - 1 do
        if rows[new + i] then out[old + i] = true end
      end
      old, new = old + part.count, new + part.count
    else
      local lost, come = #part.minus, #part.plus
      local whole = is_touched(part, part.plus, new, p.new, rows)
      for i = 0, lost > 0 and math.max(lost, come) - 1 or -1 do
        if come == 0 and whole or rows[new + math.min(i, come - 1)] and come > 0 then
          out[old + math.min(i, lost - 1)] = true
        end
      end
      old, new = old + #part.minus, new + #part.plus
    end
  end
  -- The empty line at the end.
  if rows[new] then out[old] = true end
  return out
end

return M
