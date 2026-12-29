-- Keeps only what is harmless in HTML from a document: no styles, no scripts,
-- and no links or pictures that the options do not allow.

-- What tags become. Others go away, but not the text in them.
local tags = {}
for name in ([[a b strong i em u code tt kbd var small big del s strike p div span br hr ul ol li pre blockquote
  h1 h2 h3 h4 h5 h6 table thead tbody tfoot tr td th]]):gmatch("%S+") do
  tags[name] = name
end
for name in ([[center section article header footer main nav aside figure figcaption details summary dl dt dd
  address]]):gmatch("%S+") do
  tags[name] = "div"
end
tags.ins, tags.samp, tags.cite, tags.dfn = "u", "code", "i", "i"

-- These go away with what is in them.
local dropped = { script = true, style = true, title = true, iframe = true, textarea = true, svg = true }

local sides = { left = true, right = true, center = true }

local function attributes(s, decode)
  local out, at = {}, 1
  while true do
    local name, p = s:match("^[%s/]*([^%s=/>]+)%s*()", at)
    if not name then return out end
    local value
    if s:sub(p, p) == "=" then
      p = s:match("^=%s*()", p)
      local quote = s:match("^[\"']", p)
      if quote then
        local to = s:find(quote, p + 1, true) or #s + 1
        value, p = s:sub(p + 1, to - 1), to + 1
      else
        value, p = s:match("^([^%s>]*)()", p)
      end
    end
    name = name:lower()
    out[name] = out[name] or decode(value or "")
    at = p
  end
end

local function text_of(s, decode, escape) return escape(decode(s)) end

return function(s, o, decode, escape)
  local out, at = {}, 1
  -- The text in small letters, and which tags have no more ends in it.
  local small, endless = nil, {}
  local function put(x) out[#out + 1] = x end
  while at <= #s do
    local from = s:find("<", at, true)
    if not from then break end
    put(text_of(s:sub(at, from - 1), decode, escape))
    at = from
    if s:find("^<!%-%-", at) then
      local _, to = s:find("-->", at + 4, true)
      at = (to or #s) + 1
    elseif s:find("^<[!?]", at) then
      at = (s:find(">", at, true) or #s) + 1
    else
      local close, name, p = s:match("^<(/?)(%a[%w%-]*)()", at)
      if not name then
        put("&lt;")
        at = at + 1
      else
        -- A quoted value may have a `>`.
        local to = p
        while to <= #s and s:sub(to, to) ~= ">" do
          local quote = s:match("^=%s*([\"'])", to)
          if quote then
            local open = s:find(quote, to, true)
            to = s:find(quote, open + 1, true) or #s
          end
          to = to + 1
        end
        local inside = s:sub(p, to - 1)
        at, name = to + 1, name:lower()
        local tag = tags[name]
        if close == "/" then
          if tag and tag ~= "br" and tag ~= "hr" then put("</" .. tag .. ">") end
        elseif dropped[name] then
          small = small or s:lower()
          local _, last
          if not endless[name] then _, last = small:find("</" .. name .. "%s*>", at) end
          if last then at = last + 1 else endless[name] = true end
        elseif name == "img" then
          if o.image then put(o.image(attributes(inside, decode), false)) end
        elseif tag then
          local a = attributes(inside, decode)
          local more = ""
          local align = name == "center" and "center" or (a.align or ""):lower()
          if sides[align] then more = more .. ' style="text-align: ' .. align .. '"' end
          if name == "summary" or name == "dt" then more = more .. ' class="name"' end
          if name == "dd" then more = more .. ' class="value"' end
          if name == "ol" and (a.start or ""):match("^%d%d?%d?%d?%d?%d?$") then
            more = more .. ' start="' .. a.start .. '"'
          end
          if name == "a" then
            local href = a.href and (not o.link or o.link(a.href)) and a.href
            -- Without a target it is not a link.
            if href then more = more .. ' href="' .. escape(href) .. '"' else tag = "span" end
            if a.title and href then more = more .. ' title="' .. escape(a.title) .. '"' end
          end
          put("<" .. tag .. more .. ">")
        end
      end
    end
  end
  put(text_of(s:sub(at), decode, escape))
  return table.concat(out)
end
