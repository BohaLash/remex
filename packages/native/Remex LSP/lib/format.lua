-- Formatting, also before a file is saved.

local text = require "Remex LSP.lib.text"

local WHOLE, PART = "documentFormattingProvider", "documentRangeFormattingProvider"

return function(lsp)
  local M = {}

  -- `done` gets how many places were changed, or nil and what is wrong. Returns
  -- the session and the number of the question, to cancel it.
  function M.format(view, region, done)
    local what = region and PART or WHOLE
    local session = lsp.able(view, what)[1]
    if not session then
      return done(nil, region and "the server only formats whole files" or "no server can do this here")
    end
    local settings = view:settings()
    local options = {
      tabSize = settings:get("tab_size", 4),
      insertSpaces = settings:get("translate_tabs_to_spaces", false) == true,
    }
    session:flush()
    local before = session.edits
    local more = { options = options, range = region and text.to_range(view, region, session.encoding) or nil }
    local method = region and "textDocument/rangeFormatting" or "textDocument/formatting"
    return session, session:ask(method, view, nil, more, function(result, problem)
      if problem then return done(nil, tostring(problem.message)) end
      if not view:is_valid() or session.edits ~= before then return done(nil, "the text was changed meanwhile") end
      local list, wrong = text.to_edits(view, type(result) == "table" and result or {}, session.encoding)
      if not list then return done(nil, wrong) end
      if view:is_read_only() then return done(nil, "the text cannot be changed") end
      list = text.smaller(view, list)
      if #list > 0 then view:edit(list) end
      done(#list)
    end)
  end

  lsp.command("lsp_format", function() return { WHOLE, PART } end, function(view)
    local first = view:sel()[1]
    M.format(view, not first:is_empty() and first or nil, function(count, why)
      if not count then return lsp.say("not formatted: " .. why) end
      lsp.say(count == 0 and "already formatted" or "formatted")
    end)
  end)

  -- Before saving. What is still waiting, by the number of its buffer.
  local waiting = {}

  -- What the user wants to happen for a view: the kinds of actions and whether
  -- to format it. A server can have settings of its own.
  local function wishes(view)
    local kinds, format = {}, false
    local s = lsp.able(view, WHOLE)[1]
    if s then
      local own = s.server.format_on_save
      if own == nil then own = lsp.option("format_on_save") end
      format = own == true
    end
    if #lsp.able(view, "codeActionProvider") > 0 then
      for _, kind in ipairs(type(lsp.option("actions_on_save")) == "table" and lsp.option("actions_on_save") or {}) do
        if type(kind) == "string" and kind ~= "" then kinds[#kinds + 1] = kind end
      end
    end
    return (format or #kinds > 0) and { kinds = kinds, format = format } or nil
  end

  local function prepare(view, wish, done)
    local buffer = view:buffer_id()
    if waiting[buffer] then return end
    local over, session, question = false, nil, nil
    local function finish(why)
      if over then return end
      over, waiting[buffer] = true, nil
      -- An answer that comes later must not change the text any more.
      if session then session:cancel(question) end
      done(why)
    end
    waiting[buffer] = finish
    remex.set_timeout(function() finish("the server took too long") end, tonumber(lsp.option("save_timeout")) or 1000)
    local step = 0
    local function next_step(_, why)
      if over then return end
      if not view:is_valid() then return finish() end
      if why then remex.log("LSP: before saving: " .. why) end
      step = step + 1
      local kind = wish.kinds[step]
      if kind then
        return lsp.actions.find(view, remex.region(0, view:size()), kind, function(found)
          if over or not found[1] then return next_step() end
          lsp.actions.perform(view:window(), found[1].session, found[1].action, next_step)
        end)
      end
      if not wish.format or step > #wish.kinds + 1 then return finish() end
      session, question = M.format(view, nil, function(count, problem)
        finish(not count and problem or nil)
      end)
    end
    next_step()
  end

  remex.on("text_command", function(view, name, args)
    if name == "save" then
      if wishes(view) then return "lsp_save", { args = args } end
    elseif name == "save_all" then
      for _, v in ipairs(view:window() and view:window():views() or {}) do
        if v:is_dirty() and wishes(v) then return "lsp_save", { all = true } end
      end
    elseif next(waiting) and (name:match("^close") or name == "exit") then
      -- Someone who saves and closes at once is not to be asked about it.
      for _, finish in pairs(waiting) do finish() end
    end
  end)

  remex.text_command("lsp_save", function(view, args)
    local window = view:window()
    for _, v in ipairs(args.all and window:views() or { view }) do
      if not args.all or v:is_dirty() and not v:is_scratch() and v:file_name() then
        local function save(why)
          if not v:is_valid() then return end
          v:run_command("save", args.args)
          if why then lsp.say("saved without formatting: " .. why) end
        end
        local wish = wishes(v)
        if wish then prepare(v, wish, save) else save() end
      end
    end
  end)

  return M
end
