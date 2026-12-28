-- Takes some of the changes out of a patch.
--
-- The patches have the whole file as context. So Git only applies them if the
-- index still is what they were made from, and there is no guessing of places.
local M = {}

-- Reads what `git diff` tells about one file. `groups` are changes: lines that
-- go away (`minus`) and come (`plus`), and the numbers of the lines from 0
-- where they are before (`old`) and after (`new`).
function M.parse(text)
  local p = { header = {}, parts = {}, old = 0, new = 0 }
  local group, in_header = nil, true
  -- The last line, also of each side.
  local last, last_old, last_new
  for line in text:gmatch("([^\n]*)\n") do
    local sign = line:sub(1, 1)
    if in_header then
      if line:find("^Binary files ") or line == "GIT binary patch" then p.is_binary = true end
      if line:find("^new file mode ") then p.is_new = true end
      if line:find("^deleted file mode ") then p.is_deleted = true end
      if line:find("^new file mode 120000") then p.is_link = true end
      if line:find("^@@ ") then
        in_header = false
      elseif not line:find("^index ") and not line:find("^old mode ") and not line:find("^new mode ") then
        table.insert(p.header, line)
      end
    elseif sign == "\\" then
      last.bare = true
    elseif sign == " " then
      group, last = nil, { text = line:sub(2) }
      last_old, last_new = last, last
      table.insert(p.parts, last)
      p.old, p.new = p.old + 1, p.new + 1
    elseif sign == "+" or sign == "-" then
      if not group then
        group = { minus = {}, plus = {}, old = p.old, new = p.new }
        table.insert(p.parts, group)
      end
      last = { text = line:sub(2) }
      if sign == "+" then
        table.insert(group.plus, last)
        last_new = last
        p.new = p.new + 1
      else
        table.insert(group.minus, last)
        last_old = last
        p.old = p.old + 1
      end
    else
      -- Such as a file that became a link, which has two patches.
      p.is_binary = true
      break
    end
  end
  -- How many lines an editor shows. After the end of a line is another one.
  p.old_rows = p.old + (last_old and last_old.bare and 0 or 1)
  p.new_rows = p.new + (last_new and last_new.bare and 0 or 1)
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
  local is_all, open = true, nil
  local function put(sign, line)
    if sign ~= "-" and open then
      -- A line without an end cannot be followed by another one.
      if open.sign == "+" then
        open.bare = false
      else
        open.sign = "-"
        table.insert(out, { sign = "+", text = open.text })
      end
      open = nil
    end
    local entry = { sign = sign, text = line.text, bare = line.bare }
    table.insert(out, entry)
    if sign ~= "-" then
      new = new + 1
      if line.bare then open = entry end
    end
    if sign ~= "+" then old = old + 1 end
  end
  for _, part in ipairs(p.parts) do
    if part.text then
      put(" ", part)
    else
      local own = side == "new" and part.plus or part.minus
      local first, count = part[side], p[side]
      local whole = is_touched(part, own, first, count, rows)
      for i = 1, math.max(#part.minus, #part.plus) do
        local minus, plus = part.minus[i], part.plus[i]
        local wanted = whole
        if by_line and #own > 0 then wanted = rows[first + math.min(i, #own) - 1] end
        if wanted then
          if minus then
            put("-", minus)
            gone[part.old + i - 1] = true
          end
          if plus then put("+", plus) end
          removed, added = removed + (minus and 1 or 0), added + (plus and 1 or 0)
        else
          is_all = false
          if minus then put(" ", minus) end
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
  for _, line in ipairs(out) do
    text[#text + 1] = line.sign .. line.text
    if line.bare then text[#text + 1] = "\\ No newline at end of file" end
  end
  return table.concat(text, "\n") .. "\n", added, removed, gone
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
      if rows[new] then out[old] = true end
      old, new = old + 1, new + 1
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
