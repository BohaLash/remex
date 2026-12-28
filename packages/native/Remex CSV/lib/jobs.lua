-- Work that may take long, done in slices so that typing goes on meanwhile.

local M = {}

-- Seconds that a job may take at once: at first, and then in each slice.
local FIRST, SLICE = 0.05, 0.008

local running = {}

local function id_of(view, kind) return view.id .. " " .. kind end

function M.stop(view, kind) running[id_of(view, kind)] = nil end

-- Runs `f(pause)`, which has to call `pause(part)` often. It stops if the text
-- changes meanwhile, or if another job of this kind begins. With a label it
-- says how far it is, as `part` from 0 to 1. The first time that `pause` waited
-- it returns "first". With `later` it also begins with a small slice.
function M.run(view, kind, label, f, later)
  local id, me = id_of(view, kind), {}
  running[id] = me
  local count, slices = view:change_count(), 0
  local stop, calls, done = 0, 0, 0
  local function pause(part)
    calls = calls + 1
    if calls & 15 ~= 0 or os.clock() < stop then return end
    done = part or done
    return coroutine.yield()
  end
  local co = coroutine.create(function() f(pause) end)
  local function step()
    if running[id] ~= me then return end
    -- The view may be gone.
    local ok, now = pcall(view.change_count, view)
    if not ok or now ~= count then
      running[id] = nil
      if ok and label then
        view:erase_status("csv_job")
        remex.status_message("CSV: the text was changed, so “" .. label .. "” was stopped")
      end
      return
    end
    slices = slices + 1
    stop = os.clock() + (slices == 1 and not later and FIRST or SLICE)
    local went, problem = coroutine.resume(co, slices == 2 and "first" or nil)
    if coroutine.status(co) == "dead" then
      if running[id] == me then running[id] = nil end
      if label and slices > 1 then view:erase_status("csv_job") end
      if not went then error(problem, 0) end
      return
    end
    if label then view:set_status("csv_job", label .. "… " .. math.floor(done * 100) .. "%") end
    remex.set_timeout(step, 1)
  end
  step()
end

-- Sorts strings in place, like `table.sort` with pauses.
function M.sort(list, pause)
  local n, size = #list, 1 << 14
  if n <= size then return table.sort(list) end
  for from = 1, n, size do
    local part = table.move(list, from, math.min(from + size - 1, n), 1, {})
    table.sort(part)
    table.move(part, 1, #part, from, list)
    for _ = 1, 16 do pause() end
  end
  local other = {}
  while size < n do
    for from = 1, n, size * 2 do
      local a, a_end = from, math.min(from + size, n + 1)
      local b, b_end = a_end, math.min(from + size * 2, n + 1)
      for i = from, b_end - 1 do
        if b >= b_end or a < a_end and list[a] <= list[b] then
          other[i], a = list[a], a + 1
        else
          other[i], b = list[b], b + 1
        end
        if i & 63 == 0 then pause() end
      end
    end
    table.move(other, 1, n, 1, list)
    size = size * 2
  end
end

return M
