-- Shows Markdown as it will look, in a tab beside the text. Each window has at
-- most one preview, which follows the Markdown file that is used.
local markdown = require "Remex Markdown Preview.markdown"

local MARKDOWN = "text.html.markdown"
-- Longer texts would block the editor for too long.
local MAX_SIZE = 3000000
-- Code after so many lines has no colors, as they take most of the time.
local MAX_COLORED = 3000

local STYLE = [[
body { font-family: system; line-height: 1.5; padding: 4px 20px 40px }
h1 { font-size: 1.9em; line-height: 1.3; padding-bottom: 5px }
h2 { font-size: 1.5em; line-height: 1.3; padding-bottom: 4px }
h3 { font-size: 1.25em; line-height: 1.3 }
h1, h2 { border-bottom: 1px solid color(var(--foreground) alpha(0.2)) }
p, ul, ol, pre, table, blockquote { margin-top: 0; margin-bottom: 0.9em }
h1, h2, h3, h4, h5, h6 { margin-top: 1.1em; margin-bottom: 0.6em }
ul, ol { padding-left: 28px }
ul { list-style-type: disc }
ol { list-style-type: decimal }
li ul, li ol, .last { margin-bottom: 0 }
.todo { list-style-type: "☐" }
.done { list-style-type: "☑" }
code, kbd { font-size: 0.92em; padding: 1px 4px; border-radius: 4px;
  background-color: color(var(--foreground) alpha(0.1)) }
pre { font-size: 0.92em; padding: 10px 12px; border-radius: 6px; white-space: pre-wrap;
  background-color: color(var(--foreground) alpha(0.07)) }
pre code { font-size: 1em; padding: 0; background-color: transparent }
blockquote { margin-left: 0; margin-right: 0; padding-left: 14px;
  border-left: 3px solid color(var(--foreground) alpha(0.25)); color: color(var(--foreground) alpha(0.7)) }
th, td { padding: 4px 10px; border: 1px solid color(var(--foreground) alpha(0.2)) }
th { background-color: color(var(--foreground) alpha(0.07)) }
hr { margin: 1.4em 0 }
.name { font-weight: bold }
.value { margin-left: 24px }
]]

local settings = remex.load_settings("Remex Markdown Preview.sublime-settings")
-- By the id of the window.
local previews = {}

local function is_markdown(view)
  return view ~= nil and view:is_valid() and view:match_selector(0, MARKDOWN)
end

-- Addresses

local function percent_decode(s)
  return (s:gsub("%%(%x%x)", function(x) return string.char(tonumber(x, 16)) end))
end

local function file_url(path)
  return "file://" .. path:gsub("[^%w/._~%-]", function(c) return ("%%%02X"):format(c:byte()) end)
end

local function is_file(path)
  local f = io.open(path, "rb")
  if not f then return false end
  -- A folder can be opened, but not read.
  local _, problem = f:read(0)
  f:close()
  return problem == nil
end

-- The file that an address without a scheme stands for. One that begins with
-- `/` may be meant from the top of the project.
local function local_path(view, address)
  local own = view:file_name()
  local path = percent_decode((address:gsub("[?#].*", "")))
  if path == "" or not own then return nil end
  if path:sub(1, 1) ~= "/" then return own:match("^.*/") .. path end
  local window = view:window()
  for _, folder in ipairs(window and window:folders() or {}) do
    if own:sub(1, #folder + 1) == folder .. "/" and is_file(folder .. path) then return folder .. path end
  end
  return path
end

local function scheme(address)
  local s = address:match("^(%a[%w+.%-]*):")
  return s and s:lower()
end

local on_the_web = { http = true, https = true, mailto = true }

local function follow_link(p, href)
  local view = p.view
  if href:sub(1, 1) == "#" then
    local line = p.anchors[percent_decode(href:sub(2))]
    if line then p.sheet:show("line-" .. line, true) end
    return
  end
  if scheme(href) then
    if on_the_web[scheme(href)] then return remex.open_url(href) end
    return remex.status_message("The preview does not open " .. href)
  end
  local path = view:is_valid() and local_path(view, href)
  if not path then return remex.status_message("Save the file first, as this link depends on its folder") end
  if not is_file(path) then return remex.status_message("There is no file " .. path) end
  p.window:focus_view(view)
  -- Where to go once the preview shows that file.
  p.wanted = href:match("#(.+)$")
  p.window:open_file(path)
end

-- Pictures from the web are not loaded, but there is a link to them.
local function picture(view)
  return function(a, in_link)
    local source, alt = a.src or "", a.alt or ""
    local kind = scheme(source)
    if kind == "http" or kind == "https" then
      if alt == "" then alt = percent_decode(source:gsub("[?#].*", ""):match("^.*/(.*)$")) end
      local text = markdown.escape("[" .. (alt ~= "" and alt or "picture") .. "]")
      return in_link and text or '<a href="' .. markdown.escape(source) .. '">' .. text .. "</a>"
    end
    if not source:match("^data:image/") then
      local path = not kind and local_path(view, source)
      if not path then return markdown.escape(alt) end
      source = file_url(path)
    end
    local out = { '<img style="max-width: 100%" src="', markdown.escape(source), '" alt="', markdown.escape(alt), '"' }
    for _, name in ipairs { "width", "height" } do
      local n = (a[name] or ""):match("^%s*(%d%d?%d?%d?)%s*p?x?%s*$")
      if n then out[#out + 1] = (' %s="%s"'):format(name, n) end
    end
    if a.title then out[#out + 1] = ' title="' .. markdown.escape(a.title) .. '"' end
    out[#out + 1] = ">"
    return table.concat(out)
  end
end

-- Code gets the colors that it has in the text.
local function colored(view)
  local styles, plain, left = {}, view:style_for_scope("").foreground, MAX_COLORED
  local function color(scope)
    local c = styles[scope]
    if c == nil then
      c = view:style_for_scope(scope).foreground
      if c == plain then c = false end
      styles[scope] = c
    end
    return c
  end
  return function(node, language)
    local count = #node.text
    if not language or count == 0 or count > left then return nil end
    left = left - count
    local from = view:text_point(node.first - 1, 0)
    local to = view:line(view:text_point(node.first + count - 2, 0)):to()
    local text = view:substr({ from, to })
    local tokens, t = view:extract_tokens_with_scopes({ from, to }), 1
    local out, at, i = {}, from, 0
    for line in (text .. "\n"):gmatch("(.-)\n") do
      i = i + 1
      local own, length = node.text[i], utf8.len(line)
      -- What is before the code belongs to a list or a quote. Tabs there may
      -- have become spaces.
      local skipped = own and #line - #own
      if not length or not own or skipped < 0 or line:sub(skipped + 1) ~= own then return nil end
      local first, last = at + utf8.len(line:sub(1, skipped)), at + length
      while tokens[t] and tokens[t][1]:to() <= first do t = t + 1 end
      while tokens[t] and tokens[t][1]:from() < last do
        local a, b = math.max(tokens[t][1]:from(), first), math.min(tokens[t][1]:to(), last)
        local part = markdown.escape(line:sub(utf8.offset(line, a - at + 1), utf8.offset(line, b - at + 1) - 1))
        local c = color(tokens[t][2])
        out[#out + 1] = c and '<span style="color: ' .. c .. '">' .. part .. "</span>" or part
        if tokens[t][1]:to() > last then break end
        t = t + 1
      end
      out[#out + 1] = "\n"
      at = last + 1
    end
    return table.concat(out)
  end
end

-- The preview

local function name_of(view)
  local file = view:file_name()
  return file and file:match("[^/]*$") or view:name() ~= "" and view:name() or "untitled"
end

local function allowed(href)
  local s = scheme(href)
  return not s or on_the_web[s] or false
end

local function render(p)
  local view = p.view
  if view:size() > MAX_SIZE then
    p.lines, p.anchors = {}, {}
    return p.sheet:set_contents("<p>This text is too long for a preview.</p>")
  end
  local since = os.clock()
  local html, lines, anchors = markdown.render(view:text(), {
    ids = true, code = colored(view), image = picture(view), link = allowed,
  })
  p.lines, p.anchors, p.shown = lines, anchors, nil
  p.sheet:set_contents("<style>" .. STYLE .. settings:get("style", "") .. "</style><body>" .. html .. "</body>")
  p.took = os.clock() - since
end

-- Shows the part of the preview that belongs to the cursor.
local function follow_cursor(p)
  if not settings:get("follow_cursor", true) or p.waiting then return end
  local sel = p.view:sel()[1]
  if not sel then return end
  local row = p.view:rowcol(sel[2]) + 1
  -- The last block that begins before it.
  local a, b = 1, #p.lines
  while a <= b do
    local m = (a + b) // 2
    if p.lines[m] <= row then a = m + 1 else b = m - 1 end
  end
  local line = p.lines[b]
  if line and line ~= p.shown then
    p.shown = line
    p.sheet:show("line-" .. line)
  end
end

local function show(p, view)
  p.view = view
  p.sheet:set_name("Preview of " .. name_of(view))
  render(p)
  local line = p.wanted and p.anchors[percent_decode(p.wanted)]
  p.wanted = nil
  if line then
    p.shown = line
    p.sheet:show("line-" .. line, true)
  else
    follow_cursor(p)
  end
end

local function preview_of(view)
  local window = view:window()
  local p = window and previews[window.id]
  if p and p.sheet:is_valid() then return p end
end

local function open(window)
  local view = window:active_view()
  local p = { window = window, view = view, lines = {}, anchors = {}, took = 0 }
  if window:num_groups() == 1 then
    p.split = true
    window:set_layout({ cols = { 0, 0.5, 1 }, rows = { 0, 1 }, cells = { { 0, 0, 1, 1 }, { 1, 0, 2, 1 } } })
  end
  p.sheet = window:new_html_sheet("Preview", "", {
    group = (window:active_group() + 1) % window:num_groups(),
    on_navigate = function(href) follow_link(p, href) end,
    on_close = function()
      if previews[window.id] == p then previews[window.id] = nil end
      -- The second half goes away again if it was only made for this.
      if p.split and window:is_valid() and window:num_groups() == 2 and #window:sheets_in_group(1) == 0 then
        window:set_layout({ cols = { 0, 1 }, rows = { 0, 1 }, cells = { { 0, 0, 1, 1 } } })
      end
    end,
  })
  previews[window.id] = p
  window:focus_view(view)
  show(p, view)
end

remex.window_command("markdown_preview", function(window)
  local p = previews[window.id]
  if p and p.sheet:is_valid() then p.sheet:close() else open(window) end
end, {
  is_enabled = function(window)
    return previews[window.id] ~= nil or is_markdown(window:active_view())
  end,
})

-- A file that is opened becomes active first, and has its text and syntax later.
for _, event in ipairs { "activated", "load" } do
  remex.on(event, function(view)
    local p = preview_of(view)
    if p and p.view ~= view and view == p.window:active_view() and is_markdown(view) then show(p, view) end
  end)
end

remex.on("modified", function(view)
  local p = preview_of(view)
  if not p or p.view ~= view or p.waiting then return end
  p.waiting = true
  -- Long texts take longer, so they are done less often.
  remex.set_timeout(function()
    p.waiting = false
    if p.sheet:is_valid() and p.view:is_valid() then
      render(p)
      follow_cursor(p)
    end
  end, math.floor(math.max(100, math.min(p.took * 5000, 3000))))
end)

remex.on("selection_modified", function(view)
  local p = preview_of(view)
  if p and p.view == view then follow_cursor(p) end
end)

remex.on("post_save", function(view)
  local p = preview_of(view)
  -- It may have a name only now, and with it a folder for pictures.
  if p and p.view == view and is_markdown(view) then show(p, view) end
end)

remex.on("close", function(view)
  for _, p in pairs(previews) do
    if p.view == view and p.sheet:is_valid() then
      -- Not while the tab of the text is being closed.
      remex.set_timeout(function()
        if p.sheet:is_valid() and not p.view:is_valid() then p.sheet:close() end
      end)
    end
  end
end)

-- Nobody would update them any more.
remex.on("unload", function()
  for _, p in pairs(previews) do
    if p.sheet:is_valid() then p.sheet:close() end
  end
end)
