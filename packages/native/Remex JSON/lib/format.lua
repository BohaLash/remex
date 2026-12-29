-- Reads JSON in pieces, and writes it with other blanks between its tokens. All
-- else stays as it is: numbers, escapes, the order of names, and comments.

local byte, find, sub, concat = string.byte, string.find, string.sub, table.concat

-- How much is read at once. That takes one or two milliseconds.
local PIECE = 1 << 15
-- With more levels the indentation could take a thousand times the room of the text.
local DEEPEST = 500

-- What comes next: a value, a value or the end of a list, a name or the end of an
-- object, a colon, or a comma or an end.
local VALUE, ITEM, NAME, COLON, COMMA = 1, 2, 3, 4, 5

local WORDS = { ["true"] = true, ["false"] = true, ["null"] = true }

local function is_word(s)
  if WORDS[s] then return true end
  s = s:match("^(.*)[eE][+-]?%d+$") or s
  return (find(s, "^-?%d+$") or find(s, "^-?%d+%.%d+$")) and not find(s, "^-?0%d")
end

-- `read(n)` returns up to `n` more characters, and "" at the end. `write(new, old,
-- rest)` gets piece by piece what is to replace the text `old`, and what was read
-- behind that already. It may return a reason to stop. `first` is a line break with
-- the indentation of the first line, to which each level adds `indent`. Without
-- `indent` all goes into one line. Returns nothing, or what is wrong and the text
-- from there on.
return function(read, write, first, indent)
  local text, at, ended = read(PIECE), 1, false
  -- The byte at this place, the end of the last token, and where the last one in
  -- quotes begins and ends.
  local c, done, quote, closed = byte(text), 1, nil, nil
  local out, n = {}, 0
  -- How long `out` was after a bracket was opened, and after a comment that only
  -- ends with its line. While it still is, nothing came behind them.
  local opened, broken = -1, -1
  local state, depth, objects, some = VALUE, 0, {}, false
  -- What a new line of this level begins with, and what is before the next token.
  local lines = { [0] = indent and first or "" }
  local line, gap, space = lines[0], "", indent and " " or ""

  local function wrong(from, what)
    if quote and find(sub(text, quote, closed), "\n", 1, true) then
      from, what = quote, "this quote is never closed"
    end
    local close = objects[depth] and "“}”" or "“]”"
    return what or ({ "a value", "a value or " .. close, "a name in quotes or " .. close, "“:”",
      "“,” or " .. close })[state] .. " is expected here", sub(text, from)
  end

  while true do
    -- The last byte of a value or name if it was read to its end, and the two bytes
    -- behind it. Reading these at once saves a lot of time.
    local last, mark, after
    if c == 34 then -- "
      if state > NAME then return wrong(at) end
      last = find(text, '"', at + 1, true)
      local before
      if last then before, _, mark, after = byte(text, last - 1, last + 2) end
      if before == 92 then -- \
        repeat
          before = last - 1
          while byte(text, before) == 92 do before = before - 1 end
          if (last - before) & 1 == 1 then break end
          last = find(text, '"', last + 1, true)
        until not last
        if last then mark, after = byte(text, last + 1, last + 2) end
      end
      if last then quote, closed = at, last elseif ended then return "this quote is never closed", sub(text, at) end
    elseif c == 32 or c == 10 or c == 13 or c == 9 then
      at = find(text, "[^ \n\r\t]", at + 1) or #text + 1
      c = byte(text, at)
      goto next
    elseif c == 44 then -- ,
      if state ~= COMMA then return wrong(at) end
      if broken == n then
        n = n + 1
        out[n] = indent and line or first
      end
      n, at, gap = n + 1, at + 1, line
      out[n] = ","
      state, done, c = objects[depth] and NAME or ITEM, at, byte(text, at)
      goto next
    elseif c == 58 then -- :
      if state ~= COLON then return wrong(at) end
      if broken == n then
        n = n + 1
        out[n] = indent and line or first
      end
      n, at, state, gap = n + 1, at + 1, VALUE, space
      out[n] = ":"
      done, c = at, byte(text, at)
      goto next
    elseif c == 123 or c == 91 then -- { [
      if state > ITEM then return wrong(at) end
      if depth == DEEPEST then return "this is nested too deeply", sub(text, at) end
      depth, at = depth + 1, at + 1
      out[n + 1], out[n + 2] = gap, c == 123 and "{" or "["
      n = n + 2
      opened, objects[depth], state = n, c == 123, c == 123 and NAME or ITEM
      line = lines[depth]
      if not line then
        line = indent and lines[depth - 1] .. indent or ""
        lines[depth] = line
      end
      gap, done, c = line, at, byte(text, at)
      goto next
    elseif c == 125 or c == 93 then -- } ]
      if state == VALUE or state == COLON or objects[depth] ~= (c == 125) then return wrong(at) end
      depth, at = depth - 1, at + 1
      line = lines[depth]
      if opened ~= n then
        n = n + 1
        out[n] = broken == n - 1 and not indent and first or line
      end
      n = n + 1
      out[n] = c == 125 and "}" or "]"
      if depth > 0 then state = COMMA else state, gap, some = VALUE, first, true end
      done, c = at, byte(text, at)
      goto next
    elseif c == 47 then -- /
      local kind, stop = byte(text, at + 1), nil
      if kind == 47 then
        stop = find(text, "\n", at, true) or ended and #text + 1
        if stop and byte(text, stop - 1) == 13 then stop = stop - 1 end
      elseif kind == 42 then
        _, stop = find(text, "*/", at + 2, true)
        if not stop and ended then return "this comment is never closed", sub(text, at) end
        -- Whether the line ends here matters, too.
        stop = stop and (ended or find(text, "[^ \t\r]", stop + 1)) and stop + 1
      elseif kind or ended then
        return wrong(at)
      end
      if stop then
        local own = find(text, "\n", done, true)
        local here = not indent and "" or (own and own < at) and line or " "
        if broken == n then here = indent and line or first end
        if n == 0 and depth == 0 and not some and gap == "" then here = "" end
        out[n + 1], out[n + 2] = here, sub(text, at, stop - 1)
        n = n + 2
        if kind == 47 then
          gap, broken = indent and line or first, n
        else
          gap = not indent and "" or find(text, "^[ \t\r]*\n", stop) and line or " "
        end
        at, done, c = stop, stop, byte(text, stop)
        goto next
      end
    elseif c then
      if state > ITEM then return wrong(at) end
      if c > 48 and c < 58 then
        _, last = find(text, "^%d*%.?%d*", at + 1)
        c, mark, after = byte(text, last, last + 2)
      end
      -- Other numbers and words, and those that end with the piece.
      if not (mark == 44 or mark == 125 or mark == 93 or mark == 10) or c == 46 then
        _, last = find(text, "^[%w.+-]+", at)
        if not last then return wrong(at) end
        mark, after = byte(text, last + 1, last + 2)
        if not mark and not ended then
          last = nil
        elseif not is_word(sub(text, at, last)) then
          return wrong(at, "this is no value")
        end
      end
    elseif ended then
      break
    end

    if not last then
      -- The next piece. A long token must not be looked through again and again.
      local why = done > 1 and write(concat(out, "", 1, n), sub(text, 1, done - 1), sub(text, done))
      if why then return why, sub(text, done) end
      opened, broken, n = opened == n and 0 or -1, broken == n and 0 or -1, 0
      local more = read(math.max(PIECE, #text - done))
      ended = more == ""
      text, at = sub(text, done) .. more, at - done + 1
      c, done, quote = byte(text, at), 1, nil
    elseif state == NAME then
      -- Mostly the colon is there, too, and the blank behind it.
      if mark ~= 58 then
        state = COLON
      elseif after == 32 and indent then
        last, state, mark, after = last + 2, VALUE, byte(text, last + 3), nil
      else
        last, state, mark = last + 1, VALUE, after
      end
      out[n + 1], out[n + 2] = gap, sub(text, at, last)
      n, at, done, c = n + 2, last + 1, last + 1, mark
      gap = byte(text, last) == 32 and "" or space
    else
      if depth == 0 then
        state, some = VALUE, true
      elseif mark == 44 then
        last, state, mark = last + 1, objects[depth] and NAME or ITEM, after
      else
        state = COMMA
      end
      out[n + 1], out[n + 2] = gap, sub(text, at, last)
      n, at, done, c = n + 2, last + 1, last + 1, mark
      gap = line
      if depth == 0 then gap = first end
    end
    ::next::
  end
  if depth > 0 or not some then return wrong(at) end
  -- A line break at the end stays.
  local rest = sub(text, done)
  local why = write(concat(out, "", 1, n) .. (find(rest, "\n", 1, true) and first or ""), text, "")
  if why then return why, rest end
end
