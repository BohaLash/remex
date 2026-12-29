-- Links that a server finds in a text, such as the files that it includes.

local text = require "Remex LSP.lib.text"

local WHAT = "documentLinkProvider"

return function(lsp)
  local M = {}

  -- Passes the link at a place, or nil. The links of a text are asked for once.
  function M.at(view, at, f)
    local session, file = lsp.able(view, WHAT)[1], lsp.files[view:buffer_id()]
    if not session then return f(nil) end
    local count = view:change_count()
    local function look()
      for _, l in ipairs(file.links.list) do
        if text.to_region(view, l.range, session.encoding):contains(at) then return f(l, session) end
      end
      f(nil)
    end
    if file.links and file.links.count == count then return look() end
    session:ask("textDocument/documentLink", view, nil, nil, function(result)
      if not view:is_valid() or view:change_count() ~= count then return f(nil) end
      local list = {}
      for _, l in ipairs(type(result) == "table" and result or {}) do
        if type(l) == "table" and text.is_range(l.range) then list[#list + 1] = l end
      end
      file.links = { count = count, list = list }
      look()
    end)
  end

  function M.name(link)
    local path = text.to_path(link.target)
    if path then return path:match("[^/]*$") end
    return type(link.target) == "string" and link.target or type(link.tooltip) == "string" and link.tooltip or "link"
  end

  function M.open(view, session, link)
    local can = session.capabilities[WHAT]
    if not link.target and type(can) == "table" and can.resolveProvider then
      return session:request("documentLink/resolve", link, function(full)
        if type(full) == "table" and full.target and view:is_valid() then M.open(view, session, full) end
      end)
    end
    local target = link.target
    if type(target) ~= "string" then return lsp.say("the server does not say where this leads") end
    if lsp.html.is_web(target) then return remex.open_url(target) end
    local path = text.to_path(target)
    if not path then return lsp.say("this link cannot be opened: " .. target) end
    local line, column = target:match("#L?(%d+),?(%d*)")
    local place = { line = math.max((tonumber(line) or 1) - 1, 0), character = math.max((tonumber(column) or 1) - 1, 0) }
    lsp.open(view:window(), view, session, path, { start = place, ["end"] = place })
  end

  lsp.command("lsp_open_link", WHAT, function(view)
    M.at(view, lsp.caret(view), function(link, session)
      if not link then return lsp.say("there is no link here") end
      M.open(view, session, link)
    end)
  end)

  return M
end
