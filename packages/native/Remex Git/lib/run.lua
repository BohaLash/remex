-- Runs Git, one step after another without blocking the editor.
local M = {}

-- An error for the user, not for the console.
function M.fail(text) error({ user = text }, 0) end

local waiting, owner = {}, nil

local function release(co)
  if owner ~= co then return end
  owner = table.remove(waiting, 1)
  if owner then
    local next_one = owner
    remex.set_timeout(function() M.resume(next_one) end)
  end
end

function M.resume(co, ...)
  local ok, problem = coroutine.resume(co, ...)
  if coroutine.status(co) == "dead" then release(co) end
  if ok then return end
  if type(problem) ~= "table" or not problem.user then error(problem, 0) end
  remex.status_message("Git: " .. problem.user)
end

-- Runs a function that may wait for programs and answers.
function M.task(f, ...) M.resume(coroutine.create(f), ...) end

local function await(start)
  local co = coroutine.running()
  start(function(...) M.resume(co, ...) end)
  return coroutine.yield()
end

-- What changes the index comes one after another. Ends with the task.
function M.alone()
  local co = coroutine.running()
  if owner == co then return end
  if not owner then
    owner = co
    return
  end
  table.insert(waiting, co)
  coroutine.yield()
end

-- Others may go on until there is an answer.
function M.confirm(text, yes)
  local co = coroutine.running()
  local was_alone = owner == co
  release(co)
  local answer = await(function(done) remex.ask(text, { yes, "Cancel" }, done) end)
  if answer ~= 1 then M.fail("Nothing was changed") end
  if was_alone then M.alone() end
end

-- The editor may have been started by a hook of another repository. False
-- removes these variables.
local environment = { GIT_TERMINAL_PROMPT = "0" }
-- Without this Git may get missing objects from a server, with a program that
-- the repository names. Settings of the repository cannot allow it again.
local offline = { GIT_ALLOW_PROTOCOL = "none", GIT_NO_LAZY_FETCH = "1" }
for _, name in ipairs {
  "DIR", "WORK_TREE", "INDEX_FILE", "COMMON_DIR", "OBJECT_DIRECTORY", "ALTERNATE_OBJECT_DIRECTORIES", "PREFIX",
  "NAMESPACE", "EXTERNAL_DIFF", "DIFF_OPTS", "CONFIG_PARAMETERS", "GLOB_PATHSPECS", "NOGLOB_PATHSPECS",
  "ICASE_PATHSPECS", "LITERAL_PATHSPECS",
} do
  environment["GIT_" .. name] = false
end
for name, value in pairs(environment) do offline[name] = value end

-- The settings of a repository can name programs. None of them may run, apart
-- from the clean filters, which decide what Git stores.
local careful = {
  "--no-pager", "--no-optional-locks", "--literal-pathspecs",
  "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null",
  "-c", "core.quotePath=false", "-c", "diff.suppressBlankEmpty=false",
  "-c", "apply.whitespace=nowarn", "-c", "apply.ignoreWhitespace=no",
}
-- For a commit hooks and signatures are wanted.
local with_hooks = { "--no-pager", "-c", "core.fsmonitor=false" }

M.diff = {
  "-p", "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "--submodule=short",
  "--ignore-submodules=dirty", "--src-prefix=a/", "--dst-prefix=b/", "--patience",
}

-- Joins lists and words to one command.
function M.list(...)
  local all = {}
  for _, part in ipairs { ... } do
    if type(part) == "table" then
      for _, x in ipairs(part) do all[#all + 1] = x end
    else
      all[#all + 1] = part
    end
  end
  return all
end

local program

-- Options: input, hooks. Waits for the result.
function M.git(folder, args, options)
  options = options or {}
  program = program or remex.find_program("git") or M.fail("The program git was not found")
  local command = M.list(program, options.hooks and with_hooks or careful, args)
  return await(function(done)
    remex.spawn(command, { cwd = folder, input = options.input, env = options.hooks and environment or offline }, done)
  end)
end

-- The line of an error that says the most.
function M.reason(result)
  local text = "\n" .. result.stderr
  local line = text:match("\nfatal: ([^\n]+)") or text:match("\nerror: ([^\n]+)") or text:match("\n([^\n]+)")
  return line or "it ended with code " .. result.code
end

function M.must(folder, args, options)
  local result = M.git(folder, args, options)
  if result.code ~= 0 then M.fail(M.reason(result)) end
  return result.stdout
end

-- The repository of a folder: its main folder, and the way from there.
function M.repository(folder)
  local result = M.git(folder, { "rev-parse", "--show-toplevel", "--show-prefix" })
  if result.stderr:find("not a git repository", 1, true) then M.fail("This is not in a repository") end
  if result.code ~= 0 then M.fail(M.reason(result)) end
  local top, prefix = result.stdout:match("^(.*)\n([^\n]*)\n$")
  return top, prefix
end

-- The last commit, or what stands for no files at all.
function M.head(top)
  local result = M.git(top, { "rev-parse", "--verify", "-q", "HEAD^{commit}" })
  if result.code == 0 then return result.stdout:match("%x+"), true end
  return M.must(top, { "hash-object", "-t", "tree", "--stdin" }, { input = "" }):match("%x+"), false
end

-- Where a file is: `top` and `path` for Git, `mode` if the index has it.
function M.find(file)
  if not file then M.fail("The text is not in a file yet") end
  local folder, name = file:match("^(.*/)([^/]+)$")
  local top, prefix = M.repository(folder)
  local f = { top = top, path = prefix .. name, name = name }
  local list = M.must(top, { "ls-files", "-s", "-v", "-z", "--", f.path })
  local tag, mode, stage = list:match("^(%S+) (%d+) %x+ (%d)\t")
  if tag then
    f.mode, f.is_conflict = mode, stage ~= "0"
    f.is_hidden = tag == "S" or tag:lower() == tag
  end
  return f
end

local entities = { ["&"] = "&amp;", ["<"] = "&lt;", [">"] = "&gt;", ['"'] = "&quot;" }

-- Texts of a repository are from anybody.
function M.html(text)
  return (text:gsub("[&<>\"]", entities):gsub("[%c]", " "))
end

return M
