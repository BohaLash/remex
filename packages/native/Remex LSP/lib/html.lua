-- Turns what servers say into HTML for popups. All of it is text that nobody
-- checked: nothing of it may become a tag, and links only lead to the web.

local M = {}

local MAX = 20000

function M.escape(text)
  return (text:gsub("[&<>\"']", { ["&"] = "&amp;", ["<"] = "&lt;", [">"] = "&gt;", ['"'] = "&quot;", ["'"] = "&#39;" }))
end

function M.is_web(link) return link:match("^https?://[^%s]+$") ~= nil end

-- Runs of text that belong together, the first that fits.
local marks = {
  { "^\\(%p)", function(c) return M.escape(c) end },
  { "^``%s?(.-)%s?``", function(t) return "<code>" .. M.escape(t) .. "</code>" end },
  { "^`([^`]+)`", function(t) return "<code>" .. M.escape(t) .. "</code>" end },
  { "^!?%[([^%[%]]*)%]%(<?([^%s()<>]*[^%s<>)]*)>?[^()]*%)", function(t, link)
    if not M.is_web(link) then return M.inline(t) end
    return '<a href="' .. M.escape(link) .. '">' .. M.inline(t) .. "</a>"
  end },
  { "^<(https?://[^%s<>]+)>", function(link)
    return '<a href="' .. M.escape(link) .. '">' .. M.escape(link) .. "</a>"
  end },
  { "^%*%*([^%s*].-)%*%*", function(t) return "<b>" .. M.inline(t) .. "</b>" end },
  { "^__([^%s_].-)__", function(t) return "<b>" .. M.inline(t) .. "</b>" end },
  { "^%*([^%s*][^*]*)%*", function(t) return "<i>" .. M.inline(t) .. "</i>" end },
}

function M.inline(text)
  local out, at = {}, 1
  while at <= #text do
    local next = text:find("[\\`!%[<*_]", at)
    if next ~= at then
      out[#out + 1] = M.escape(text:sub(at, (next or #text + 1) - 1))
      at = next or #text + 1
    else
      local found
      for _, mark in ipairs(marks) do
        local first, last, a, b = text:find(mark[1], at)
        if first then
          out[#out + 1], at, found = mark[2](a, b), last + 1, true
          break
        end
      end
      if not found then
        out[#out + 1] = M.escape(text:sub(at, at))
        at = at + 1
      end
    end
  end
  return table.concat(out)
end

function M.plain(text) return (M.escape(text):gsub("\n", "<br>")) end

function M.code(text) return '<div class="code">' .. M.escape(text) .. "</div>" end

function M.markdown(text)
  local out, block, fence, code = {}, {}, nil, {}
  local function finish()
    if #block > 0 then out[#out + 1] = "<p>" .. table.concat(block, " ") .. "</p>" end
    block = {}
  end
  for line in (text .. "\n"):gmatch("(.-)\r?\n") do
    local mark = line:match("^%s*(```+)") or line:match("^%s*(~~~+)")
    if fence then
      if mark and mark:sub(1, #fence) == fence then
        out[#out + 1], fence, code = M.code(table.concat(code, "\n")), nil, {}
      else
        code[#code + 1] = line
      end
    elseif mark then
      finish()
      fence = mark
    elseif line:match("^%s*$") then
      finish()
    elseif line:match("^%s*[-*_][-*_%s]*[-*_][-*_%s]*[-*_]%s*$") then
      finish()
      out[#out + 1] = "<hr>"
    elseif line:match("^#+%s") then
      finish()
      out[#out + 1] = "<p><b>" .. M.inline(line:gsub("^#+%s+", "")) .. "</b></p>"
    elseif line:match("^%s*[-*+]%s") then
      finish()
      out[#out + 1] = "<div>• " .. M.inline(line:gsub("^%s*[-*+]%s+", "")) .. "</div>"
    else
      local hard = line:match("  $") and "<br>" or ""
      block[#block + 1] = M.inline(line:match("^%s*(.-)%s*$")) .. hard
    end
  end
  finish()
  if fence then out[#out + 1] = M.code(table.concat(code, "\n")) end
  return table.concat(out)
end

-- Contents of a hover or documentation: a text, `{ language, value }`,
-- `{ kind, value }`, or a list of them.
function M.contents(c)
  if type(c) == "string" then
    if #c > MAX then c = c:sub(1, (utf8.offset(c, 0, MAX + 1) or 1) - 1) .. " …" end
    return M.markdown(c)
  end
  if type(c) ~= "table" then return "" end
  if type(c.value) == "string" then
    if c.language then return c.value ~= "" and M.code(c.value:sub(1, MAX)) or "" end
    if c.kind == "markdown" then return M.contents(c.value) end
    return c.value ~= "" and "<p>" .. M.plain(c.value:sub(1, MAX)) .. "</p>" or ""
  end
  local out = {}
  for _, x in ipairs(c) do out[#out + 1] = M.contents(x) end
  return table.concat(out)
end

M.style = [[<style>
body { margin: 8px; } p { margin: 0 0 6px 0; }
.code { font-family: monospace; white-space: pre-wrap; margin-bottom: 6px; }
.error { color: var(--redish); } .warning { color: var(--yellowish); } .info { color: var(--bluish); }
</style>]]

return M
