-- Language servers: which file has which, and what the user can do with them.

local complete = require "Remex LSP.lib.complete"
local config = require "Remex LSP.lib.config"
local edits = require "Remex LSP.lib.edits"
local html = require "Remex LSP.lib.html"
local problems = require "Remex LSP.lib.problems"
local Session = require "Remex LSP.lib.session"
local text = require "Remex LSP.lib.text"

-- A server without a file stays this long, in milliseconds.
local IDLE = 30000
-- It starts again after a crash, but not more often than this within a time in
-- seconds.
local CRASHES, WITHIN = 3, 180

-- Running servers by their name and folder.
local sessions = {}
-- What is known of each open file, by the number of its buffer: its view, path
-- and scope, its servers, and those that wait for the user to agree.
local files = {}
-- Files outside of the project that a server led to belong to it.
local adopted = {}
-- When servers crashed, which are not started any more, which are not
-- installed, and the folders for which the user answered “Not Now”.
local crashes, given_up, missing, later = {}, {}, {}, {}
local asking = false
-- What the parts of this plugin share: `signature`, `actions` and `marks` are
-- added below.
local lsp = { files = files, html = html }

-- Settings that are looked up often.
local settings
function lsp.option(name)
  settings = settings or config.load()
  return settings[name]
end
function lsp.set_option(name, value)
  config.set(name, value)
  settings = nil
end

local function key_of(server, root) return server.name .. "\0" .. root end

local function say(message) remex.status_message("LSP: " .. message:gsub("%s+", " ")) end
lsp.say = say

-- Files and their servers

local function update(file)
  if file.view:is_valid() and #file.sessions > 0 then
    problems.update(file.view, file.path, file.sessions, config.load().show_diagnostics ~= false)
  end
end

-- The list of completions opens by itself after letters that servers name.
local function set_triggers(file)
  local letters = {}
  for _, s in ipairs(file.sessions) do
    local can = s:can("completionProvider") and s.capabilities.completionProvider
    for _, c in ipairs(type(can) == "table" and can.triggerCharacters or {}) do
      if type(c) == "string" and c:match("^%p$") then letters[#letters + 1] = c end
    end
  end
  local all = file.view:clones()
  all[#all + 1] = file.view
  for _, view in ipairs(all) do
    local settings = view:settings()
    settings:erase("auto_complete_triggers")
    if #letters > 0 then
      local list = settings:get("auto_complete_triggers", {})
      list[#list + 1] = { selector = "(source, text) - comment", characters = table.concat(letters) }
      settings:set("auto_complete_triggers", list)
    end
  end
end

local function join(file, session)
  for _, s in ipairs(file.sessions) do
    if s == session then return end
  end
  table.insert(file.sessions, session)
  session:open(file.view, file.path, config.language(session.server, file.scope))
  if session.state == "ready" then
    set_triggers(file)
    update(file)
    lsp.marks.again(file)
    lsp.pull.later(session)
  end
end

-- Nothing joins a server any more that is about to end.
local function stop(session)
  local key = key_of(session.server, session.root)
  if sessions[key] == session then sessions[key] = nil end
  session:stop()
end

local function leave_idle(session)
  if next(session.documents) then return end
  remex.set_timeout(function()
    if not next(session.documents) then stop(session) end
  end, IDLE)
end

local function detach(buffer)
  local file = files[buffer]
  files[buffer] = nil
  if not file then return end
  for _, s in ipairs(file.sessions) do
    s:close(buffer)
    leave_idle(s)
  end
  if file.view:is_valid() then
    file.sessions = {}
    set_triggers(file)
    problems.clear(file.view)
    lsp.marks.clear(file.view)
    file.view:erase_status("lsp")
  end
end

local consider, attach_all

local on = {}

function on.ready(session)
  for _, file in pairs(files) do
    for _, s in ipairs(file.sessions) do
      if s == session then
        set_triggers(file)
        update(file)
        lsp.marks.again(file)
      end
    end
  end
  lsp.pull.later(session)
end

function lsp.update_path(session, path) on.diagnostics(session, path) end

function on.refresh(session, what)
  if what == "diagnostic" then return lsp.pull.later(session, true) end
  for buffer, file in pairs(files) do
    if session.documents[buffer] then lsp.marks.again(file) end
  end
end

-- A command of the user changes texts.
function on.apply(session, edit, reply)
  if not session.window then return reply { applied = false } end
  edits.apply(session.window, session, edit, function(count, why)
    -- What the server says next counts on the new text.
    session:flush()
    reply { applied = count ~= nil, failureReason = why ~= 0 and type(why) == "string" and why or nil }
  end)
end

function on.ask(session, message, actions, reply)
  local titles = {}
  for i, a in ipairs(actions) do titles[i] = type(a) == "table" and tostring(a.title) or "?" end
  remex.ask(session.name .. ": " .. message, titles, function(i) reply(i and actions[i] or nil) end)
end

function on.diagnostics(session, path, version)
  for buffer, file in pairs(files) do
    local d = session.documents[buffer]
    -- What is about an older text comes again for the newer one.
    if d and file.path == path and (not version or version >= d.version) then update(file) end
  end
end

function on.progress(session, what)
  for _, file in pairs(files) do
    if session.documents[file.buffer] and file.view:is_valid() then
      file.view:set_status("lsp", what and session.name .. ": " .. what:gsub("%s+", " ") or "")
    end
  end
end

function on.message(session, message) say(session.name .. ": " .. message) end

function on.ended(session, crashed, why)
  local key = key_of(session.server, session.root)
  if sessions[key] == session then sessions[key] = nil end
  complete.forget(session)
  local left = {}
  for _, file in pairs(files) do
    for i, s in ipairs(file.sessions) do
      if s == session then
        table.remove(file.sessions, i)
        left[#left + 1] = file
        if file.view:is_valid() then
          file.view:erase_status("lsp")
          problems.clear(file.view)
          lsp.marks.clear(file.view)
          set_triggers(file)
          update(file)
        end
        break
      end
    end
  end
  if not crashed then return end
  remex.log("LSP: " .. session.name .. " ended: " .. tostring(why) .. "\n" .. session.errors)
  local times = crashes[key] or {}
  crashes[key] = times
  times[#times + 1] = os.time()
  if #times > CRASHES and times[#times - CRASHES] > os.time() - WITHIN then
    given_up[key] = true
    return say(session.name .. " ended too often. The console says more; “LSP: Restart Servers” tries again")
  end
  say(session.name .. " ended, and starts again")
  remex.set_timeout(function()
    for _, file in ipairs(left) do
      if files[file.buffer] == file then consider(file, session.server) end
    end
  end, 1000)
end

local function start(server, program, root)
  local key = key_of(server, root)
  if not sessions[key] then
    local command = { program }
    for i = 2, #server.command do command[i] = server.command[i] end
    sessions[key] = Session.new(server, command, root, on, config.load().log == true)
  end
  return sessions[key]
end

-- A server may run code of the project, so it only starts in folders that the
-- user agreed to. Asks about the file that is shown, one question at a time.
local function ask()
  local view = remex.active_view()
  local file = view and files[view:buffer_id()]
  if asking or not file then return end
  for _, w in ipairs(file.waiting) do
    if not later[w.root] then
      asking = true
      return remex.ask("Start language servers in “" .. w.root:gsub("%c", "?") .. "”?\n\n" .. w.server.name .. " (" .. w.program
        .. ") offers completions, errors and more for this file. Language servers may run code of a project, such as"
        .. " its build scripts, so allow them only if you trust what is in this folder.",
        { "Allow", "Never in This Folder", "Not Now" }, function(i)
          asking = false
          if i == 3 or i == nil then
            later[w.root] = true
          else
            config.set_consent(w.root, i == 1 and "yes" or "no")
          end
          for _, f in pairs(files) do
            local waiting = {}
            for _, x in ipairs(f.waiting) do
              if x.root ~= w.root or later[x.root] then
                waiting[#waiting + 1] = x
              elseif i == 1 then
                join(f, start(x.server, x.program, x.root))
              end
            end
            f.waiting = waiting
          end
          ask()
        end)
    end
  end
end

-- Finds the program of a server, which is not to be one of the project. A server
-- may need a version, so that an older program counts as missing.
local versions = {}
local function find(server, root, f)
  local outside = { root }
  for _, w in ipairs(remex.windows()) do
    for _, folder in ipairs(w:folders()) do outside[#outside + 1] = folder end
  end
  remex.find_program(server.command[1], { outside = outside }, function(program)
    local needed = tonumber(server.min_version)
    if not program or not needed then return f(program) end
    if versions[program] then return f(versions[program] >= needed and program or nil) end
    remex.spawn({ program, "--version" }, { cwd = "/" }, function(result)
      versions[program] = tonumber((result.stdout or ""):match("%d+")) or 0
      f(versions[program] >= needed and program or nil)
    end)
  end)
end

-- Gives a file a server, if there is nothing against it.
function consider(file, server)
  local settings = config.load()
  local folders = file.view:window() and file.view:window():folders() or {}
  local root = config.root(file.path, folders, server.root_files)
  local key = key_of(server, root)
  if sessions[key] then return join(file, sessions[key]) end
  if given_up[key] or missing[server.name] or config.consent(settings, root) == "no" then return end
  find(server, root, function(program)
    if not program and server.otherwise then
      -- Another one does the same.
      if files[file.buffer] == file and file.view:is_valid() then consider(file, server.otherwise) end
    elseif not program then
      if not missing[server.name] then say(server.name .. " is not installed") end
      missing[server.name] = true
    elseif files[file.buffer] ~= file or not file.view:is_valid() then
      return
    elseif config.consent(config.load(), root) == "yes" then
      join(file, start(server, program, root))
    else
      table.insert(file.waiting, { server = server, program = program, root = root })
      ask()
    end
  end)
end

local function attach(view)
  if not view or not view:is_valid() or view:is_loading() then return end
  local buffer, path = view:buffer_id(), view:file_name()
  local scope = (view:syntax() or {}).scope or ""
  local file = files[buffer]
  if file and file.path == path and file.scope == scope then return end
  if file then detach(buffer) end
  local window = view:window()
  if not path or not window or view:element() then return end
  file = { buffer = buffer, view = view, path = path, scope = scope, sessions = {}, waiting = {} }
  files[buffer] = file
  local settings = config.load()
  if view:size() > (tonumber(settings.max_size) or math.huge) then return end
  local owner = adopted[path]
  if owner and owner.state == "ready" and not config.opened(path, window:folders()) then
    if remex.score_selector(scope, owner.server.selector) > 0 then join(file, owner) end
    return
  end
  for _, server in ipairs(config.servers_for(settings, scope)) do consider(file, server) end
end

function attach_all()
  for _, w in ipairs(remex.windows()) do
    for _, v in ipairs(w:views()) do attach(v) end
  end
end

-- What follows the text

for _, event in ipairs { "load", "activated", "post_save" } do
  remex.on(event, function(view)
    local buffer = view:buffer_id()
    local file = files[buffer]
    attach(view)
    if file and files[buffer] == file then
      for _, s in ipairs(file.sessions) do
        -- The file was read again, and the text may be another one.
        if event == "load" then s:changed(buffer) elseif event == "post_save" then s:saved(buffer) end
        lsp.pull.later(s, event == "post_save")
      end
    end
    if files[buffer] and event ~= "post_save" then lsp.marks.later(files[buffer]) end
    if event == "activated" then ask() end
  end)
end

-- It may have another syntax now. Later, as this package sets some, too.
remex.on("settings_changed", function(view)
  if view and files[view:buffer_id()] then remex.set_timeout(function() attach(view) end) end
  if not view then settings = nil end
end)

remex.on("files_changed", function(changed)
  for _, s in pairs(sessions) do s:files_changed(changed) end
end)

edits.renamed = function() remex.set_timeout(attach_all) end

local popup

remex.on("modified", { changes = true }, function(view, changes)
  local file = files[view:buffer_id()]
  if popup then
    popup = nil
    view:hide_popup()
  end
  if not file or #file.sessions == 0 then return end
  for _, s in ipairs(file.sessions) do
    s:changed(file.buffer, changes)
    lsp.pull.later(s)
  end
  problems.move(view, changes)
  lsp.marks.later(file)
  if view == remex.active_view() then lsp.signature.typed(view, changes) end
end)

remex.on("selection_modified", function(view)
  local file = files[view:buffer_id()]
  if not file then return end
  problems.show_status(view)
  if #file.sessions > 0 then
    lsp.marks.moved(view)
    lsp.signature.moved(view)
  end
end)

remex.on("close", function(view)
  local buffer = view:buffer_id()
  local file, other = files[buffer], view:clones()[1]
  complete.closed(view)
  if not other then return detach(buffer) end
  -- The text lives on in another tab.
  if file and file.view == view then
    file.view = other
    for _, s in ipairs(file.sessions) do s.documents[buffer].view = other end
  end
end)

local function clear_all()
  for buffer in pairs(files) do detach(buffer) end
end

remex.on("unload", clear_all)

remex.on("exit", function()
  for _, s in pairs(sessions) do s:stop() end
end)

-- Questions to servers

-- The servers of a view that can do something.
local function able(view, what)
  local file, out = files[view:buffer_id()], {}
  for _, s in ipairs(file and file.sessions or {}) do
    if s:can(what) then out[#out + 1] = s end
  end
  return out
end
lsp.able = able

-- Whether a text is in a tab that is on the screen.
function lsp.is_shown(view)
  local all = view:clones()
  all[#all + 1] = view
  for _, v in ipairs(all) do
    local w = v:window()
    for group = 0, w and w:num_groups() - 1 or -1 do
      if w:active_view_in_group(group) == v then return true end
    end
  end
  return false
end

function lsp.sessions() return sessions end
function lsp.attach_all() attach_all() end

-- Asks all of them, and gives a list of pairs of a session and its answer.
local function ask_all(view, what, method, at, more, f)
  local all, out, left = able(view, what), {}, 0
  left = #all
  if left == 0 then return say("no server can do this here") end
  for _, s in ipairs(all) do
    s:ask(method, view, at, more, function(result, problem)
      if result ~= nil then out[#out + 1] = { s, result } end
      if problem then remex.log("LSP: " .. s.name .. ": " .. tostring(problem.message)) end
      left = left - 1
      if left == 0 and view:is_valid() then f(out) end
    end)
  end
end

lsp.ask_all = ask_all

local function caret(view) return view:sel()[1][2] end
lsp.caret = caret

-- Our own link in popups. Texts of servers only ever link to the web.
local FIX, LINK = "remex:fix", "remex:link"

-- Only the last question counts, as the mouse may be elsewhere now.
local hovers = 0

local function show(view, at, body, open_link)
  if body == "" then return false end
  popup = true
  view:show_popup(html.style .. body, {
    at = at, max_width = 640, max_height = 400,
    on_navigate = function(link)
      if html.is_web(link) then return remex.open_url(link) end
      if link == FIX and view:is_valid() then
        view:hide_popup()
        lsp.actions.choose(view, remex.region(at), nil)
      elseif link == LINK and view:is_valid() and open_link then
        view:hide_popup()
        open_link()
      end
    end,
    on_hide = function() popup = nil end,
  })
  return true
end

-- What is wrong at a place, with a link to what can be done about it.
local function problems_at(view, at)
  local list = problems.at(view, at)
  local fix = #list > 0 and #able(view, "codeActionProvider") > 0
  return problems.html(list) .. (fix and '<p><a href="' .. FIX .. '">Fix…</a></p>' or "")
end

local function hover(view, at, nothing)
  hovers = hovers + 1
  local this, count = hovers, view:change_count()
  local own = problems_at(view, at)
  local link, open_link, waiting = "", nil, 2
  local function finish(body)
    own, waiting = body or own, waiting - 1
    if waiting > 0 then return end
    if this ~= hovers or not view:is_valid() or view:change_count() ~= count then return end
    if not show(view, at, own .. link, open_link) and nothing then nothing() end
  end
  lsp.links.at(view, at, function(found, session)
    if found then
      link = '<p><a href="' .. LINK .. '">Open ' .. html.escape(lsp.links.name(found)) .. "</a></p>"
      open_link = function() lsp.links.open(view, session, found) end
    end
    finish()
  end)
  if #able(view, "hoverProvider") == 0 then return finish() end
  ask_all(view, "hoverProvider", "textDocument/hover", at, nil, function(answers)
    local parts = { own }
    for _, a in ipairs(answers) do
      if type(a[2]) == "table" then parts[#parts + 1] = html.contents(a[2].contents) end
    end
    finish(table.concat(parts))
  end)
end

remex.on("hover", function(view, at, zone)
  -- Only over the text.
  if zone == 1 and files[view:buffer_id()] and config.load().show_hover ~= false then hover(view, at) end
end)

remex.on("query_completions", function(view, prefix, points, answer)
  local typed = false
  for _, s in ipairs(able(view, "completionProvider")) do
    typed = complete.ask(s, view, prefix, points[1], answer) or typed
  end
  return nil, typed
end)

-- The editor runs it for the completion that was chosen.
remex.text_command("lsp_complete", complete.insert)
remex.on("completion_selected", function(_, contents, show)
  if lsp.option("show_documentation") ~= false then complete.describe(contents, show) end
end)
complete.inserted = function(view) lsp.signature.look(view) end

remex.on("query_context", function(view, key, operator, operand)
  if key ~= "lsp.running" then return nil end
  local file = files[view:buffer_id()]
  local running = file ~= nil and file.sessions[1] ~= nil
  return (running == (operand ~= false)) == (operator ~= "not_equal")
end)

-- Commands

-- `what` the server has to do, one of several, or a function that says so.
local function command(name, what, run)
  remex.text_command(name, run, {
    is_enabled = function(view, args)
      if what then
        local needed = type(what) == "function" and what(args) or what
        for _, w in ipairs(type(needed) == "table" and needed or { needed }) do
          if #able(view, w) > 0 then return true end
        end
        return false
      end
      local file = files[view:buffer_id()]
      return file ~= nil and #file.sessions > 0
    end,
  })
end

lsp.command = command

local function when_loaded(view, f)
  if not view or not view:is_valid() then return end
  if view:is_loading() then return remex.set_timeout(function() when_loaded(view, f) end, 50) end
  f()
end

local function open(window, from, session, path, range)
  if from and from:is_valid() then from:run_command("add_jump_record") end
  adopted[path] = session
  local view = window:open_file(path)
  when_loaded(view, function()
    local at = text.to_point(view, range.start, session.encoding)
    view:set_sel(at)
    view:show_at_center(at)
  end)
end

-- Goes to one of several places. With `list`, they are shown even if there is
-- only one.
function lsp.pick(window, view, found, list)
  if #found == 0 then return say("nothing found") end
  if #found == 1 and not list then return open(window, view, found[1].session, found[1].path, found[1].range) end
  local items = {}
  for i, l in ipairs(found) do
    local path = config.opened(l.path, { l.session.root }) and l.path:sub(#l.session.root + 2) or l.path
    local place = l.path:match("[^/]*$") .. ":" .. l.range.start.line + 1
    items[i] = l.name and { trigger = l.name, annotation = l.note, details = html.escape(path .. ":" .. l.range.start.line + 1) }
      or { trigger = place, details = html.escape(path) }
  end
  window:show_quick_panel(items, function(i)
    if i then open(window, view, found[i].session, found[i].path, found[i].range) end
  end)
end

lsp.open = open

local function provider(args)
  local what = args.what or "definition"
  return what == "references" and "referencesProvider" or what .. "Provider"
end

command("lsp_goto", provider, function(view, args)
  local what, window = args.what or "definition", view:window()
  local more = what == "references" and { context = { includeDeclaration = true } } or nil
  ask_all(view, provider(args), "textDocument/" .. what, caret(view), more, function(answers)
    local found, seen = {}, {}
    for _, a in ipairs(answers) do
      local list = type(a[2]) == "table" and a[2] or {}
      if list.uri or list.targetUri then list = { list } end
      for _, l in ipairs(list) do
        local path, range = text.to_path(l.targetUri or l.uri), l.targetSelectionRange or l.range
        if path and text.is_range(range) then
          local id = path .. "\0" .. range.start.line .. ":" .. range.start.character
          if not seen[id] then found[#found + 1] = { session = a[1], path = path, range = range } end
          seen[id] = true
        end
      end
    end
    lsp.pick(window, view, found)
  end)
end)

command("lsp_hover", nil, function(view)
  hover(view, caret(view), function() say("nothing is known about this") end)
end)

command("lsp_rename", "renameProvider", function(view)
  local session, at, window = able(view, "renameProvider")[1], caret(view), view:window()
  local function rename(old)
    window:show_input_panel("New name for " .. old, old, function(new)
      if new == "" or new == old or not view:is_valid() or session.state ~= "ready" then return end
      local before = session.edits
      session:ask("textDocument/rename", view, at, { newName = new }, function(edit, problem)
        if not edit then return say(problem and tostring(problem.message) or "this cannot be renamed") end
        if session.edits ~= before then return say("nothing was renamed: the text was changed meanwhile") end
        edits.apply(window, session, edit, function(count, more)
          if not count then return say("nothing was renamed: " .. more) end
          if more > 0 then return say("renamed in " .. count .. " files, " .. more .. " of them in new tabs. None is saved yet") end
          say("renamed in " .. count .. (count == 1 and " file" or " files"))
        end)
      end)
    end)
  end
  local can = session.capabilities.renameProvider
  if type(can) ~= "table" or not can.prepareProvider then return rename(view:substr(view:word(at))) end
  session:ask("textDocument/prepareRename", view, at, nil, function(result, problem)
    if type(result) ~= "table" or not view:is_valid() then
      return say(problem and tostring(problem.message) or "this cannot be renamed")
    end
    local range = result.range or result
    local word = text.is_range(range) and text.to_region(view, range, session.encoding) or view:word(at)
    rename(type(result.placeholder) == "string" and result.placeholder or view:substr(word))
  end)
end)

command("lsp_next_problem", nil, function(view, args)
  local p = problems.next(view, args.forward ~= false)
  if not p then return say("no problems in this file") end
  view:run_command("add_jump_record")
  view:set_sel(p.region[1])
  view:show(p.region[1])
  show(view, p.region[1], problems_at(view, p.region[1]))
end)

remex.window_command("lsp_problems", function(window)
  local list, items = problems.all(sessions)
  if #list == 0 then return say("no problems") end
  window:show_quick_panel(items, function(i)
    if i then open(window, window:active_view(), list[i].session, list[i].path, list[i].range) end
  end)
end, { is_enabled = function() return next(sessions) ~= nil end })

local function restart()
  clear_all()
  for _, s in pairs(sessions) do stop(s) end
  adopted, crashes, given_up, missing, later, versions = {}, {}, {}, {}, {}, {}
  attach_all()
end

remex.window_command("lsp_restart", restart)

-- Asks again, also after “Never”.
remex.text_command("lsp_allow", function(view)
  local file = files[view:buffer_id()]
  if not file then return say("this is no file") end
  local folders = view:window():folders()
  for _, server in ipairs(config.servers_for(config.load(), file.scope)) do
    local root = config.root(file.path, folders, server.root_files)
    if config.is_too_large(root) then return say("servers do not start for all of " .. root) end
    config.set_consent(root, nil)
  end
  restart()
end)

lsp.pull = require "Remex LSP.lib.pull"(lsp)
lsp.links = require "Remex LSP.lib.links"(lsp)
lsp.marks = require "Remex LSP.lib.marks"(lsp)
lsp.signature = require "Remex LSP.lib.signature"(lsp)
lsp.actions = require "Remex LSP.lib.actions"(lsp)
require "Remex LSP.lib.format"(lsp)
require "Remex LSP.lib.symbols"(lsp)
require "Remex LSP.lib.renames"(lsp)

attach_all()
