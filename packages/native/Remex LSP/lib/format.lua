-- Formatting, also before a file is saved.

local text = require "Remex LSP.lib.text"

local WHOLE, PART = "documentFormattingProvider", "documentRangeFormattingProvider"

return function(lsp)
  local M = {}

  -- `done` gets how many places were changed, or nil and what is wrong. Returns
  -- the session and the number of the question, to cancel it. With `is_wanted` it
  -- is asked before anything changes.
  function M.format(view, region, done, is_wanted)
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
      if is_wanted and not is_wanted() then return end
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

  -- Before saving, which waits for it.
  remex.on("pre_save", function(view, wait)
    local wish = wait and wishes(view)
    if not wish then return end
    local limit = tonumber(lsp.option("save_timeout")) or 1000
    -- The timer below is first, and says who took too long.
    local save, is_waiting = wait(limit + 500)
    local session, question
    local function finish(why)
      if not is_waiting() then return end
      if session then session:cancel(question) end
      save()
      if why then lsp.say("saved without formatting: " .. why) end
    end
    remex.set_timeout(function() finish("the server took too long") end, limit)
    local step = 0
    local function next_step(_, why)
      if not is_waiting() then return end
      if why then remex.log("LSP: before saving: " .. why) end
      step = step + 1
      local kind = wish.kinds[step]
      if kind then
        return lsp.actions.find(view, remex.region(0, view:size()), kind, function(found)
          if not is_waiting() or not found[1] then return next_step() end
          lsp.actions.perform(view:window(), found[1].session, found[1].action, next_step)
        end)
      end
      if not wish.format or step > #wish.kinds + 1 then return finish() end
      session, question = M.format(view, nil, function(count, problem)
        finish(not count and problem or nil)
      end, is_waiting)
    end
    next_step()
  end)

  return M
end
