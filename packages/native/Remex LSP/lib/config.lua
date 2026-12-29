-- The settings, the main folders of projects, and where servers may start.

local M = {}

local NAME = "Remex LSP.sublime-settings"

-- Only these two files count: neither a project nor another package, such as a
-- theme, can bring a command to run.
local function read(package)
  local path = "Packages/" .. package .. "/" .. NAME
  local found, text = pcall(remex.load_resource, path)
  if not found then return {} end
  local good, value = pcall(remex.decode_value, text)
  if good and type(value) == "table" then return value end
  remex.log(path .. ": " .. tostring(value))
  return {}
end

function M.load()
  local all, own = read("Remex LSP"), read("User")
  local servers = all.servers or {}
  for name, server in pairs(type(own.servers) == "table" and own.servers or {}) do
    if type(server) == "table" then
      servers[name] = servers[name] or {}
      for key, value in pairs(server) do servers[name][key] = value end
    end
  end
  for key, value in pairs(own) do all[key] = value end
  all.servers = servers
  return all
end

-- The servers for a syntax, in the order of their names.
function M.servers_for(settings, scope)
  local out = {}
  for name, s in pairs(settings.servers) do
    local command = type(s.command) == "table" and type(s.command[1]) == "string"
    local selector = type(s.selector) == "string" and s.selector or ""
    if s.enabled ~= false and command and remex.score_selector(scope, selector) > 0 then
      s.name = name
      out[#out + 1] = s
    end
  end
  table.sort(out, function(a, b) return a.name < b.name end)
  -- One that is named by another only starts if the program of that is missing.
  local names, instead = {}, {}
  for _, s in ipairs(out) do names[s.name] = s end
  for _, s in ipairs(out) do
    s.otherwise = names[s.otherwise]
    if s.otherwise then instead[s.otherwise] = true end
  end
  local first = {}
  for _, s in ipairs(out) do
    if not instead[s] then first[#first + 1] = s end
  end
  return first
end

-- What servers call the languages, if it is not the last part of the scope.
local LANGUAGES = {
  ["source.c++"] = "cpp", ["source.objc"] = "objective-c", ["source.objc++"] = "objective-cpp",
  ["source.js"] = "javascript", ["source.jsx"] = "javascriptreact", ["source.ts"] = "typescript",
  ["source.tsx"] = "typescriptreact", ["source.cs"] = "csharp", ["source.shell.bash"] = "shellscript",
  ["text.html.basic"] = "html", ["text.html.markdown"] = "markdown", ["text.tex.latex"] = "latex",
}

function M.language(server, scope)
  local own = type(server.languages) == "table" and server.languages[scope]
  return own or LANGUAGES[scope] or scope:match("[^.]+$") or scope
end

-- Folders

local function home() return os.getenv("HOME") or "" end

local function parent(path)
  local up = path:match("^(.*)/[^/]*$")
  if not up or path == "/" then return nil end
  return up == "" and "/" or up
end

function M.is_inside(path, folder)
  local start = folder:gsub("/$", "") .. "/"
  return path == folder or path:sub(1, #start) == start
end

local function exists(path)
  local f = io.open(path)
  if f then f:close() end
  return f ~= nil
end

-- The folder in `folders` that a file is in.
function M.opened(path, folders)
  local best
  for _, f in ipairs(folders) do
    if M.is_inside(path, f) and #f > #(best or "") then best = f end
  end
  return best
end

-- In a folder that is opened, the outermost one with one of the files counts, as
-- the parts of a project have them, too. Elsewhere it is the nearest one. A file
-- that happens to be in the home folder does not make it a project.
function M.root(path, folders, files)
  local opened = M.opened(path, folders)
  local dir, found = parent(path), nil
  while dir and dir ~= "/" and dir ~= home() do
    for _, name in ipairs(type(files) == "table" and files or {}) do
      if exists((dir == "/" and "" or dir) .. "/" .. name) then
        found = dir
        break
      end
    end
    if found and not (opened and M.is_inside(dir, opened) and dir ~= opened) then break end
    dir = parent(dir)
  end
  return found or opened or parent(path)
end

-- Consent

local function has(list, folder)
  for _, entry in ipairs(type(list) == "table" and list or {}) do
    if type(entry) == "string" then
      entry = entry:gsub("^~/", function() return home() .. "/" end)
      local all = entry:match("^(.+)/%*$")
      if entry == folder or all and folder ~= all and M.is_inside(folder, all) then return true end
    end
  end
  return false
end

-- A server would look at everything in these, so it never starts there.
function M.is_too_large(folder) return folder == "/" or folder == home() end

-- "yes", "no", or nil if the user has to be asked.
function M.consent(settings, folder)
  if M.is_too_large(folder) or has(settings.ignored_folders, folder) then return "no" end
  return has(settings.trusted_folders, folder) and "yes" or nil
end

function M.set(name, value)
  local file = remex.load_settings(NAME)
  file:set(name, value)
  local saved, problem = pcall(file.save, file)
  if not saved then remex.log(tostring(problem)) end
end

function M.set_consent(folder, answer)
  local settings = M.load()
  local file = remex.load_settings(NAME)
  for key, value in pairs { trusted_folders = "yes", ignored_folders = "no" } do
    local list, changed = {}, false
    for _, entry in ipairs(type(settings[key]) == "table" and settings[key] or {}) do
      if entry == folder then changed = true else list[#list + 1] = entry end
    end
    if value == answer then
      list[#list + 1], changed = folder, true
    end
    if changed then file:set(key, remex.list(list)) end
  end
  local saved, problem = pcall(file.save, file)
  if not saved then remex.log(tostring(problem)) end
end

return M
