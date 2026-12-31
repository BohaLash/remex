-- Formats Rust with rustfmt. It gets the text from the editor and gives back the new
-- one, so files that are not saved yet work, too, and nobody else writes to them.

local RUST, MB = "source.rust", 1 << 20
local settings = remex.load_settings("Remex Rustfmt.sublime-settings")

local function say(text) remex.status_message("Rustfmt: " .. text) end

local function read(path)
  local file = io.open(path, "rb")
  local text = file and file:read("a")
  if file then file:close() end
  return text
end

-- The edition in a table of a file such as Cargo.toml, or `true` if the workspace
-- has it, and whether there is such a table.
local function edition_in(text, wanted)
  local name, found, edition = "", wanted == "", nil
  for line in text:gmatch("[^\r\n]+") do
    local header = line:match("^%s*%[+%s*([^%]]-)%s*%]")
    if header then
      name = header
      found = found or name == wanted
    elseif name == wanted then
      edition = edition or line:match("^%s*edition%s*=%s*[\"']([%w]+)[\"']")
        or line:find("^%s*edition%s*%.%s*workspace%s*=%s*true") and true
        or line:find("^%s*edition%s*=%s*{%s*workspace%s*=%s*true") and true
    end
  end
  return edition, found
end

-- The edition of a file, or nil if rustfmt finds it itself. rustfmt only looks for
-- its own settings, and Cargo tells it the edition.
local function edition_for(folder)
  local in_workspace, in_settings = false, false
  while folder do
    local cargo = read(folder .. "/Cargo.toml")
    if cargo then
      if not in_workspace then
        local edition, is_package = edition_in(cargo, "package")
        if type(edition) == "string" then return edition end
        -- What Cargo takes if there is none.
        if is_package and not edition then return "2015" end
        in_workspace = is_package
      end
      local edition = edition_in(cargo, "workspace.package")
      if in_workspace and type(edition) == "string" then return edition end
    end
    for _, name in ipairs { "/rustfmt.toml", "/.rustfmt.toml" } do
      local own = read(folder .. name)
      in_settings = in_settings or own and edition_in(own, "") ~= nil
    end
    folder = folder ~= "" and folder:match("^(.*)/[^/]*$") or nil
  end
  if in_settings then return nil end
  local edition = settings:get("edition")
  return type(edition) == "string" and edition or nil
end

-- What is wrong, and where: row and column from 0.
local function reason(result)
  local text = result.stderr
  local what = text:match("^error[^:\n]*: ([^\n]+)") or text:match("\nerror[^:\n]*: ([^\n]+)") or text:match("[^\n]+")
  local row, column = text:match("%-%-> [^\n]-:(%d+):(%d+)")
  if row then return ("line %s: %s"):format(row, what), row - 1, column - 1 end
  return what or "rustfmt ended with code " .. tostring(result.code)
end

-- What stops the program, for each buffer that is being formatted.
local running = {}

local function finish(view, id)
  local stop = running[id]
  running[id] = nil
  if stop then stop() end
  if view:is_valid() then view:erase_status("rustfmt") end
end

remex.on("unload", function()
  for _, window in ipairs(remex.windows()) do
    for _, view in ipairs(window:views()) do view:erase_status("rustfmt") end
  end
end)

-- `done` gets how many places were changed, or nil, what is wrong and where. For a
-- file that is being saved there is a `limit` in milliseconds, and `is_wanted`, which
-- tells whether it still waits.
local function format(view, done, limit, is_wanted)
  local command = settings:get("command")
  if type(command) ~= "table" or type(command[1]) ~= "string" then
    return done(nil, "“command” in the settings has to be a list")
  end
  if view:is_loading() then return done(nil, "the file is still being read") end
  if view:is_read_only() then return done(nil, "the text cannot be changed") end
  local size, most = view:size() / MB, tonumber(settings:get("max_size")) or 32
  if size > most then return done(nil, "the file is larger than “max_size” in the settings") end
  -- rustfmt would add a line.
  if size < 0.01 and not view:text():find("%S") then return done(0) end

  local path, outside = view:file_name(), {}
  local folder = path and path:match("^(.*)/[^/]*$")
  for _, window in ipairs(remex.windows()) do
    for _, f in ipairs(window:folders()) do outside[#outside + 1] = f end
  end
  remex.find_program(command[1], { outside = outside }, function(program)
    if not program then return done(nil, ("the program %s was not found"):format(command[1])) end
    local words = table.move(command, 2, #command, 2, { program })
    local edition = edition_for(folder)
    if edition then table.move({ "--edition", edition }, 1, 2, #words + 1, words) end

    local function run()
      if not view:is_valid() then return end
      local id = view:buffer_id()
      finish(view, id)
      if size > 1 then view:set_status("rustfmt", "Formatting…") end
      running[id] = view:pipe(words, {
        cwd = folder ~= "" and folder or "/",
        limit = limit,
        -- A missing toolchain is not loaded from the internet without asking.
        env = { RUSTUP_AUTO_INSTALL = "0" },
      }, function(result)
        finish(view, id)
        if not view:is_valid() or is_wanted and not is_wanted() then return end
        if result.stopped == "late" then return done(nil, "it took longer than “save_timeout” in the settings") end
        if result.stopped then
          if size < 1 then return run() end
          return done(nil, "stopped, because the text has changed")
        end
        if result.code ~= 0 then return done(nil, reason(result)) end
        if not result.apply() then return done(nil, "the text cannot be changed") end
        done(result.places)
      end)
    end
    run()
  end)
end

remex.text_command("rustfmt", function(view)
  format(view, function(places, why, row, column)
    if places then return say(places == 0 and "already formatted" or "formatted") end
    say(why)
    if row then
      local at = view:text_point(row, column)
      view:set_sel(at)
      view:show(at)
    end
  end)
end, { selector = RUST })

-- Why a file that is being saved was not formatted, for each buffer.
local problems = {}

remex.on("pre_save", { selector = RUST }, function(view, wait)
  if not wait or settings:get("format_on_save") ~= true then return end
  local limit = tonumber(settings:get("save_timeout")) or 2000
  -- The program is stopped first, so that it can be said why.
  local save, is_waiting = wait(limit + 500)
  format(view, function(places, why)
    problems[view:buffer_id()] = why
    save()
  end, limit, is_waiting)
end)

-- Large files are saved in the background, so only now can this be said.
remex.on("post_save", function(view)
  local id = view:buffer_id()
  if problems[id] then say("saved without formatting: " .. problems[id]) end
  problems[id] = nil
end)

remex.app_command("rustfmt_toggle_on_save", function()
  local on = settings:get("format_on_save") ~= true
  settings:set("format_on_save", on)
  settings:save()
  say(on and "files are formatted when you save them" or "files are saved as they are")
end)
