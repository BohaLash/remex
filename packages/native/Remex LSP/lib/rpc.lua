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
    while size > 0 and (not need or size >= need) do
      local all = table.concat(parts)
      parts = { all }
      if not need then
        local _, last = all:find("\r\n\r\n", 1, true)
        if not last then return size > MAX_HEADER and "a message without an end of its header" or nil end
        need = tonumber(("\n" .. all:sub(1, last)):lower():match("\ncontent%-length: *(%d+)\r"))
        if not need or need > MAX_LENGTH then return "a message without a length" end
        parts, size = { all:sub(last + 1) }, size - last
      else
        local body = all:sub(1, need)
        parts, size, need = { all:sub(need + 1) }, size - need, nil
        local good, message = pcall(remex.decode_value, body)
        if not good or type(message) ~= "table" then return "a message that is no JSON" end
        -- One that is not expected must not keep the others away.
        local done, problem = pcall(on_message, message)
        if not done then remex.log("LSP: " .. tostring(problem)) end
      end
    end
  end
end

return M
