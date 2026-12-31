-- The part of the plugin API that is easier to write in Lua. `call` runs a
-- function of the editor with plain values; `host` has a few more functions.
local call, host = ...

local remex = {}

-- An empty table is an object for the editor and in JSON, unless it is one of
-- these. Null is there for tables, which cannot contain nil.

local List = host.list
List.is_list = true
function remex.list(t) return setmetatable(t or {}, List) end
remex.null = host.null

-- As the one of Lua, but the editor has to know which coroutine runs.
function coroutine.wrap(f)
  local co = coroutine.create(f)
  local function pass(fine, ...)
    if fine then return ... end
    if coroutine.status(co) == "dead" then coroutine.close(co) end
    error((...), 0)
  end
  return function(...) return pass(coroutine.resume(co, ...)) end
end

-- Regions

local Region = {}
Region.__index = Region

function remex.region(a, b)
  return setmetatable({ a, b or a }, Region)
end

function Region:from() return math.min(self[1], self[2]) end
function Region:to() return math.max(self[1], self[2]) end
function Region:size() return math.abs(self[1] - self[2]) end
function Region:is_empty() return self[1] == self[2] end
function Region:contains(at)
  if type(at) == "table" then return at:from() >= self:from() and at:to() <= self:to() end
  return at >= self:from() and at <= self:to()
end
function Region:cover(other)
  local from, to = math.min(self:from(), other:from()), math.max(self:to(), other:to())
  if self[1] <= self[2] then return remex.region(from, to) end
  return remex.region(to, from)
end
function Region:intersects(other)
  return self:from() < other:to() and other:from() < self:to()
end
Region.__eq = function(x, y) return x[1] == y[1] and x[2] == y[2] end
Region.__tostring = function(r) return "(" .. r[1] .. ", " .. r[2] .. ")" end

-- Whatever a plugin leaves with the editor belongs to it, to go away with it.
-- This is the one that runs now.
local current

local function guarded(plugin, f, ...)
  local before = current
  current = plugin
  local result = table.pack(xpcall(f, host.traceback, ...))
  current = before
  if result[1] then return table.unpack(result, 2, result.n) end
  call("app.log", tostring(result[2]))
end

-- Functions that are called later are known by number to the editor.

local callbacks, next_callback = {}, 0
-- What an overlay or popup may still call, until the next one replaces it.
local groups = {}

local function callback(f, group)
  if f == nil then return nil end
  next_callback = next_callback + 1
  callbacks[next_callback] = { f = f, plugin = current }
  if group then table.insert(group, next_callback) end
  return next_callback
end

local function once(f, convert)
  local id
  id = callback(function(...)
    callbacks[id] = nil
    if convert then return f(convert(...)) end
    return f(...)
  end)
  return id
end

local function replace_group(name, f)
  local old, new = groups[name] or {}, {}
  groups[name] = new
  local result = f(new)
  for _, id in ipairs(old) do callbacks[id] = nil end
  return result
end

function host.callback(id, ...)
  local c = callbacks[id]
  if c then guarded(c.plugin, c.f, ...) end
end

-- Lua counts from 1, and the editor from 0.
local function from_index(i)
  if i < 0 then return nil end
  return i + 1
end

-- Views and windows

local View, Window, Sheet = {}, {}, {}
local function cache() return setmetatable({}, { __mode = "v" }) end

local function object(cache, class)
  return function(id)
    if id == nil then return nil end
    local o = cache[id]
    if not o then
      o = setmetatable({ id = id }, class)
      cache[id] = o
    end
    return o
  end
end

local to_view, to_window, to_sheet = object(cache(), View), object(cache(), Window), object(cache(), Sheet)
remex.view, remex.window = to_view, to_window

local function to_region(r) return r and setmetatable(r, Region) end
local function each(f)
  return function(list)
    for i, x in ipairs(list or {}) do list[i] = f(x) end
    return list
  end
end
local to_regions, to_views = each(to_region), each(to_view)

-- What functions return, if it is more than a plain value.
local view_results = {
  window = to_window, sel = to_regions, line = to_region, full_line = to_region, lines = to_regions,
  split_by_newlines = to_regions, word = to_region, expand_by_class = to_region, find = to_region,
  visible_region = to_region, extract_scope = to_region, find_by_selector = to_regions,
  indented_region = to_region, get_regions = to_regions, folded_regions = to_regions, unfold = to_regions,
  clones = to_views, hidden_lines = to_regions,
}
local window_results = {
  active_view = to_view, focused_view = to_view, views = to_views, views_in_group = to_views,
  active_view_in_group = to_view, transient_view_in_group = to_view, new_file = to_view, open_file = to_view,
  find_open_file = to_view, create_output_panel = to_view, find_output_panel = to_view,
}

local function id_of(x)
  local class = getmetatable(x)
  if class == View or class == Window or class == Sheet then return x.id end
  return x
end

-- Other methods go to the editor under the same name.
local function methods(class, prefix, results)
  class.__eq = function(a, b) return a.id == b.id end
  class.__tostring = function(o) return prefix .. " " .. o.id end
  class.__index = function(_, name)
    local own = rawget(class, name)
    if own then return own end
    if type(name) ~= "string" then return nil end
    local full, convert = prefix .. "." .. name, results[name]
    local function method(self, a, ...)
      if convert then return convert(call(full, self.id, id_of(a), ...)) end
      return call(full, self.id, id_of(a), ...)
    end
    rawset(class, name, method)
    return method
  end
end

methods(View, "view", view_results)
methods(Window, "window", window_results)
methods(Sheet, "view", { window = to_window })

function View:rowcol(at)
  local r = call("view.rowcol", self.id, at)
  return r[1], r[2]
end

function View:set_sel(regions)
  if type(regions) == "number" or getmetatable(regions) == Region then regions = { regions } end
  return call("view.set_sel", self.id, regions)
end

function View:text() return call("view.substr", self.id, { 0, call("view.size", self.id) }) end

-- The bytes that saving would write, or nil if the encoding lacks a character.
function View:encoded() return host.encoded(self.id) end

function View:find_all(pattern, flags, format, within)
  local found = call("view.find_all", self.id, pattern, flags, format, within)
  if format then return to_regions(found[1]), found[2] end
  return to_regions(found)
end

function View:extract_tokens_with_scopes(within)
  local list = call("view.extract_tokens_with_scopes", self.id, within)
  for _, t in ipairs(list) do t[1] = to_region(t[1]) end
  return list
end

function View:symbols()
  local list = call("view.symbols", self.id)
  for i, s in ipairs(list) do list[i] = { region = to_region(s[1]), name = s[2], kind = s[3] } end
  return list
end

-- The changes that the gutter shows.
function View:changes()
  local list = call("view.changes", self.id)
  for _, c in ipairs(list) do to_region(c.region) end
  return list
end

-- Options: at, above, max_width, max_height, on_navigate, on_hide.
function View:show_popup(html, o)
  o = o or {}
  replace_group("popup", function(g)
    call("view.show_popup", self.id, html, o.at, o.max_width, o.max_height,
      callback(o.on_navigate, g), callback(o.on_hide, g), o.above == true)
  end)
end

-- HTML in the text. Each phantom has a region, html, place ("inline", "below"
-- or "block") and maybe on_navigate. They replace the earlier ones of the key.
local places, last_phantom = { inline = 0, below = 1, block = 2 }, 0
function View:set_phantoms(key, phantoms)
  local list, links = {}, {}
  for i, p in ipairs(phantoms) do
    last_phantom = last_phantom + 1
    list[i] = { last_phantom, p.region, p.html, places[p.place or "inline"] }
    links[last_phantom] = p.on_navigate
  end
  local follow = next(links) and function(id, href)
    if links[id] then links[id](href) end
  end or nil
  replace_group("phantoms " .. self.id .. " " .. key, function(g)
    call("view.set_phantoms", self.id, key, list, callback(follow, g))
  end)
end
function View:erase_phantoms(key) self:set_phantoms(key, {}) end

-- Options: scope, icon, flags, annotations.
function View:add_regions(key, regions, o)
  o = o or {}
  call("view.add_regions", self.id, key, regions, o.scope, o.icon, o.flags, o.annotations)
end

local ViewSettings = {}
ViewSettings.__index = ViewSettings
function ViewSettings:get(key, default) return call("view.get_setting", self.id, key, default) end
function ViewSettings:has(key) return call("view.has_setting", self.id, key) end
function ViewSettings:set(key, value) return call("view.set_setting", self.id, key, value) end
function ViewSettings:erase(key) return call("view.erase_setting", self.id, key) end
function ViewSettings:all() return call("view.settings", self.id) end
function View:settings() return setmetatable({ id = self.id }, ViewSettings) end

function Window:open_file(path, flags) return to_view(call("window.open_file", self.id, path, flags)) end

-- A tab that shows HTML. Options: group, transient, on_navigate, on_close.
function Window:new_html_sheet(name, html, o)
  o = o or {}
  local navigate = callback(o.on_navigate)
  local close = once(function()
    if navigate then callbacks[navigate] = nil end
    if o.on_close then o.on_close() end
  end)
  local made = call("window.new_html_sheet", self.id, name, html, o.transient, o.group, navigate, close)
  return to_sheet(made[1])
end
function Sheet:set_contents(html) call("view.set_page", self.id, html) end
-- Scrolls to the element with an id: as far as needed, or to the top.
function Sheet:show(id, top) call("view.show_in_page", self.id, id, top) end

function Window:show_quick_panel(items, on_select, o)
  o = o or {}
  local plain = function(f) return f and function(i) f(from_index(i)) end end
  replace_group("overlay", function(g)
    call("window.show_quick_panel", self.id, items, (o.selected or 1) - 1, o.placeholder,
      callback(plain(on_select), g), callback(plain(o.on_highlight), g))
  end)
end

function Window:show_input_panel(caption, text, on_done, on_change, on_cancel)
  return to_view(replace_group("overlay", function(g)
    return call("window.show_input_panel", self.id, caption, text, callback(on_done, g),
      callback(on_change, g), callback(on_cancel, g))
  end))
end

-- Sends the text through a program without blocking the editor. Options: cwd, env,
-- limit in milliseconds. `result.apply()` changes what differs. Returns a function
-- that stops it.
function View:pipe(command, o, f)
  local id = once(function(result)
    result.apply = function() return host.apply(nil, nil, 0) end
    f(result)
  end)
  host.pipe(command, { view = self.id, cwd = o.cwd, env = o.env, limit = o.limit }, id)
  return function()
    callbacks[id] = nil
    host.stop(nil, nil, id)
  end
end

-- Settings files

local Settings = {}
Settings.__index = Settings
local setting_watchers = {}

function remex.load_settings(name)
  return setmetatable({ name = name, changes = {} }, Settings)
end
function Settings:get(key, default)
  local own = self.changes[key]
  if own ~= nil then return own end
  return call("settings.get", self.name, key, default)
end
function Settings:set(key, value) self.changes[key] = value end
function Settings:save()
  call("settings.save", self.name, self.changes)
  self.changes = {}
end

-- The editor

for _, name in ipairs {
  "version", "platform", "arch", "packages_path", "installed_packages_path", "cache_path", "run_command",
  "status_message", "get_clipboard", "set_clipboard", "open_url", "score_selector", "find_resources",
  "load_resource", "packages", "package_files", "encode_value", "decode_value", "list_syntaxes",
  "find_syntax_for_file", "expand_variables", "ui_info", "log", "trash", "create_file", "move_file",
} do
  local full = "app." .. name
  remex[name] = function(...) return call(full, ...) end
end

function remex.active_window() return to_window(call("app.active_window")) end
function remex.active_view()
  local w = remex.active_window()
  return w and w:active_view()
end
function remex.windows() return each(to_window)(call("app.windows")) end
function remex.new_window() return to_window(call("app.new_window")) end
function remex.set_timeout(f, ms) call("app.set_timeout", once(f), ms or 0) end
function remex.ask(text, buttons, f) call("app.ask", text, buttons, f and once(f, from_index)) end
function remex.file_dialog(options, f) call("app.file_dialog", options, once(f)) end

-- Runs a program without blocking the editor. Options: cwd, input, env. What it
-- reads and writes are bytes in any encoding.
function remex.spawn(command, options, f)
  if type(options) == "function" then options, f = {}, options end
  host.spawn(command, options or {}, once(f or function() end))
end

-- Passes the path of a program, or nil. Without a function it is returned, which
-- may wait for the shell. Options: outside, a list of folders that it must not
-- be in.
function remex.find_program(name, options, f)
  local outside = options and options.outside or {}
  if not f then return call("app.find_program", name, outside) end
  host.find_program(name, outside, once(f))
end

-- Starts a program that keeps running. Options: cwd, env, on_output(bytes),
-- on_error(bytes), on_exit(code, problem).
local Process = {}
Process.__index = Process
function remex.start(command, o)
  o = o or {}
  local id
  id = callback(function(kind, bytes, code)
    if kind == "exit" then
      callbacks[id] = nil
      if o.on_exit then o.on_exit(code, bytes ~= "" and bytes or nil) end
    elseif o["on_" .. kind] then
      o["on_" .. kind](bytes)
    end
  end)
  host.start(command, { cwd = o.cwd, env = o.env }, id)
  return setmetatable({ id = id }, Process)
end
function Process:write(bytes)
  assert(type(bytes) == "string", "a program reads text")
  return host.write(bytes .. "", nil, self.id)
end
function Process:close() return host.write(nil, nil, self.id) end
function Process:stop()
  callbacks[self.id] = nil
  host.stop(nil, nil, self.id)
end
function Process:is_running() return callbacks[self.id] ~= nil end

remex.class = {
  word_start = 1, word_end = 2, punctuation_start = 4, punctuation_end = 8, sub_word_start = 16,
  sub_word_end = 32, line_start = 64, line_end = 128, empty_line = 256,
}
remex.find_flags = { literal = 1, ignore_case = 2, whole_word = 4, reverse = 8, wrap = 16 }
remex.open_flags = { position = 1, transient = 4, side_by_side = 16, new_view = 64, background = 256 }
remex.region_flags = {
  draw_empty = 1, hide_on_minimap = 2, draw_empty_as_overwrite = 4, persistent = 16, no_fill = 32,
  hidden = 128, no_outline = 256, solid_underline = 512, stippled_underline = 1024, squiggly_underline = 2048,
  color_text = 4096,
}

-- Commands and events

local commands, listeners = {}, {}

local function command(kind)
  return function(name, run, options)
    local c = options or {}
    c.kind, c.run, c.plugin = kind, run, current
    commands[name] = c
  end
end

-- Options: is_enabled(target, args), selector.
remex.text_command = command("text")
remex.window_command = command("window")
remex.app_command = command("app")

-- Options: selector, which the place of the first cursor has to match, and
-- changes, to get them with the event modified.
function remex.on(event, options, f)
  if type(options) == "function" then options, f = {}, options end
  assert(type(f) == "function", "a listener must be a function")
  listeners[event] = listeners[event] or {}
  -- Who follows changes comes first, as others may change the text again.
  if options.changes then call("app.want_changes") end
  if event == "files_changed" then call("app.want_files") end
  table.insert(listeners[event], options.changes and 1 or #listeners[event] + 1, { f = f, selector = options.selector, plugin = current })
end

local function applies(selector, view)
  if not selector or not view then return true end
  local s = view:sel()[1]
  return s ~= nil and view:match_selector(s[2], selector)
end

function host.has_command(name, kind)
  local c = commands[name]
  return c ~= nil and (c.kind == "text") == (kind == "text")
end

function host.run(name, view, window, args)
  local c = commands[name]
  -- Keys and other plugins do not ask before.
  if not host.is_enabled(name, view, window, args) then return end
  local target = c.kind == "text" and to_view(view) or c.kind == "window" and to_window(window) or nil
  if c.kind == "app" then guarded(c.plugin, c.run, args or {}) else guarded(c.plugin, c.run, target, args or {}) end
end

function host.is_enabled(name, view, window, args)
  local c = commands[name]
  if not c then return nil end
  view = to_view(view)
  if c.kind == "text" and (not view or not applies(c.selector, view)) then return false end
  if not c.is_enabled then return true end
  if c.kind == "app" then return guarded(c.plugin, c.is_enabled, args or {}) and true or false end
  local target = c.kind == "text" and view or to_window(window)
  return guarded(c.plugin, c.is_enabled, target, args or {}) and true or false
end

local function to_place(p) return { row = p[2], col = p[3], utf16 = p[4], utf8 = p[5] } end
local function to_change(c)
  return { region = remex.region(c[1][1], c[2][1]), text = c[5], from = to_place(c[1]), to = to_place(c[2]) }
end

local window_events = { new_window = true, pre_close_window = true }

function host.event(event, target, a, b)
  local all = listeners[event]
  if not all then return end
  if event == "modified" then each(to_change)(a) end
  if event == "files_changed" then
    for _, l in ipairs(all) do guarded(l.plugin, l.f, a) end
    return
  end
  if event == "pre_rename" then
    -- The rename waits if a plugin asks for the function that goes on with it.
    local function wait()
      call("app.hold_rename", b)
      return function() return call("app.finish_rename", b) end
    end
    for _, l in ipairs(all) do guarded(l.plugin, l.f, a[1], a[2], wait) end
    return
  elseif event == "pre_save" then
    -- Plugins only get this if the file can wait.
    local id = target
    a = a and function(limit)
      local hold = call("app.hold_save", id, limit and math.ceil(limit))
      return function() call("app.finish_save", hold) end,
        function() return hold ~= nil and call("app.is_save_held", hold) end
    end or nil
  elseif event == "completion_selected" then
    local contents = a
    b = function(html) call("app.describe_completion", contents, html) end
  end
  local subject = (window_events[event] and to_window or to_view)(target)
  for _, l in ipairs(all) do
    if window_events[event] or applies(l.selector, subject) then guarded(l.plugin, l.f, subject, a, b) end
  end
end

function host.context(view, key, op, operand, match_all)
  for _, l in ipairs(listeners.query_context or {}) do
    local answer = guarded(l.plugin, l.f, to_view(view), key, op, operand, match_all)
    if answer ~= nil then return answer and true or false end
  end
end

function host.rewrite(view, name, args)
  for _, l in ipairs(listeners.text_command or {}) do
    local new, new_args = guarded(l.plugin, l.f, to_view(view), name, args)
    if new then return new, new_args or {} end
  end
end

function host.completions(view, prefix, points, request)
  view = to_view(view)
  local function answer(items, o) call("app.add_completions", request, items or {}, o or {}) end
  for _, l in ipairs(listeners.query_completions or {}) do
    if applies(l.selector, view) then
      local items, only = guarded(l.plugin, l.f, view, prefix, points, answer)
      only = only == true and { words = false, files = false } or {}
      call("app.add_completions", request, items, only)
    end
  end
end

-- Without a plugin, all of them.
local function forget(plugin)
  for _, l in ipairs(listeners.unload or {}) do
    if not plugin or l.plugin == plugin then guarded(l.plugin, l.f) end
  end
  for id, c in pairs(callbacks) do
    if not plugin or c.plugin == plugin then
      callbacks[id] = nil
      host.stop(nil, nil, id)
    end
  end
  if not plugin then commands, listeners = {}, {} end
  for name, c in pairs(commands) do
    if c.plugin == plugin then commands[name] = nil end
  end
  for _, all in pairs(listeners) do
    for i = #all, 1, -1 do
      if all[i].plugin == plugin then table.remove(all, i) end
    end
  end
end

-- Runs the code of a plugin. Its globals stay its own.
function host.load(plugin, code)
  forget(plugin)
  if not code then return end
  local env = setmetatable({}, { __index = _G })
  local f, problem = load(code, "@" .. plugin, "t", env)
  if not f then return call("app.log", problem) end
  guarded(plugin, f)
end

local console = setmetatable({}, {
  __index = function(_, name)
    if name == "view" then return remex.active_view() end
    if name == "window" then return remex.active_window() end
    return _G[name]
  end,
})

function host.eval(code)
  local f, problem = load("return " .. code, "=console", "t", console)
  if not f then f, problem = load(code, "=console", "t", console) end
  if not f then return call("app.log", problem) end
  local result = table.pack(guarded(nil, f))
  if result.n > 0 and result[1] ~= nil then print(table.unpack(result, 1, result.n)) end
end

function _G.print(...)
  local out = table.pack(...)
  for i = 1, out.n do
    local x = out[i]
    local plain = type(x) == "table" and (getmetatable(x) or List) == List
    out[i] = plain and call("app.encode_value", x) or tostring(x)
  end
  call("app.log", table.concat(out, "\t"))
end

_G.remex = remex
package.loaded.remex = remex

-- Files of a package that others use are read again after a change.
local modules = {}

function host.forget_modules(package_name)
  local prefix = "Packages/" .. package_name .. "/"
  for name, path in pairs(modules) do
    if path:sub(1, #prefix) == prefix then package.loaded[name], modules[name] = nil, nil end
  end
end

function host.forget_all()
  for name in pairs(modules) do package.loaded[name] = nil end
  forget()
  modules = {}
end

-- `require "Package.file"` finds the files of packages.
table.insert(package.searchers, 2, function(name)
  local path = host.find_module(name)
  if not path then return "no package has a file for " .. name end
  return function()
    modules[name] = path
    local f, problem = load(call("app.load_resource", path), "@" .. path, "t", setmetatable({}, { __index = _G }))
    if not f then error(problem, 0) end
    return f(name)
  end
end)
