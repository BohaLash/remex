-- Errors of servers that only tell them if they are asked.

local text = require "Remex LSP.lib.text"

local WHAT = "diagnosticProvider"
-- After the last change, in milliseconds, and before asking again if a server
-- was too busy to answer.
local DELAY, AGAIN = 250, 1000
local CANCELLED, CHANGED = -32802, -32801

return function(lsp)
  local M = {}

  local function take(session, path, result, document)
    if type(result) ~= "table" or result.kind == "unchanged" then return end
    if document then document.result = result.resultId end
    session:set_problems("pull", path, result.items)
    lsp.update_path(session, path)
  end

  local ask
  function ask(session, document, times)
    session:cancel(document.asked)
    session:flush()
    local version, edits = document.version, session.edits
    document.pulled = edits
    document.asked = session:request("textDocument/diagnostic", {
      textDocument = { uri = document.uri }, identifier = session.capabilities[WHAT].identifier,
      previousResultId = document.result,
    }, function(result, problem)
      document.asked = nil
      if session.documents[document.view:is_valid() and document.view:buffer_id() or false] ~= document then return end
      if problem then
        local data = type(problem.data) == "table" and problem.data or {}
        local busy = problem.code == CANCELLED and data.retriggerRequest ~= false or problem.code == CHANGED
        if busy and times < 20 then
          remex.set_timeout(function()
            if session.state == "ready" and document.pulled == edits and not document.asked then
              ask(session, document, times + 1)
            end
          end, AGAIN)
        elseif not busy then
          remex.log("LSP: " .. session.name .. ": " .. tostring(problem.message))
        end
        return
      end
      -- It is asked again for a newer text.
      if document.version ~= version then return end
      take(session, document.path, result, document)
      for uri, other in pairs(type(result) == "table" and type(result.relatedDocuments) == "table" and result.relatedDocuments or {}) do
        local path = text.to_path(uri)
        if path then take(session, path, other) end
      end
    end)
  end

  -- Asks about the files on the screen, soon after the last change. What is
  -- known already is not asked for again, unless `anew`.
  function M.later(session, anew)
    if type(session.capabilities[WHAT]) ~= "table" or not session:can(WHAT) then return end
    session.pulls = (session.pulls or 0) + 1
    session.pull_anew = session.pull_anew or anew
    local this = session.pulls
    remex.set_timeout(function()
      if session.pulls ~= this or session.state ~= "ready" then return end
      anew, session.pull_anew = session.pull_anew, nil
      for buffer, d in pairs(session.documents) do
        if d.view:is_valid() and (anew or d.pulled ~= session.edits) and lsp.is_shown(d.view) and lsp.files[buffer] then
          ask(session, d, 0)
        end
      end
    end, DELAY)
  end

  return M
end
