-- What a function takes, shown above a call while it is typed.

local complete = require "Remex LSP.lib.complete"
local html = require "Remex LSP.lib.html"

local WHAT = "signatureHelpProvider"
-- More about it than this is left to the popup under the mouse.
local MAX = 400

local function has(list, c)
  for _, x in ipairs(type(list) == "table" and list or {}) do
    if x == c then return true end
  end
  return false
end

-- Where in the label a parameter is. If only its text is known, it comes after
-- the ones before it, which may look alike.
local function place(label, parameters, n)
  local p = type(parameters) == "table" and type(parameters[n]) == "table" and parameters[n].label
  if type(p) == "string" and p ~= "" then
    local _, before = place(label, parameters, n - 1)
    local at = (before or 0) + 1
    while true do
      local first, last = label:find(p, at, true)
      if not first then return nil end
      -- `a` is not the one in `call(b, a)`.
      if not label:sub(first - 1, first - 1):find("[%w_]") and not label:sub(last + 1, last + 1):find("[%w_]") then
        return first, last
      end
      at = last + 1
    end
  elseif type(p) == "table" and math.type(p[1]) == "integer" and math.type(p[2]) == "integer" and utf8.len(label) then
    local a, b = complete.characters(label, p[1], "utf-16"), complete.characters(label, p[2], "utf-16")
    if b > a then return utf8.offset(label, a + 1), utf8.offset(label, b + 1) - 1 end
  end
end

local function short(documentation)
  local value = type(documentation) == "table" and documentation.value or documentation
  if type(value) ~= "string" then return "" end
  if #value > MAX then value = value:sub(1, (utf8.offset(value, 0, MAX + 1) or 1) - 1) .. " …" end
  local kind = type(documentation) == "table" and documentation.kind or "plaintext"
  return html.contents { kind = kind, value = value }
end

local function render(help)
  local all = type(help) == "table" and help.signatures
  if type(all) ~= "table" then return nil end
  local s = all[(math.tointeger(help.activeSignature) or 0) + 1] or all[1]
  if type(s) ~= "table" or type(s.label) ~= "string" then return nil end
  local label = s.label
  local n = math.tointeger(s.activeParameter) or math.tointeger(help.activeParameter) or 0
  local parameter = type(s.parameters) == "table" and s.parameters[n + 1] or nil
  local first, last = place(label, s.parameters, n + 1)
  local line = html.escape(label)
  if first then
    line = html.escape(label:sub(1, first - 1)) .. '<b class="info">' .. html.escape(label:sub(first, last)) .. "</b>"
      .. html.escape(label:sub(last + 1))
  end
  local more = #all > 1 and "<p><i>and " .. #all - 1 .. " more</i></p>" or ""
  return '<div class="code">' .. line .. "</div>" .. (type(parameter) == "table" and short(parameter.documentation) or "")
    .. short(s.documentation) .. more
end

return function(lsp)
  local M = {}
  -- What is shown: its view. And the question that is not answered yet.
  local shown, asked, count = nil, nil, 0
  local moved = 0
  -- What was typed since the last look, as that may be more than a letter.
  local letters = ""

  local function hide()
    if not shown then return end
    local view = shown
    shown = nil
    if view:is_valid() then view:hide_popup() end
  end

  local function ask(view, kind, letter, nothing)
    local session = lsp.able(view, WHAT)[1]
    if not session then return end
    if asked then asked.session:cancel(asked.id) end
    count = count + 1
    local this, at = count, lsp.caret(view)
    local context = { triggerKind = kind, triggerCharacter = letter, isRetrigger = shown ~= nil }
    asked = { session = session }
    asked.id = session:ask("textDocument/signatureHelp", view, at, { context = context }, function(help)
      if this ~= count then return end
      asked = nil
      if not view:is_valid() then return end
      local body = render(help)
      if not body then
        hide()
        if nothing then nothing() end
      elseif shown == view then
        view:update_popup(html.style .. body)
      else
        view:show_popup(html.style .. body, {
          at = at, above = true, max_width = 640, max_height = 240,
          on_navigate = function(link) if html.is_web(link) then remex.open_url(link) end end,
          on_hide = function() shown = nil end,
        })
        shown = view
      end
    end)
  end

  -- Something was typed. The caret has not moved yet.
  function M.typed(view, changes)
    local small = #changes == 1 and #changes[1].text <= 2 and #changes[1].text > 0
    if not shown and (not small or lsp.option("show_signatures") == false) then return end
    if small then letters = letters .. changes[1].text end
    remex.set_timeout(function() if view:is_valid() then M.look(view) end end)
  end

  -- Asks if the letter before the caret begins a call, or if one is shown.
  function M.look(view)
    moved = moved + 1
    local typed
    typed, letters = letters, ""
    local selection = view:sel()
    if #selection ~= 1 then return hide() end
    local at = selection[1]:from()
    local before = at > 0 and view:substr({ at - 1, at }) or ""
    local session = lsp.able(view, WHAT)[1]
    local can = session and session.capabilities[WHAT]
    if type(can) ~= "table" then return end
    for letter in typed:gmatch("%p") do
      if has(can.triggerCharacters, letter) then before = letter end
    end
    if has(can.triggerCharacters, before) or shown and has(can.retriggerCharacters, before) then
      ask(view, 2, before)
    elseif shown then
      ask(view, 3)
    end
  end

  -- The caret went elsewhere, maybe to another parameter or out of the call.
  function M.moved(view)
    if shown ~= view then return end
    moved = moved + 1
    local this = moved
    remex.set_timeout(function()
      if this == moved and shown == view and view:is_valid() then ask(view, 3) end
    end, 50)
  end

  lsp.command("lsp_signature", WHAT, function(view)
    ask(view, 1, nil, function() lsp.say("there is no call here") end)
  end)

  return M
end
