-- What servers add to the text on the screen: colors, hints between the words,
-- and the other places of the name at the caret.

local complete = require "Remex LSP.lib.complete"
local html = require "Remex LSP.lib.html"
local text = require "Remex LSP.lib.text"

local flags = remex.region_flags
-- After the last change, in milliseconds, and after the caret moved.
local DELAY, REST = 400, 250
-- With more than this a file only takes time.
local MANY_HINTS, MANY_TOKENS = 3000, 60000
-- Hints are for so many lines above and below what is on the screen.
local AROUND = 500

-- The colors of what a name stands for. The rest is known without a server.
local SCOPES = {
  namespace = "entity.name.namespace", type = "support.type", class = "support.class", enum = "support.type",
  interface = "support.type", struct = "support.type", typeParameter = "support.type", concept = "support.type",
  parameter = "variable.parameter", property = "variable.other.member", enumMember = "constant.other",
  ["function"] = "variable.function", method = "variable.function", macro = "support.function",
  builtinType = "storage.type", decorator = "variable.annotation",
  -- Code that is not compiled.
  comment = "comment",
}
local DEFINED = { ["function"] = "entity.name.function", method = "entity.name.function" }

local function views_of(view)
  local all = view:clones()
  all[#all + 1] = view
  return all
end

return function(lsp)
  local M = {}
  -- The scopes with regions, by the number of the buffer.
  local colored = {}

  function M.clear(view)
    for _, v in ipairs(views_of(view)) do
      v:erase_phantoms("lsp_hints")
      v:erase_regions("lsp_uses")
      for scope in pairs(colored[view:buffer_id()] or {}) do v:erase_regions("lsp_color " .. scope) end
    end
    colored[view:buffer_id()] = nil
  end

  local function show_hints(view, session, hints)
    local list = {}
    for _, h in ipairs(type(hints) == "table" and hints or {}) do
      if #list >= MANY_HINTS then break end
      local label = h.label
      if type(label) == "table" then
        local parts = {}
        for i, p in ipairs(label) do parts[i] = type(p) == "table" and tostring(p.value or "") or "" end
        label = table.concat(parts)
      end
      if type(label) == "string" and text.is_range { start = h.position, ["end"] = h.position } then
        if utf8.len(label) and utf8.len(label) > 40 then label = label:sub(1, utf8.offset(label, 40) - 1) .. "…" end
        local at = text.to_point(view, h.position, session.encoding)
        list[#list + 1] = { region = remex.region(at), html = '<span class="lsp_hint">' .. html.escape(text.trim(label)) .. "</span>" }
      end
    end
    for _, p in ipairs(list) do p.html = html.hint_style .. p.html end
    for _, v in ipairs(views_of(view)) do v:set_phantoms("lsp_hints", list) end
  end

  -- The numbers of a server count from one name to the next, in lines and units.
  local function show_colors(view, session, data)
    local legend = session.capabilities.semanticTokensProvider.legend
    local types, modifiers = legend.tokenTypes or {}, legend.tokenModifiers or {}
    local defines = 0
    for i, m in ipairs(modifiers) do
      if m == "definition" or m == "declaration" then defines = defines | 1 << (i - 1) end
    end
    local all, found = view:text(), {}
    -- The line that is looked at: its number, where it is in the bytes and
    -- characters, and itself if a unit is not a character there.
    local row, from, at, line = 0, 1, 0, nil
    local to = (all:find("\n", from, true) or #all + 1) - 1
    local function look()
      local s = all:sub(from, to)
      line = s:find("[\128-\255]") and s or nil
      return line and utf8.len(line) or #s
    end
    local size, column = look(), 0
    for i = 1, math.min(#data - 4, MANY_TOKENS * 5), 5 do
      local down, along, length = math.tointeger(data[i]), math.tointeger(data[i + 1]), math.tointeger(data[i + 2])
      if not down or not along or not length then return end
      if down > 0 then column = 0 end
      for _ = 1, down do
        if to >= #all then return end
        row, from, at = row + 1, to + 2, at + size + 1
        to = (all:find("\n", from, true) or #all + 1) - 1
        size = look()
      end
      column = column + along
      local a, b = column, column + length
      if line and session.encoding ~= "utf-32" then
        a, b = complete.characters(line, a, session.encoding), complete.characters(line, b, session.encoding)
      end
      local name = types[(math.tointeger(data[i + 3]) or -1) + 1]
      local scope = (math.tointeger(data[i + 4]) or 0) & defines ~= 0 and DEFINED[name] or SCOPES[name]
      if scope and b <= size then
        found[scope] = found[scope] or {}
        table.insert(found[scope], remex.region(at + a, at + b))
      end
    end
    local buffer = view:buffer_id()
    for scope in pairs(colored[buffer] or {}) do
      if not found[scope] then
        for _, v in ipairs(views_of(view)) do v:erase_regions("lsp_color " .. scope) end
      end
    end
    colored[buffer] = found
    for scope, regions in pairs(found) do
      for _, v in ipairs(views_of(view)) do
        v:add_regions("lsp_color " .. scope, regions, { scope = scope, flags = flags.no_fill | flags.no_outline | flags.color_text })
      end
      found[scope] = true
    end
  end

  -- Asks for what is not known of the text as it is now.
  local function refresh(file)
    local view = file.view
    if not view:is_valid() then return end
    local count = view:change_count()
    if file.marked == count then return end
    file.marked = count
    local function fresh() return view:is_valid() and view:change_count() == count and lsp.files[file.buffer] == file end
    local hints = lsp.option("inlay_hints") == true and lsp.able(view, "inlayHintProvider")[1]
    if hints then
      local seen = view:visible_region()
      local last = view:rowcol(view:size())
      local from, to = view:rowcol(seen[1]) - AROUND, view:rowcol(seen[2]) + AROUND
      local first = from > 0 and view:text_point(from, 0) or 0
      local region = remex.region(first, to < last and view:text_point(to, 0) or view:size())
      file.hinted = region
      local range = text.to_range(view, region, hints.encoding)
      hints:ask("textDocument/inlayHint", view, nil, { range = range }, function(result)
        if result and fresh() then show_hints(view, hints, result) end
      end)
    end
    local colors = lsp.option("semantic_highlighting") == true and lsp.able(view, "semanticTokensProvider")[1]
    local can = colors and colors.capabilities.semanticTokensProvider
    if type(can) == "table" and can.full and type(can.legend) == "table" then
      colors:ask("textDocument/semanticTokens/full", view, nil, nil, function(result)
        if type(result) == "table" and type(result.data) == "table" and fresh() then show_colors(view, colors, result.data) end
      end)
    end
  end

  local function wanted() return lsp.option("inlay_hints") == true or lsp.option("semantic_highlighting") == true end

  -- Soon, if the file is one that is shown. Others wait until they are.
  function M.later(file)
    if not wanted() then return end
    file.marks = (file.marks or 0) + 1
    local this = file.marks
    remex.set_timeout(function()
      if file.marks ~= this or lsp.files[file.buffer] ~= file or not file.view:is_valid() then return end
      for _, v in ipairs(views_of(file.view)) do
        local w = v:window()
        for group = 0, w and w:num_groups() - 1 or -1 do
          if w:active_view_in_group(group) == v then return refresh(file) end
        end
      end
    end, DELAY)
  end

  -- The server or the settings have something new to say.
  function M.again(file)
    file.marked = nil
    if not file.view:is_valid() then return end
    if lsp.option("inlay_hints") ~= true or lsp.option("semantic_highlighting") ~= true then M.clear(file.view) end
    M.later(file)
  end

  -- Other places of the name at the caret.
  local moved = 0
  function M.moved(view)
    moved = moved + 1
    local this = moved
    -- Another part of a long file.
    local file = lsp.files[view:buffer_id()]
    if file and file.hinted and lsp.option("inlay_hints") == true then
      local seen, known = view:visible_region(), file.hinted
      if seen[1] < known[1] or seen[2] > known[2] then
        file.marked, file.hinted = nil, nil
        M.later(file)
      end
    end
    if lsp.option("highlight_uses") == false then return view:erase_regions("lsp_uses") end
    remex.set_timeout(function()
      if this ~= moved or not view:is_valid() then return end
      local session, selection = lsp.able(view, "documentHighlightProvider")[1], view:sel()
      local at = #selection == 1 and selection[1]:is_empty() and selection[1][2]
      if not session or not at or not view:substr({ at - 1, at + 1 }):find("[%w_\128-\255]") then
        return view:erase_regions("lsp_uses")
      end
      local count = view:change_count()
      session:ask("textDocument/documentHighlight", view, at, nil, function(result)
        if this ~= moved or not view:is_valid() or view:change_count() ~= count then return end
        local regions = {}
        for _, h in ipairs(type(result) == "table" and result or {}) do
          if text.is_range(h.range) then regions[#regions + 1] = text.to_region(view, h.range, session.encoding) end
        end
        -- One alone says nothing.
        if #regions < 2 then return view:erase_regions("lsp_uses") end
        view:add_regions("lsp_uses", regions, { scope = "comment", flags = flags.no_fill | flags.hide_on_minimap })
      end)
    end, REST)
  end

  for name, caption in pairs { inlay_hints = "hints", semantic_highlighting = "colors of the server" } do
    remex.window_command("lsp_toggle_" .. name, function()
      local on = lsp.option(name) ~= true
      lsp.set_option(name, on)
      for _, file in pairs(lsp.files) do M.again(file) end
      lsp.say(caption .. (on and " are shown" or " are hidden"))
    end)
  end

  return M
end
