-- Patterns for files, as servers name those that they want to hear of.

local M = {}

-- More alternatives than this are not a sensible pattern.
local MANY = 200

-- `a.{b,c}` stands for `a.b` and `a.c`.
local function expand(pattern, out)
  if #out >= MANY then return out end
  local first, last = pattern:find("%b{}")
  if not first then
    out[#out + 1] = pattern
    return out
  end
  local depth, from = 0, first + 1
  for i = first + 1, last do
    local c = pattern:sub(i, i)
    if (c == "," or i == last) and depth == 0 then
      expand(pattern:sub(1, first - 1) .. pattern:sub(from, i - 1) .. pattern:sub(last + 1), out)
      from = i + 1
    elseif c == "{" then
      depth = depth + 1
    elseif c == "}" then
      depth = depth - 1
    end
  end
  return out
end

-- What fits a part of a path, as a pattern of Lua.
local function part(glob)
  glob = glob:gsub("%*+", "*")
  local out, i = {}, 1
  while i <= #glob do
    local c = glob:sub(i, i)
    local set = c == "[" and glob:match("^%[!?[^%]]+%]", i)
    if set then
      out[#out + 1] = "[" .. (set:sub(2, 2) == "!" and "^" or "") .. set:gsub("^%[!?", ""):sub(1, -2):gsub("[%%^]", "%%%0") .. "]"
      i = i + #set - 1
    else
      out[#out + 1] = c == "*" and ".*" or c == "?" and "." or c:gsub("%p", "%%%0")
    end
    i = i + 1
  end
  return "^" .. table.concat(out) .. "$"
end

local function split(path)
  local parts = {}
  for p in path:gmatch("[^/]+") do parts[#parts + 1] = p end
  return parts
end

local function fits(glob, i, path, j)
  while glob[i] do
    if glob[i] == "**" then
      if not glob[i + 1] then return true end
      for k = j, #path do
        if fits(glob, i + 1, path, k) then return true end
      end
      return false
    end
    if not path[j] or not path[j]:find(glob[i]) then return false end
    i, j = i + 1, j + 1
  end
  return path[j] == nil
end

-- Returns a function that tells whether a path fits. `base` is the folder that
-- the pattern counts from, unless it is a whole path.
function M.new(pattern, base)
  local all = {}
  if pattern:sub(1, 1) ~= "/" then pattern = base .. "/" .. pattern end
  for i, p in ipairs(expand(pattern, {})) do
    local parts = {}
    for _, x in ipairs(split(p)) do
      if x ~= "**" or parts[#parts] ~= "**" then parts[#parts + 1] = x == "**" and x or part(x) end
    end
    -- Most files are ruled out by how they end.
    all[i] = { parts = parts, ending = p:match("[^*?%]/]*$") }
  end
  return function(path)
    local names
    for _, g in ipairs(all) do
      if g.ending == "" or path:sub(-#g.ending) == g.ending then
        names = names or split(path)
        if fits(g.parts, 1, names, 1) then return true end
      end
    end
    return false
  end
end

return M
