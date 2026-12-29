-- Files that the user gives another name: servers know what refers to them.

local edits = require "Remex LSP.lib.edits"
local glob = require "Remex LSP.lib.glob"
local text = require "Remex LSP.lib.text"

-- Nobody waits longer than this for a new name, in milliseconds.
local PATIENCE = 3000

local function is_folder(path)
  local f = io.open(path .. "/.", "rb")
  if f then f:close() end
  return f ~= nil
end

-- Whether a server wants to hear of a path, as "willRename" or "didRename".
local function follows(session, what, path, folder)
  local can = session.state == "ready" and session.capabilities.workspace
  can = type(can) == "table" and type(can.fileOperations) == "table" and can.fileOperations[what]
  for _, filter in ipairs(type(can) == "table" and type(can.filters) == "table" and can.filters or {}) do
    local p = type(filter.pattern) == "table" and filter.pattern or {}
    if (filter.scheme or "file") == "file" and type(p.glob) == "string"
      and (p.matches == nil or p.matches == (folder and "folder" or "file")) and glob.new(p.glob, session.root)(path) then
      return true
    end
  end
  return false
end

return function(lsp)
  remex.on("pre_rename", function(old, new, wait)
    local folder, asks, all = is_folder(old), {}, {}
    for _, s in pairs(lsp.sessions()) do
      if s.root == old or old:sub(1, #s.root + 1) ~= s.root .. "/" then goto next end
      if follows(s, "willRename", old, folder) then asks[#asks + 1] = s end
      if follows(s, "didRename", old, folder) then all[#all + 1] = s end
      ::next::
    end
    local go = wait()
    local files = { { oldUri = text.to_uri(old), newUri = text.to_uri(new) } }
    local answers, over = {}, false

    local function rename(changed, why)
      if go() then return end
      for _, s in ipairs(all) do
        if s.state == "ready" then s:notify("workspace/didRenameFiles", { files = files }) end
      end
      -- Open files have another path now.
      remex.set_timeout(lsp.attach_all)
      if why then
        lsp.say("renamed, but what refers to it is as before: " .. why)
      elseif changed > 0 then
        lsp.say("renamed, with changes in " .. changed .. (changed == 1 and " file" or " files") .. ". None is saved yet")
      end
    end

    -- One after the other, as each counts on the text that it knows.
    local function apply(i, changed)
      local a = answers[i]
      if not a then return rename(changed) end
      edits.apply(remex.active_window(), a.session, a.edit, function(count, why)
        if not count then return rename(changed, why) end
        apply(i + 1, changed + count)
      end)
    end

    local left = #asks
    local function finish(why)
      if over then return end
      over = true
      if why then return rename(0, why) end
      apply(1, 0)
    end
    if left == 0 then return finish() end
    remex.set_timeout(function() finish("the server took too long") end, PATIENCE)
    for _, s in ipairs(asks) do
      s:flush()
      local before = s.edits
      s:request("workspace/willRenameFiles", { files = files }, function(result, problem)
        if problem then remex.log("LSP: " .. s.name .. ": " .. tostring(problem.message)) end
        if type(result) == "table" and s.edits == before then answers[#answers + 1] = { session = s, edit = result } end
        left = left - 1
        if left == 0 then finish() end
      end)
    end
  end)
end
