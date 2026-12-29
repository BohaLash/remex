-- Changes in several files that a server answers with, as for a new name.
-- Either all of them are made or none.

local config = require "Remex LSP.lib.config"
local text = require "Remex LSP.lib.text"

-- `renamed` is called after files got other names.
local M = {}

-- More files than this are only opened after a question.
local MANY = 20
-- How often to look whether large files are read, and how many times at most.
local AGAIN, TIMES = 50, 600
-- As many files are named in a question.
local NAMED = 8

local function exists(path)
  local f = io.open(path, "rb")
  if f then f:close() end
  return f ~= nil
end

-- What is to be done: the edits of each file, by the path that it has now, and
-- files to create, rename and delete. Or nil and what is wrong.
local function read(session, edit)
  local files, steps = {}, {}
  -- The path that a file has before all steps.
  local function now(path)
    for i = #steps, 1, -1 do
      local s = steps[i]
      if s.kind == "rename" and config.is_inside(path, s.to) then path = s.path .. path:sub(#s.to + 1) end
    end
    return path
  end
  local function add(uri, edits)
    local path = text.to_path(uri)
    if not path or type(edits) ~= "table" then return false end
    path = now(path)
    files[path] = files[path] or {}
    for _, e in ipairs(edits) do table.insert(files[path], e) end
    return true
  end
  local function step(d)
    local options = type(d.options) == "table" and d.options or {}
    local path, to = text.to_path(d.uri or d.oldUri), text.to_path(d.newUri)
    if not path or d.kind == "rename" and not to then return "it wants to change what is no file" end
    path = now(path)
    if d.kind == "create" then
      if exists(path) then return not options.ignoreIfExists and path .. " exists already" or nil end
    elseif d.kind == "rename" then
      if not exists(path) then return path .. " does not exist" end
      if exists(to) then return not options.ignoreIfExists and to .. " exists already" or nil end
    elseif d.kind == "delete" then
      if not exists(path) then return not options.ignoreIfNotExists and path .. " does not exist" or nil end
    else
      return "it wants something unknown: " .. tostring(d.kind)
    end
    steps[#steps + 1] = { kind = d.kind, path = path, to = to }
  end
  if type(edit.documentChanges) == "table" then
    for _, d in ipairs(edit.documentChanges) do
      if d.kind then
        local problem = step(d)
        if problem then return nil, problem end
      elseif type(d.textDocument) ~= "table" or not add(d.textDocument.uri, d.edits) then
        return nil, "it wants to change what is no file"
      else
        for _, known in pairs(session.documents) do
          local version = d.textDocument.version
          if known.uri == d.textDocument.uri and version and version ~= known.version then
            return nil, "the text was changed meanwhile"
          end
        end
      end
    end
  else
    for uri, edits in pairs(type(edit.changes) == "table" and edit.changes or {}) do
      if not add(uri, edits) then return nil, "it wants to change what is no file" end
    end
  end
  return files, steps
end

local function find_open(path)
  for _, w in ipairs(remex.windows()) do
    local view = w:find_open_file(path)
    if view then return view end
  end
end

-- What to ask before files change on the disk or many of them are opened.
local function question(root, count, new, steps)
  local lines = {}
  local function short(path) return config.is_inside(path, root) and path:sub(#root + 2) or path end
  local words = { create = "Create ", rename = "Rename ", delete = "Move to the trash: " }
  for i, s in ipairs(steps) do
    if i > NAMED then
      lines[i] = "… and " .. #steps - NAMED .. " more"
      break
    end
    lines[i] = words[s.kind] .. short(s.path):gsub("%c", "?") .. (s.to and " to " .. short(s.to):gsub("%c", "?") or "")
  end
  if new > MANY then
    lines[#lines + 1] = "This changes " .. count .. " files. " .. new .. " of them are not open, and will open in new tabs."
  end
  if #lines == 0 then return nil end
  if #steps > 0 then table.insert(lines, 1, "The language server wants to change files on the disk, which cannot be undone:\n") end
  return table.concat(lines, "\n")
end

-- Files that are not open are opened in tabs that are not saved: they can be
-- looked at and undone, and nothing is written that the user has not seen.
-- `done` gets how many files were changed and how many of them are new tabs, or
-- nil and what is wrong.
function M.apply(window, session, edit, done)
  if session:is_behind() then return done(nil, "the text was changed meanwhile") end
  local files, steps = read(session, type(edit) == "table" and edit or {})
  if not files then return done(nil, steps) end
  -- Never the main folder itself, nor what is elsewhere.
  local function is_ours(path)
    return config.is_inside(path, session.root) or config.opened(path, window:folders()) ~= nil
  end
  local created = {}
  for _, s in ipairs(steps) do
    for _, path in ipairs { s.path, s.to } do
      if not is_ours(path) or path == session.root or config.opened(path, window:folders()) == path then
        return done(nil, "it wants to " .. s.kind .. " " .. path .. ", which is not part of the project")
      end
    end
    created[s.path] = s.kind == "create" or nil
  end
  local paths, new = {}, 0
  for path in pairs(files) do
    paths[#paths + 1] = path
    if not find_open(path) then
      if not is_ours(path) then
        return done(nil, "it wants to change " .. path .. ", which is not part of the project")
      end
      if not created[path] then
        local f = io.open(path, "rb")
        -- Folders can be opened, but not read.
        local readable = f and f:read(0) ~= nil or f and f:seek("end") == 0
        if f then f:close() end
        if not readable then return done(nil, path .. " cannot be read") end
      end
      new = new + 1
    end
  end
  table.sort(paths)
  local edits = session.edits

  -- Files get other names last, as all edits are for those of now.
  local function rename_and_delete()
    local problem
    for _, s in ipairs(steps) do
      if s.kind == "rename" then problem = problem or remex.move_file(s.path, s.to) end
      if s.kind == "delete" then remex.trash(s.path) end
    end
    if #steps > 0 and M.renamed then M.renamed() end
    return problem
  end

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
    local problem = rename_and_delete()
    if problem then return done(nil, problem) end
    done(#paths, new)
  end

  local function open()
    if session.edits ~= edits then return done(nil, "the text was changed meanwhile") end
    for path in pairs(created) do
      local problem = remex.create_file(path)
      if problem then return done(nil, problem) end
    end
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

  local ask = question(session.root, #paths, new, steps)
  if not ask then return open() end
  remex.ask(ask, { #steps > 0 and "Go On" or "Change Them", "Cancel" }, function(i)
    if i == 1 then open() else done(nil, "it was cancelled") end
  end)
end

return M
