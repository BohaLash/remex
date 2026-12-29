-- Lists of what is in a file or project, and of who calls what.

local text = require "Remex LSP.lib.text"

local KINDS = {
  "file", "module", "namespace", "package", "class", "method", "property", "field", "constructor", "enum",
  "interface", "function", "variable", "constant", "string", "number", "boolean", "array", "object", "key", "null",
  "enum member", "struct", "event", "operator", "type parameter",
}

local function kind(symbol) return KINDS[math.tointeger(symbol.kind) or 0] or "" end

local function is_symbol(s) return type(s) == "table" and type(s.name) == "string" end

-- All symbols of a file with those that they are in, in the order of the text.
local function flat(list, session, path, inside, out)
  for _, s in ipairs(type(list) == "table" and list or {}) do
    if is_symbol(s) then
      local location = type(s.location) == "table" and s.location or {}
      local range = s.selectionRange or s.range or location.range
      if text.is_range(range) then
        out[#out + 1] = {
          session = session, path = path, range = range, name = s.name, note = kind(s),
          details = inside ~= "" and inside or type(s.containerName) == "string" and s.containerName or "",
        }
      end
      flat(s.children, session, path, inside == "" and s.name or inside .. " › " .. s.name, out)
    end
  end
  return out
end

return function(lsp)
  lsp.command("lsp_symbols", "documentSymbolProvider", function(view)
    local path, window, old = view:file_name(), view:window(), view:sel()
    lsp.ask_all(view, "documentSymbolProvider", "textDocument/documentSymbol", nil, nil, function(answers)
      local found = {}
      for _, a in ipairs(answers) do flat(a[2], a[1], path, "", found) end
      if #found == 0 then return lsp.say("no symbols in this file") end
      local places, selected, items = {}, 1, {}
      for i, s in ipairs(found) do places[i] = { at = text.to_point(view, s.range.start, s.session.encoding), n = i } end
      table.sort(places, function(a, b)
        if a.at ~= b.at then return a.at < b.at end
        return a.n < b.n
      end)
      for i, p in ipairs(places) do
        local s = found[p.n]
        if p.at <= old[1][2] then selected = i end
        items[i] = { trigger = s.name, annotation = s.note, details = lsp.html.escape(s.details) }
      end
      local function show(i)
        if not i or not view:is_valid() then return end
        view:set_sel(places[i].at)
        view:show_at_center(places[i].at)
      end
      local position = view:viewport_position()
      window:show_quick_panel(items, function(i)
        if not view:is_valid() then return end
        view:set_sel(old)
        if not i then return view:set_viewport_position(position) end
        view:run_command("add_jump_record")
        show(i)
      end, { selected = selected, on_highlight = show })
    end)
  end)

  lsp.command("lsp_workspace_symbols", "workspaceSymbolProvider", function(view)
    local window, word = view:window(), view:substr(view:word(lsp.caret(view)))
    window:show_input_panel("Symbol in the project", word:match("^[%w_]+$") or "", function(query)
      if not view:is_valid() then return end
      lsp.ask_all(view, "workspaceSymbolProvider", "workspace/symbol", nil, { query = query }, function(answers)
        local found = {}
        for _, a in ipairs(answers) do
          for _, s in ipairs(type(a[2]) == "table" and a[2] or {}) do
            local l = is_symbol(s) and type(s.location) == "table" and s.location or {}
            local path = text.to_path(l.uri)
            if path and text.is_range(l.range) then
              found[#found + 1] = { session = a[1], path = path, range = l.range, name = s.name, note = kind(s) }
            end
          end
        end
        lsp.pick(window, view, found, true)
      end)
    end)
  end)

  -- Who calls a function, or what it calls.
  lsp.command("lsp_calls", "callHierarchyProvider", function(view, args)
    local out, window = args.outgoing == true, view:window()
    lsp.ask_all(view, "callHierarchyProvider", "textDocument/prepareCallHierarchy", lsp.caret(view), nil, function(answers)
      local session, item
      for _, a in ipairs(answers) do
        if not item and type(a[2]) == "table" and is_symbol(a[2][1]) then session, item = a[1], a[2][1] end
      end
      if not item then return lsp.say("this is no function") end
      session:request(out and "callHierarchy/outgoingCalls" or "callHierarchy/incomingCalls", { item = item },
        function(calls, problem)
          if problem then return lsp.say(tostring(problem.message)) end
          local found = {}
          for _, c in ipairs(type(calls) == "table" and calls or {}) do
            local s = out and c.to or c.from
            local path = is_symbol(s) and text.to_path(s.uri)
            for _, range in ipairs(path and (out and { s.selectionRange } or c.fromRanges) or {}) do
              if text.is_range(range) then
                found[#found + 1] = { session = session, path = path, range = range, name = s.name, note = kind(s) }
              end
            end
          end
          if view:is_valid() then lsp.pick(window, view, found, true) end
        end)
    end)
  end)

  -- Selects what is around the selection, as the language sees it.
  lsp.command("lsp_expand_selection", "selectionRangeProvider", function(view)
    local session, selection, positions = lsp.able(view, "selectionRangeProvider")[1], view:sel(), {}
    for i, r in ipairs(selection) do positions[i] = text.to_position(view, r:from(), session.encoding) end
    local count = view:change_count()
    session:ask("textDocument/selectionRange", view, nil, { positions = positions }, function(result)
      if not view:is_valid() or view:change_count() ~= count or type(result) ~= "table" then return end
      for i, r in ipairs(selection) do
        local around = result[i]
        for _ = 1, 1000 do
          if type(around) ~= "table" or not text.is_range(around.range) then break end
          local region = text.to_region(view, around.range, session.encoding)
          if region:from() <= r:from() and region:to() >= r:to() and region:size() > r:size() then
            selection[i] = region
            break
          end
          around = around.parent
        end
      end
      view:set_sel(selection)
    end)
  end)
end
