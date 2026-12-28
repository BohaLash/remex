-- Changes in several files that a server answers with, as for a new name.
-- Either all of them are made or none.

local config = require "Remex LSP.lib.config"
local text = require "Remex LSP.lib.text"

local M = {}

-- More files than this are only opened after a question.
local MANY = 20
-- How often to look whether large files are read, and how many times at most.
local AGAIN, TIMES = 50, 600

-- The edits of each file, or what is wrong.
local function by_file(session, edit)
  local files = {}
  local function add(uri, edits)
    local path = text.to_path(uri)
    if not path or type(edits) ~= "table" then return false end
    files[path] = files[path] or {}
    for _, e in ipairs(edits) do table.insert(files[path], e) end
    return true
  end
  if type(edit.documentChanges) == "table" then
    for _, d in ipairs(edit.documentChanges) do
      if d.kind or type(d.textDocument) ~= "table" then
        return nil, "it wants to create, rename or delete files, which does not work yet"
      end
      if not add(d.textDocument.uri, d.edits) then return nil, "it wants to change what is no file" end
      for _, known in pairs(session.documents) do
        local version = d.textDocument.version
        if known.uri == d.textDocument.uri and version and version ~= known.version then
          return nil, "the text was changed meanwhile"
        end
      end
    end
  else
    for uri, edits in pairs(type(edit.changes) == "table" and edit.changes or {}) do
      if not add(uri, edits) then return nil, "it wants to change what is no file" end
    end
  end
  return files
end

local function find_open(path)
  for _, w in ipairs(remex.windows()) do
    local view = w:find_open_file(path)
    if view then return view end
  end
end

-- Files that are not open are opened in tabs that are not saved: they can be
-- looked at and undone, and nothing is written that the user has not seen.
-- `done` gets how many files were changed and how many of them are new tabs, or
-- nil and what is wrong.
function M.apply(window, session, edit, done)
  local files, problem = by_file(session, type(edit) == "table" and edit or {})
  if not files then return done(nil, problem) end
  local paths, new = {}, 0
  for path in pairs(files) do
    paths[#paths + 1] = path
    if not find_open(path) then
      if not config.is_inside(path, session.root) and not config.opened(path, window:folders()) then
        return done(nil, "it wants to change " .. path .. ", which is not part of the project")
      end
      local f = io.open(path, "rb")
      -- Folders can be opened, but not read.
      local readable = f and f:read(0) ~= nil or f and f:seek("end") == 0
      if f then f:close() end
      if not readable then return done(nil, path .. " cannot be read") end
      new = new + 1
    end
  end
  table.sort(paths)
  local edits = session.edits

  local function change(views)
    if session.edits ~= edits then return done(nil, "the text was changed meanwhile") end
    local all = {}
    for i, view in ipairs(views) do
      local wrong
      all[i], wrong = text.to_edits(view, files[paths[i]], session.encoding)
      if view:is_read_only() then wrong = "it cannot be changed" end
      if wrong then return done(nil, paths[i] .. ": " .. wrong) end
    end
    for i, view in ipairs(views) do view:edit(all[i]) end
    done(#paths, new)
  end

  local function open()
    local views = {}
    for i, path in ipairs(paths) do views[i] = window:open_file(path, remex.open_flags.background) end
    local function wait(times)
      for _, view in ipairs(views) do
        if not view:is_valid() or times == 0 then return done(nil, "not all files could be opened") end
        if view:is_loading() then return remex.set_timeout(function() wait(times - 1) end, AGAIN) end
      end
      change(views)
    end
    wait(TIMES)
  end

  if new <= MANY then return open() end
  remex.ask("This changes " .. #paths .. " files. " .. new .. " of them are not open, and will open in new tabs.",
    { "Change Them", "Cancel" }, function(i)
      if i == 1 then open() else done(nil, "it was cancelled") end
    end)
end

return M
