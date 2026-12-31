-- Messages of the protocol: a header with the length, and JSON.

local M = {}

local MAX_HEADER, MAX_LENGTH = 1 << 16, 1 << 28

function M.pack(message)
  local text = remex.encode_value(message)
  return "Content-Length: " .. #text .. "\r\n\r\n" .. text
end

-- Returns a function that takes bytes as they come, and gives each message to
-- `on_message`. It returns what is wrong if this cannot be the protocol.
function M.reader(on_message)
  local parts, size, need = {}, 0, nil
  return function(bytes)
    parts[#parts + 1], size = bytes, size + #bytes
    -- Putting the parts together only pays if a message may be complete.
    if size == 0 or need and size < need then return nil end
    local all, at = #parts == 1 and parts[1] or table.concat(parts), 1
    -- There may be thousands of messages, so the rest is only cut off once.
    while at <= #all do
      if not need then
        local _, last = all:find("\r\n\r\n", at, true)
        if not last then
          if #all - at + 1 > MAX_HEADER then return "a message without an end of its header" end
          break
        end
        need = tonumber(("\n" .. all:sub(at, last)):lower():match("\ncontent%-length: *(%d+)\r"))
        if not need or need > MAX_LENGTH then return "a message without a length" end
        at = last + 1
      elseif #all - at + 1 < need then
        break
      else
        local body = all:sub(at, at + need - 1)
        at, need = at + need, nil
        local good, message = pcall(remex.decode_value, body)
        if not good or type(message) ~= "table" then return "a message that is no JSON" end
        -- One that is not expected must not keep the others away.
        local done, problem = pcall(on_message, message)
        if not done then remex.log("LSP: " .. tostring(problem)) end
      end
    end
    parts = { all:sub(at) }
    size = #parts[1]
  end
end

return M
