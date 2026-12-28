-- One running server for one folder: its life, its requests, and the texts that
-- it knows.

local rpc = require "Remex LSP.lib.rpc"
local text = require "Remex LSP.lib.text"

local Session = {}
Session.__index = Session

-- How long a server may take to shut down, in milliseconds.
local GRACE = 3000
-- Changes are sent this long after the last one, or before the next question.
local DELAY = 150
-- Beyond this many changes at once, the whole text is sent.
local MANY = 200

local CAPABILITIES = {
  general = { positionEncodings = { "utf-32", "utf-8", "utf-16" } },
  workspace = {
    configuration = true,
    workspaceFolders = true,
    workspaceEdit = { documentChanges = true },
  },
  window = { workDoneProgress = true },
  textDocument = {
    synchronization = { didSave = true },
    publishDiagnostics = { versionSupport = true },
    completion = {
      contextSupport = true,
      completionItem = {
        snippetSupport = true,
        labelDetailsSupport = true,
        documentationFormat = { "plaintext", "markdown" },
        resolveSupport = { properties = { "additionalTextEdits" } },
      },
      completionItemKind = { valueSet = {} },
    },
    hover = { contentFormat = { "markdown", "plaintext" } },
    definition = { linkSupport = true },
    typeDefinition = { linkSupport = true },
    implementation = { linkSupport = true },
    references = {},
    rename = { prepareSupport = true },
  },
}
for i = 1, 25 do CAPABILITIES.textDocument.completion.completionItemKind.valueSet[i] = i end

-- `on` has functions for what happens: ready, diagnostics(path, version),
-- progress(text), message(text), ended(crashed, why).
function Session.new(server, command, root, on, log)
  local self = setmetatable({
    name = server.name, server = server, root = root, on = on, log = log,
    state = "starting", capabilities = {}, encoding = "utf-16",
    -- Texts by the number of their buffer, and problems by path.
    documents = {}, problems = {},
    -- Counts what the user changes in them.
    edits = 0,
    pending = {}, last_id = 0, progress = {}, errors = "",
  }, Session)
  local read = rpc.reader(function(message) self:receive(message) end)
  self.process = remex.start(command, {
    cwd = root,
    env = type(server.env) == "table" and server.env or nil,
    on_output = function(bytes)
      local problem = read(bytes)
      if problem then self:give_up("it sent " .. problem) end
    end,
    -- Only the end is of interest, if it crashes.
    on_error = function(bytes) self.errors = (self.errors .. bytes):sub(-2000) end,
    on_exit = function(code, problem) self:ended(problem or "exit code " .. tostring(code)) end,
  })
  self:request("initialize", {
    processId = remex.null,
    clientInfo = { name = "Remex", version = remex.version() },
    rootUri = text.to_uri(root),
    workspaceFolders = { self:folder() },
    capabilities = CAPABILITIES,
    initializationOptions = server.initialization_options,
  }, function(result, problem)
    if not result then return self:give_up("it did not start: " .. (problem and problem.message or "no answer")) end
    self:initialized(result)
  end)
  return self
end

function Session:folder()
  return { uri = text.to_uri(self.root), name = self.root:match("[^/]*$") }
end

function Session:initialized(result)
  self.capabilities = type(result.capabilities) == "table" and result.capabilities or {}
  local encoding = self.capabilities.positionEncoding
  if encoding == "utf-8" or encoding == "utf-32" then self.encoding = encoding end
  local sync = self.capabilities.textDocumentSync
  if type(sync) ~= "table" then sync = { openClose = true, change = sync or 0, save = sync ~= nil and sync ~= 0 } end
  self.sync = sync
  self.state = "ready"
  self:notify("initialized", {})
  if type(self.server.settings) == "table" then
    self:notify("workspace/didChangeConfiguration", { settings = self.server.settings })
  end
  for _, d in pairs(self.documents) do self:tell_open(d) end
  self.on.ready(self)
end

-- Whether the server can do something, such as "hoverProvider".
function Session:can(what)
  return self.state == "ready" and self.capabilities[what] ~= nil and self.capabilities[what] ~= false
end

-- Messages

function Session:send(message)
  message.jsonrpc = "2.0"
  local bytes = rpc.pack(message)
  if self.log then remex.log(self.name .. " ← " .. bytes:sub(1, 2000)) end
  if not self.process:write(bytes) and self.process:is_running() and self.state ~= "stopping" then
    -- Not in the middle of what the caller does.
    remex.set_timeout(function() self:give_up("it does not read what it gets") end)
  end
end

function Session:notify(method, params) self:send { method = method, params = params } end

-- `f` gets the result, or nil and what is wrong. Returns a number to cancel it.
function Session:request(method, params, f)
  self.last_id = self.last_id + 1
  self.pending[self.last_id] = f
  self:send { id = self.last_id, method = method, params = params }
  return self.last_id
end

-- Nobody waits for the answer any more.
function Session:cancel(id)
  if id and self.pending[id] then
    self.pending[id] = nil
    self:notify("$/cancelRequest", { id = id })
  end
end

function Session:receive(message)
  if self.log then remex.log(self.name .. " → " .. remex.encode_value(message):sub(1, 2000)) end
  local method, params = message.method, type(message.params) == "table" and message.params or {}
  if not method then
    local f = self.pending[message.id or false]
    if f then
      self.pending[message.id] = nil
      f(message.result, message.error)
    end
  elseif message.id ~= nil then
    self:answer(message.id, method, params)
  elseif method == "textDocument/publishDiagnostics" then
    local path = text.to_path(params.uri)
    if path and type(params.diagnostics) == "table" then
      local list = {}
      for _, p in ipairs(params.diagnostics) do
        if type(p) == "table" and text.is_range(p.range) then list[#list + 1] = p end
      end
      self.problems[path] = #list > 0 and list or nil
      self.on.diagnostics(self, path, params.version)
    end
  elseif method == "window/showMessage" then
    self.on.message(self, tostring(params.message))
  elseif method == "$/progress" and type(params.value) == "table" and params.token ~= nil then
    local v, token = params.value, params.token
    if v.kind == "end" then
      self.progress[token] = nil
    else
      local p = self.progress[token] or {}
      p.title, p.percentage = v.title or p.title, v.percentage or p.percentage
      self.progress[token] = p
    end
    local _, p = next(self.progress)
    self.on.progress(self, p and p.title and
      tostring(p.title) .. (math.tointeger(p.percentage) and " " .. p.percentage .. "%" or "") or nil)
  end
end

-- A setting by a name such as "python.analysis".
local function section(settings, name)
  if type(settings) ~= "table" then return remex.null end
  if name == nil or name == "" then return settings end
  if settings[name] ~= nil then return settings[name] end
  for part in name:gmatch("[^.]+") do
    if type(settings) ~= "table" then return remex.null end
    settings = settings[part]
  end
  return settings == nil and remex.null or settings
end

-- What the server asks. Edits and commands are not among it, so nothing changes
-- that the user did not ask for.
function Session:answer(id, method, params)
  local result, problem = remex.null, nil
  if method == "workspace/configuration" then
    result = remex.list()
    for i, item in ipairs(params.items or {}) do result[i] = section(self.server.settings, item.section) end
  elseif method == "workspace/workspaceFolders" then
    result = { self:folder() }
  elseif method == "window/showMessageRequest" then
    self.on.message(self, tostring(params.message))
  elseif method ~= "client/registerCapability" and method ~= "client/unregisterCapability"
    and method ~= "window/workDoneProgress/create" and not method:match("^workspace/.*/refresh$") then
    result, problem = nil, { code = -32601, message = "not supported: " .. method }
  end
  self:send { id = id, result = result, error = problem }
end

-- Texts

function Session:tell_open(d)
  d.version, d.changes, d.size = d.version + 1, {}, d.view:size()
  if self.sync.openClose == false then return end
  self:notify("textDocument/didOpen", {
    textDocument = { uri = d.uri, languageId = d.language, version = d.version, text = d.view:text() },
  })
end

function Session:open(view, path, language)
  local d = { view = view, uri = text.to_uri(path), path = path, language = language, version = 0, changes = {} }
  self.documents[view:buffer_id()] = d
  if self.state == "ready" then self:tell_open(d) end
end

function Session:close(buffer)
  local d = self.documents[buffer]
  self.documents[buffer] = nil
  if d and self.state == "ready" and self.sync.openClose ~= false then
    self:notify("textDocument/didClose", { textDocument = { uri = d.uri } })
  end
end

-- Without changes, the whole text is another one.
function Session:changed(buffer, changes)
  local d = self.documents[buffer]
  if not d then return end
  self.edits = self.edits + 1
  if self.state ~= "ready" then return end
  if not changes then d.changes = nil end
  for _, c in ipairs(d.changes and changes or {}) do
    d.changes[#d.changes + 1] = text.to_change(c, self.encoding)
    d.size = d.size + (utf8.len(c.text) or 0) - c.region:size()
  end
  if d.changes and #d.changes > MANY then d.changes = nil end
  local edits = self.edits
  remex.set_timeout(function()
    if self.edits == edits then self:flush() end
  end, DELAY)
end

-- Sends what changed since the last time.
function Session:flush()
  if self.state ~= "ready" then return end
  for _, d in pairs(self.documents) do
    if not d.changes or #d.changes > 0 then
      local changes = d.changes
      -- Should a change ever have been missed, the server gets the whole text.
      if self.sync.change ~= 2 or not changes or d.size ~= d.view:size() then
        changes, d.size = { { text = d.view:text() } }, d.view:size()
      end
      d.changes, d.version = {}, d.version + 1
      if self.sync.change ~= 0 then
        self:notify("textDocument/didChange", {
          textDocument = { uri = d.uri, version = d.version }, contentChanges = changes,
        })
      end
    end
  end
end

function Session:saved(buffer)
  local d, save = self.documents[buffer], self.sync and self.sync.save
  if not d or self.state ~= "ready" or not save then return end
  self:flush()
  local whole = type(save) == "table" and save.includeText
  self:notify("textDocument/didSave", {
    textDocument = { uri = d.uri }, text = whole and d.view:text() or nil,
  })
end

-- A question about a place in a view.
function Session:ask(method, view, at, more, f)
  self:flush()
  local d = self.documents[view:buffer_id()]
  local params = { textDocument = { uri = d.uri }, position = text.to_position(view, at, self.encoding) }
  for k, v in pairs(more or {}) do params[k] = v end
  return self:request(method, params, f)
end

-- The end

function Session:stop()
  if self.state == "stopping" or self.state == "dead" then return end
  local ready = self.state == "ready"
  self.state = "stopping"
  local function finish()
    self:notify("exit")
    self.process:close()
  end
  if ready then self:request("shutdown", nil, finish) else finish() end
  remex.set_timeout(function()
    if self.process:is_running() then
      self.process:stop()
      self:ended()
    end
  end, GRACE)
end

function Session:give_up(why)
  if self.state == "dead" then return end
  self.process:stop()
  self:ended(why)
end

function Session:ended(why)
  if self.state == "dead" then return end
  local crashed = self.state ~= "stopping"
  self.state = "dead"
  local pending = self.pending
  self.pending = {}
  for _, f in pairs(pending) do f(nil, { message = "the server ended" }) end
  self.on.ended(self, crashed, why)
end

return Session
