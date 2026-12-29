-- Fixes and other changes that servers offer for a place.

local edits = require "Remex LSP.lib.edits"
local problems = require "Remex LSP.lib.problems"
local text = require "Remex LSP.lib.text"

-- Commands that only show something in other editors.
local HARMLESS = {
  ["editor.action.triggerParameterHints"] = true, ["editor.action.triggerSuggest"] = true,
  ["rust-analyzer.triggerParameterHints"] = true, ["editor.action.rename"] = true,
}

local function message(problem, default) return problem and tostring(problem.message) or default end

-- `lsp` is what the plugin offers to its parts.
return function(lsp)
  local M = {}

  local function is_known(session, name)
    local can = session.capabilities.executeCommandProvider
    for _, known in ipairs(type(can) == "table" and can.commands or {}) do
      if known == name then return true end
    end
    return false
  end

  -- Runs a program or test that rust-analyzer found, in the panel for builds.
  local function run(window, _, arguments, done)
    local what = type(arguments[1]) == "table" and arguments[1] or {}
    local a, command = type(what.args) == "table" and what.args or {}, nil
    if what.kind == "cargo" or a.cargoArgs then
      command = type(a.overrideCargo) == "string" and { a.overrideCargo } or { "cargo" }
      for _, x in ipairs(a.cargoArgs or {}) do command[#command + 1] = tostring(x) end
      if type(a.executableArgs) == "table" and #a.executableArgs > 0 then
        command[#command + 1] = "--"
        for _, x in ipairs(a.executableArgs) do command[#command + 1] = tostring(x) end
      end
    elseif type(a.program) == "string" then
      command = { a.program }
      for _, x in ipairs(a.args or {}) do command[#command + 1] = tostring(x) end
    end
    if not command then return done(nil, "the server does not say how") end
    -- As before a build. What has no name yet stays as it is.
    if remex.load_settings("Preferences.sublime-settings"):get("save_all_on_build") ~= false then
      for _, v in ipairs(window:views()) do
        if v:is_dirty() and not v:is_scratch() and v:file_name() then v:run_command("save") end
      end
    end
    window:run_command("exec", {
      cmd = command, working_dir = a.cwd or a.workspaceRoot, env = type(a.environment) == "table" and a.environment or nil,
      file_regex = "^\\s*--> (.*?):([0-9]+):([0-9]+)",
    })
    done(true)
  end

  local function show_places(window, session, arguments, done)
    local found = {}
    for _, l in ipairs(type(arguments[3]) == "table" and arguments[3] or {}) do
      local path = type(l) == "table" and text.to_path(l.uri or l.targetUri)
      local range = path and (l.range or l.targetSelectionRange)
      if path and text.is_range(range) then found[#found + 1] = { session = session, path = path, range = range } end
    end
    lsp.pick(window, window:active_view(), found)
    done(true)
  end

  -- What servers leave to the editor.
  local OWN = {
    ["rust-analyzer.runSingle"] = run,
    ["rust-analyzer.showReferences"] = show_places, ["editor.action.showReferences"] = show_places,
  }

  function M.is_possible(session, name) return OWN[name] ~= nil or is_known(session, name) end

  -- Runs a command, or lets the server do it, which may change texts meanwhile.
  local function execute(window, session, command, done)
    local own = OWN[command.command]
    if own and not is_known(session, command.command) then
      return own(window, session, type(command.arguments) == "table" and command.arguments or {}, done)
    end
    if not is_known(session, command.command) then
      if HARMLESS[command.command] then return done(true) end
      return done(nil, "it needs “" .. tostring(command.command) .. "”, which this editor does not have")
    end
    session.window, session.running = window, session.running + 1
    session:flush()
    session:request("workspace/executeCommand", { command = command.command, arguments = command.arguments },
      function(_, problem)
        session.running = session.running - 1
        done(not problem or nil, message(problem))
      end)
  end

  M.execute = execute

  -- Does what an action says. `done` gets nil and what is wrong if it failed.
  function M.perform(window, session, action, done)
    local before = session.edits
    local function run(a)
      if session.edits ~= before then return done(nil, "the text was changed meanwhile") end
      -- Either a command or an action that has one.
      local command = type(a.command) == "table" and a.command or type(a.command) == "string" and a or nil
      if type(a.edit) ~= "table" then
        if not command then return done(nil, "the server does not say how") end
        return execute(window, session, command, done)
      end
      edits.apply(window, session, a.edit, function(count, why)
        if not count then return done(nil, why) end
        if not command then return done(true) end
        execute(window, session, command, done)
      end)
    end
    local can = session.capabilities.codeActionProvider
    -- The rest may only be known if it is asked for.
    local complete = action.edit or action.command and action.data == nil
    if complete or type(can) ~= "table" or not can.resolveProvider then return run(action) end
    session:request("codeAction/resolve", action, function(full, problem)
      if type(full) ~= "table" then return done(nil, message(problem, "the server does not say how")) end
      run(full)
    end)
  end

  local function is_kind(action, only)
    if not only then return true end
    local kind = type(action.kind) == "string" and action.kind or ""
    return kind == only or kind:sub(1, #only + 1) == only .. "."
  end

  -- Passes a list of `{ session, action }` for a region.
  function M.find(view, region, only, f)
    local sessions, out = lsp.able(view, "codeActionProvider"), {}
    local left = #sessions
    if left == 0 then return f(out) end
    for i, s in ipairs(sessions) do
      local found = remex.list()
      for _, p in ipairs(problems.touching(view, region)) do
        if p.session == s then
          local raw = {}
          for k, v in pairs(p.raw) do raw[k] = v end
          raw.range = text.to_range(view, p.region, s.encoding)
          found[#found + 1] = raw
        end
      end
      s:ask("textDocument/codeAction", view, nil, {
        range = text.to_range(view, region, s.encoding),
        context = { diagnostics = found, only = only and { only } or nil, triggerKind = 1 },
      }, function(result, problem)
        if problem then remex.log("LSP: " .. s.name .. ": " .. message(problem)) end
        for n, a in ipairs(type(result) == "table" and result or {}) do
          if type(a) == "table" and type(a.title) == "string" and not a.disabled and is_kind(a, only) then
            out[#out + 1] = { session = s, action = a, order = { a.isPreferred and 0 or is_kind(a, "quickfix") and 1 or 2, i, n } }
          end
        end
        left = left - 1
        if left > 0 or not view:is_valid() then return end
        table.sort(out, function(a, b)
          for k = 1, 3 do
            if a.order[k] ~= b.order[k] then return a.order[k] < b.order[k] end
          end
          return false
        end)
        f(out)
      end)
    end
  end

  local function report(done, why)
    if not done then lsp.say("nothing was done: " .. why) end
  end

  -- With `only`, a single one is done at once.
  function M.choose(view, region, only)
    local window = view:window()
    M.find(view, region, only, function(found)
      if #found == 0 then return lsp.say(only and "there is nothing to do" or "no fixes or actions here") end
      if only and #found == 1 then return M.perform(window, found[1].session, found[1].action, report) end
      local items = {}
      for i, f in ipairs(found) do
        local kind = type(f.action.kind) == "string" and f.action.kind:match("^[%w]+") or ""
        items[i] = { trigger = f.action.title:gsub("%s+", " "), annotation = kind == "quickfix" and "fix" or kind }
      end
      window:show_quick_panel(items, function(i)
        if i and view:is_valid() and found[i].session.state == "ready" then
          M.perform(window, found[i].session, found[i].action, report)
        end
      end)
    end)
  end

  lsp.command("lsp_code_action", "codeActionProvider", function(view, args)
    local only = type(args.only) == "string" and args.only or nil
    -- Actions such as sorting imports are about the whole file.
    local whole = only and only:sub(1, 6) == "source"
    M.choose(view, whole and remex.region(0, view:size()) or view:sel()[1], only)
  end)

  return M
end
