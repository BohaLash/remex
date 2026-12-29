-- One running server for one folder: its life, its requests, and the texts that
-- it knows.

local glob = require "Remex LSP.lib.glob"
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
    applyEdit = true,
    workspaceEdit = {
      documentChanges = true, resourceOperations = { "create", "rename", "delete" }, failureHandling = "abort",
    },
    executeCommand = {},
    symbol = {},
    didChangeWatchedFiles = { dynamicRegistration = true, relativePatternSupport = true },
    semanticTokens = { refreshSupport = true },
    inlayHint = { refreshSupport = true },
    codeLens = { refreshSupport = true },
    diagnostics = { refreshSupport = true },
    fileOperations = { willRename = true, didRename = true },
  },
  window = { workDoneProgress = true, showMessage = { messageActionItem = { additionalPropertiesSupport = true } } },
  textDocument = {
    synchronization = { didSave = true },
    publishDiagnostics = { versionSupport = true },
    completion = {
      contextSupport = true,
      completionItem = {
        snippetSupport = true,
        labelDetailsSupport = true,
        documentationFormat = { "plaintext", "markdown" },
        resolveSupport = { properties = { "additionalTextEdits", "documentation" } },
      },
      completionItemKind = { valueSet = {} },
    },
    hover = { contentFormat = { "markdown", "plaintext" } },
    definition = { linkSupport = true },
    typeDefinition = { linkSupport = true },
    implementation = { linkSupport = true },
    references = {},
    rename = { prepareSupport = true },
    codeAction = {
      codeActionLiteralSupport = { codeActionKind = { valueSet = {
        "", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source",
        "source.organizeImports", "source.fixAll",
      } } },
      isPreferredSupport = true, disabledSupport = true, dataSupport = true,
      resolveSupport = { properties = { "edit", "command" } },
    },
    signatureHelp = {
      contextSupport = true,
      signatureInformation = {
        documentationFormat = { "markdown", "plaintext" }, activeParameterSupport = true,
        parameterInformation = { labelOffsetSupport = true },
      },
    },
    formatting = {},
    rangeFormatting = {},
    documentSymbol = { hierarchicalDocumentSymbolSupport = true },
    documentHighlight = {},
    selectionRange = {},
    callHierarchy = {},
    inlayHint = {},
    diagnostic = { relatedDocumentSupport = true },
    codeLens = {},
    documentLink = { tooltipSupport = true },
    colorProvider = {},
    semanticTokens = {
      requests = { full = true }, formats = { "relative" },
      tokenTypes = {
        "namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter", "variable",
        "property", "enumMember", "event", "function", "method", "macro", "keyword", "modifier", "comment", "string",
        "number", "regexp", "operator", "decorator",
      },
      tokenModifiers = {
        "declaration", "definition", "readonly", "static", "deprecated", "abstract", "async", "modification",
        "documentation", "defaultLibrary",
      },
    },
  },
  -- rust-analyzer only offers to run tests if the editor can do it.
  experimental = {
    commands = { commands = { "rust-analyzer.runSingle", "rust-analyzer.showReferences" } },
  },
}
for i = 1, 25 do CAPABILITIES.textDocument.completion.completionItemKind.valueSet[i] = i end

-- `on` has functions for what happens: ready, diagnostics(path, version),
-- progress(text), message(text), ended(crashed, why), and refresh, if colors or
-- hints are others now. Two get a function for the answer: ask(text, buttons)
-- and apply(edit).
function Session.new(server, command, root, on, log)
  local self = setmetatable({
    name = server.name, server = server, root = root, on = on, log = log,
    state = "starting", capabilities = {}, encoding = "utf-16",
    -- Texts by the number of their buffer, and problems by path. A server may
    -- tell some by itself (push), and others if it is asked (pull).
    documents = {}, problems = {}, push = {}, pull = {},
    -- Counts what the user changes in them.
    edits = 0,
    -- How many commands of the user it works on, and which files it follows.
    running = 0, watchers = {},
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

-- What users call the things that a server can do.
local FEATURES = {
  completionProvider = "completions", hoverProvider = "hover", renameProvider = "rename",
  documentFormattingProvider = "format", documentRangeFormattingProvider = "format", codeActionProvider = "actions",
  signatureHelpProvider = "parameters", inlayHintProvider = "hints", semanticTokensProvider = "colors",
  documentSymbolProvider = "symbols", workspaceSymbolProvider = "symbols", documentHighlightProvider = "uses",
  codeLensProvider = "lenses", documentLinkProvider = "links", colorProvider = "swatches",
  diagnosticProvider = "problems", definitionProvider = "goto", typeDefinitionProvider = "goto",
  implementationProvider = "goto", referencesProvider = "goto", callHierarchyProvider = "goto",
}

function Session:is_wanted(feature)
  for _, name in ipairs(type(self.server.except) == "table" and self.server.except or {}) do
    if name == feature then return false end
  end
  return true
end

-- Puts together what the server said about a file in both ways.
function Session:set_problems(how, path, problems)
  local list = {}
  for _, p in ipairs(type(problems) == "table" and self:is_wanted("problems") and problems or {}) do
    if type(p) == "table" and text.is_range(p.range) then list[#list + 1] = p end
  end
  self[how][path] = #list > 0 and list or nil
  local a, b = self.push[path], self.pull[path]
  if a and b then
    self.problems[path] = table.move(b, 1, #b, #a + 1, table.move(a, 1, #a, 1, {}))
  else
    self.problems[path] = a or b
  end
end

-- Whether the server can do something, such as "hoverProvider", and the user
-- wants it from this one.
function Session:can(what)
  if FEATURES[what] and not self:is_wanted(FEATURES[what]) then return false end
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
      self:set_problems("push", path, params.diagnostics)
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

-- Files that the server wants to hear of when other programs change them.
function Session:watch(id, options)
  local list = {}
  for _, w in ipairs(type(options) == "table" and type(options.watchers) == "table" and options.watchers or {}) do
    local pattern, base = w.globPattern, self.root
    if type(pattern) == "table" then
      base = type(pattern.baseUri) == "table" and pattern.baseUri.uri or pattern.baseUri
      pattern, base = pattern.pattern, text.to_path(base)
    end
    if type(pattern) == "string" and base then
      list[#list + 1] = { fits = glob.new(pattern, base:gsub("/$", "")), kinds = math.tointeger(w.kind) or 7 }
    end
  end
  self.watchers[id] = list
end

local CHANGES = { created = 1, changed = 2, deleted = 3 }

function Session:files_changed(files)
  if self.state ~= "ready" or not next(self.watchers) then return end
  local out = {}
  for _, f in ipairs(files) do
    local kind, wanted = CHANGES[f.kind], false
    for _, list in pairs(self.watchers) do
      for _, w in ipairs(list) do
        wanted = wanted or w.kinds & 1 << (kind - 1) ~= 0 and w.fits(f.path)
      end
    end
    if wanted then out[#out + 1] = { uri = text.to_uri(f.path), type = kind } end
  end
  if #out > 0 then self:notify("workspace/didChangeWatchedFiles", { changes = out }) end
end

-- What the server asks. It may only change texts while it runs a command of the
-- user, so nothing changes that nobody asked for.
function Session:answer(id, method, params)
  local function reply(result) self:send { id = id, result = result == nil and remex.null or result } end
  if method == "workspace/applyEdit" then
    if self.running == 0 then return reply { applied = false, failureReason = "the user did not ask for it" } end
    return self.on.apply(self, params.edit, reply)
  elseif method == "window/showMessageRequest" and type(params.actions) == "table" and params.actions[1] then
    return self.on.ask(self, tostring(params.message), params.actions, reply)
  end
  local result, problem = remex.null, nil
  if method == "workspace/configuration" then
    result = remex.list()
    for i, item in ipairs(params.items or {}) do result[i] = section(self.server.settings, item.section) end
  elseif method == "workspace/workspaceFolders" then
    result = { self:folder() }
  elseif method == "window/showMessageRequest" then
    self.on.message(self, tostring(params.message))
  elseif method == "client/registerCapability" then
    for _, r in ipairs(params.registrations or {}) do
      if r.method == "workspace/didChangeWatchedFiles" and r.id then self:watch(r.id, r.registerOptions) end
    end
  elseif method == "client/unregisterCapability" then
    -- The name has this mistake in the protocol, too.
    for _, r in ipairs(params.unregisterations or {}) do self.watchers[r.id or false] = nil end
  elseif method:match("^workspace/.*/refresh$") then
    self.on.refresh(self, method:match("^workspace/(.*)/refresh$"))
  elseif method ~= "window/workDoneProgress/create" then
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
  if d then self:set_problems("pull", d.path, nil) end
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

-- Whether the user changed something that the server does not know yet.
function Session:is_behind()
  for _, d in pairs(self.documents) do
    if not d.changes or #d.changes > 0 then return true end
  end
  return false
end

-- A question about a view, or about a place in it.
function Session:ask(method, view, at, more, f)
  self:flush()
  local d = self.documents[view:buffer_id()]
  local params = { textDocument = { uri = d.uri }, position = at and text.to_position(view, at, self.encoding) or nil }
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
