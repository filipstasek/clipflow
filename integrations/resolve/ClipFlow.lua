--[[
ClipFlow · live link for DaVinci Resolve (free and Studio)

Run from Workspace → Scripts → Edit → ClipFlow. It connects silently in the
background (no window); run it again to disconnect. It also stops by itself
when the ClipFlow app has been closed for 15 minutes. ClipFlow (the desktop
app) then works on your current timeline directly:

  • reads tracks, clips and positions (multicam setup without picking files)
  • renders the timeline audio for silence detection and transcription
  • builds a new, cut timeline from silence cuts
  • builds a new multicam edit from camera decisions
  • adds styled Text+ captions on a new video track

Your original timeline is never modified: cuts and multicam edits are built
as new timelines; captions go on a new track.

Communication is a folder (~/ClipFlow/bridge/live): ClipFlow writes
request.json, this script answers with response-<id>.json and keeps
heartbeat.json fresh. No network, no extra libraries (Lua is built into
Resolve; Python is not needed).
]]

local VERSION = "1"
local SEP = package.config:sub(1, 1)
-- Same folder the app uses: the profile folder on Windows (HOME may point elsewhere there).
local HOME = (SEP == "\\" and os.getenv("USERPROFILE")) or os.getenv("HOME") or os.getenv("USERPROFILE") or "."
local LIVE = table.concat({ HOME, "ClipFlow", "bridge", "live" }, SEP)

-- ------------------------------------------------------------------ JSON

local json = {}

local escapes = { ['"'] = '\\"', ["\\"] = "\\\\", ["\b"] = "\\b", ["\f"] = "\\f", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }

local ARRAY = { __jsontype = "array" }

--- Mark a table as a JSON array, so an empty one encodes as [] not {}.
function json.array(t) return setmetatable(t or {}, ARRAY) end

local function is_array(t)
  if getmetatable(t) == ARRAY then return true end
  local n = 0
  for k in pairs(t) do
    if type(k) ~= "number" then return false end
    n = n + 1
  end
  return n == #t
end

function json.encode(v)
  local t = type(v)
  if v == nil or v == json.null then return "null" end
  if t == "boolean" then return v and "true" or "false" end
  if t == "number" then
    if v ~= v or v == math.huge or v == -math.huge then return "null" end
    if math.floor(v) == v and math.abs(v) < 1e15 then return string.format("%d", v) end
    return string.format("%.6f", v)
  end
  if t == "string" then
    return '"' .. v:gsub('[%c"\\]', function(c) return escapes[c] or string.format("\\u%04x", c:byte()) end) .. '"'
  end
  if t == "table" then
    local out = {}
    if is_array(v) and (next(v) ~= nil or getmetatable(v) == ARRAY) then
      for i = 1, #v do out[#out + 1] = json.encode(v[i]) end
      return "[" .. table.concat(out, ",") .. "]"
    end
    if next(v) == nil then return "{}" end
    for k, val in pairs(v) do out[#out + 1] = json.encode(tostring(k)) .. ":" .. json.encode(val) end
    return "{" .. table.concat(out, ",") .. "}"
  end
  return "null"
end

json.null = setmetatable({}, { __tostring = function() return "null" end })

local function utf8_char(cp)
  if cp < 0x80 then return string.char(cp) end
  if cp < 0x800 then return string.char(0xC0 + math.floor(cp / 0x40), 0x80 + cp % 0x40) end
  return string.char(0xE0 + math.floor(cp / 0x1000), 0x80 + math.floor(cp / 0x40) % 0x40, 0x80 + cp % 0x40)
end

function json.decode(s)
  local i = 1
  local function ws() i = s:find("[^ \t\r\n]", i) or #s + 1 end
  local value
  local function str()
    i = i + 1
    local buf = {}
    while true do
      local c = s:sub(i, i)
      if c == "" then error("unterminated string") end
      if c == '"' then i = i + 1 break end
      if c == "\\" then
        local e = s:sub(i + 1, i + 1)
        local map = { b = "\b", f = "\f", n = "\n", r = "\r", t = "\t", ['"'] = '"', ["\\"] = "\\", ["/"] = "/" }
        if e == "u" then
          local cp = tonumber(s:sub(i + 2, i + 5), 16)
          if cp >= 0xD800 and cp <= 0xDBFF and s:sub(i + 6, i + 7) == "\\u" then
            local lo = tonumber(s:sub(i + 8, i + 11), 16)
            cp = 0x10000 + (cp - 0xD800) * 0x400 + (lo - 0xDC00)
            i = i + 6
            buf[#buf + 1] = string.char(0xF0 + math.floor(cp / 0x40000), 0x80 + math.floor(cp / 0x1000) % 0x40, 0x80 + math.floor(cp / 0x40) % 0x40, 0x80 + cp % 0x40)
          else
            buf[#buf + 1] = utf8_char(cp)
          end
          i = i + 6
        else
          buf[#buf + 1] = map[e] or e
          i = i + 2
        end
      else
        local j = s:find('["\\]', i) or #s + 1
        buf[#buf + 1] = s:sub(i, j - 1)
        i = j
      end
    end
    return table.concat(buf)
  end
  function value()
    ws()
    local c = s:sub(i, i)
    if c == "{" then
      i = i + 1
      local obj = {}
      ws()
      if s:sub(i, i) == "}" then i = i + 1 return obj end
      while true do
        ws()
        local k = str()
        ws()
        i = i + 1 -- colon
        obj[k] = value()
        ws()
        local d = s:sub(i, i)
        i = i + 1
        if d == "}" then return obj end
      end
    elseif c == "[" then
      i = i + 1
      local arr = {}
      ws()
      if s:sub(i, i) == "]" then i = i + 1 return arr end
      while true do
        arr[#arr + 1] = value()
        ws()
        local d = s:sub(i, i)
        i = i + 1
        if d == "]" then return arr end
      end
    elseif c == '"' then
      return str()
    elseif s:sub(i, i + 3) == "true" then i = i + 4 return true
    elseif s:sub(i, i + 4) == "false" then i = i + 5 return false
    elseif s:sub(i, i + 3) == "null" then i = i + 4 return nil
    else
      local num = s:match("^-?%d+%.?%d*[eE]?[-+]?%d*", i)
      if not num or num == "" then error("bad JSON at " .. i) end
      i = i + #num
      return tonumber(num)
    end
  end
  return value()
end

-- ------------------------------------------------------------------ files

local function path(...) return table.concat({ LIVE, ... }, SEP) end

local function read_file(p)
  local f = io.open(p, "rb")
  if not f then return nil end
  local s = f:read("*a")
  f:close()
  return s
end

--- Write via a temporary file so ClipFlow never reads half a file. On
--- Windows rename() cannot replace an existing file, and the target may be
--- open in ClipFlow for a moment, so fall back step by step instead of
--- failing (a failed heartbeat write would look like a disconnect).
local function write_atomic(p, s)
  local tmp = p .. ".tmp"
  local f = io.open(tmp, "wb")
  if f then
    f:write(s)
    f:close()
    if os.rename(tmp, p) then return end
    os.remove(p)
    if os.rename(tmp, p) then return end
    os.remove(tmp)
  end
  f = assert(io.open(p, "wb"))
  f:write(s)
  f:close()
end

--- Create the bridge folder. Checks first: on Windows os.execute flashes a
--- console window.
local function ensure_dir()
  local probe = LIVE .. SEP .. ".probe"
  local f = io.open(probe, "wb")
  if f then
    f:close()
    os.remove(probe)
    return
  end
  if SEP == "\\" then
    os.execute('mkdir "' .. LIVE .. '" 2>nul')
  else
    os.execute('mkdir -p "' .. LIVE .. '"')
  end
end

-- ------------------------------------------------------------------ Resolve access

local resolve = (type(Resolve) == "function" and Resolve()) or (bmd and bmd.scriptapp and bmd.scriptapp("Resolve")) or resolve

local function project()
  local pm = resolve:GetProjectManager()
  local p = pm and pm:GetCurrentProject()
  if not p then error("No project open") end
  return p
end

local function current_timeline()
  local tl = project():GetCurrentTimeline()
  if not tl then error("Open a timeline first") end
  return tl
end

local function fps_of(tl)
  local f = tonumber(tl:GetSetting("timelineFrameRate")) or 25
  -- Resolve reports 23.976 / 29.97 / 59.94 as decimals.
  return f
end

local function frames(seconds, fps) return math.floor(seconds * fps + 0.5) end

-- ------------------------------------------------------------------ actions

-- Assigned below; long actions call it so ClipFlow knows Resolve is still busy.
local keep_alive = function() end

local actions = {}

function actions.ping()
  return { version = VERSION }
end

--- Tracks, clips, file paths and positions of the current timeline.
function actions.timeline_info()
  local tl = current_timeline()
  local fps = fps_of(tl)
  local start = tl:GetStartFrame()
  local out = {
    project = project():GetName(),
    name = tl:GetName(),
    fps = fps,
    start_frame = start,
    end_frame = tl:GetEndFrame(),
    width = tonumber(tl:GetSetting("timelineResolutionWidth")) or 1920,
    height = tonumber(tl:GetSetting("timelineResolutionHeight")) or 1080,
    clips = json.array(),
  }
  for _, kind in ipairs({ "video", "audio" }) do
    for t = 1, tl:GetTrackCount(kind) do
      for _, item in ipairs(tl:GetItemListInTrack(kind, t) or {}) do
        keep_alive()
        local mpi = item:GetMediaPoolItem()
        local file = mpi and mpi:GetClipProperty("File Path") or ""
        if file ~= "" then
          out.clips[#out.clips + 1] = {
            kind = kind,
            track = t,
            name = item:GetName(),
            path = file,
            start_frame = item:GetStart(),
            end_frame = item:GetEnd(),
            left_offset = item:GetLeftOffset(),
          }
        end
      end
    end
  end
  return out
end

-- Rendering is asynchronous: the poll loop checks for completion.
local pending_render = nil

--- Pick an audio-only render format Resolve accepts. Format and codec
--- names differ between Resolve versions and editions, so try every WAV
--- codec Resolve reports (by key and by value), then PCM in a QuickTime
--- container, then the built-in "Audio Only" preset. Returns the expected
--- file extension (or nil when only the preset worked).
local function choose_audio_render(p)
  local tried = {}
  local function try(fmt, codec)
    local key = tostring(fmt) .. "|" .. tostring(codec)
    if tried[key] then return false end
    tried[key] = true
    local ok, res = pcall(function() return p:SetCurrentRenderFormatAndCodec(fmt, codec) end)
    return ok and res == true
  end
  local ok_f, formats = pcall(function() return p:GetRenderFormats() end)
  for _, ext in ipairs({ "wav", "mov" }) do
    local names = { ext }
    if ok_f and type(formats) == "table" then
      for name, e in pairs(formats) do
        if tostring(e):lower() == ext then names[#names + 1] = name end
      end
    end
    for _, fmt in ipairs(names) do
      local ok_c, codecs = pcall(function() return p:GetRenderCodecs(fmt) end)
      if ok_c and type(codecs) == "table" then
        for desc, codec in pairs(codecs) do
          local d = (tostring(desc) .. " " .. tostring(codec)):lower()
          if ext == "wav" or d:find("pcm") then
            if try(fmt, codec) or try(fmt, desc) then return ext end
          end
        end
      end
      for _, codec in ipairs({ "LinearPCM", "lpcm", "Linear PCM", "pcm_s16le" }) do
        if try(fmt, codec) then return ext end
      end
    end
  end
  local ok_p, loaded = pcall(function() return p:LoadRenderPreset("Audio Only") end)
  if ok_p and loaded then return nil end
  error("Resolve accepted no audio-only render format (tried WAV, QuickTime PCM and the Audio Only preset)")
end

local render_count = 0

function actions.render_audio(params)
  local p = project()
  local tl = current_timeline()
  render_count = render_count + 1
  local name = string.format("clipflow_%d_%d", os.time(), render_count)
  ensure_dir()
  local ext = choose_audio_render(p)
  p:SetRenderSettings({
    SelectAllFrames = true,
    ExportVideo = false,
    ExportAudio = true,
    TargetDir = LIVE,
    CustomName = name,
    AudioSampleRate = 48000,
    AudioBitDepth = 16,
  })
  local job = p:AddRenderJob()
  if not job then error("Could not add a render job") end
  if not p:StartRendering({ job }, false) then
    p:DeleteRenderJob(job)
    error("Rendering did not start")
  end
  pending_render = { job = job, base = path(name), ext = ext, timeline = tl:GetName(), id = params._id, fps = fps_of(tl) }
  return nil -- answered later by poll()
end

--- The rendered file: the expected extension first, then any audio container.
local function find_rendered(base, ext)
  local exts = { "wav", "mov", "mp4", "m4a", "mxf", "aac", "mp3" }
  if ext then table.insert(exts, 1, ext) end
  for _, e in ipairs(exts) do
    local f = io.open(base .. "." .. e, "rb")
    if f then
      f:close()
      return base .. "." .. e
    end
  end
  return nil
end

local function check_render()
  if not pending_render then return nil end
  local p = project()
  if p:IsRenderingInProgress() then return nil end
  local r = pending_render
  pending_render = nil
  pcall(function() p:DeleteRenderJob(r.job) end)
  local file = find_rendered(r.base, r.ext)
  if not file then return r.id, nil, "Render finished but no audio file was written to " .. LIVE end
  return r.id, { path = file, timeline = r.timeline, fps = r.fps }, nil
end

--- Media pool item for a timeline item, plus where it starts in the source.
local function source_of(item)
  local mpi = item:GetMediaPoolItem()
  if not mpi then return nil end
  return mpi, item:GetLeftOffset()
end

local function ensure_tracks(tl, kind, n)
  while tl:GetTrackCount(kind) < n do
    if kind == "audio" then tl:AddTrack("audio", "stereo") else tl:AddTrack("video") end
  end
end

--- Append [a, b) of the source timeline (frames relative to its start) for
--- one item to `dst` at record frame `rec`.
local function append_piece(pool, item, kind, track, a, b, rec)
  local mpi, left = source_of(item)
  if not mpi then return false end
  local s = item:GetStart()
  local e = item:GetEnd()
  local lo = math.max(a, s)
  local hi = math.min(b, e)
  if hi <= lo then return false end
  local info = {
    mediaPoolItem = mpi,
    startFrame = left + (lo - s),
    endFrame = left + (hi - s) - 1, -- inclusive
    recordFrame = rec + (lo - a),
    trackIndex = track,
    mediaType = kind == "video" and 1 or 2,
  }
  local res = pool:AppendToTimeline({ info })
  return res ~= nil and #res > 0
end

local function new_timeline(name, src)
  local p = project()
  local pool = p:GetMediaPool()
  local tl = pool:CreateEmptyTimeline(name)
  if not tl then error("Could not create timeline '" .. name .. "' (name already used?)") end
  pcall(function() tl:SetSetting("timelineFrameRate", src:GetSetting("timelineFrameRate")) end)
  p:SetCurrentTimeline(tl)
  return tl, pool
end

--- Silence cuts → a new timeline with only the kept ranges.
--- params.kept = { {start_s, end_s}, ... } relative to the timeline start.
function actions.apply_cuts(params)
  local src = current_timeline()
  local fps = fps_of(src)
  local s0 = src:GetStartFrame()
  local name = params.name or (src:GetName() .. " · ClipFlow cuts")
  local tracks = {}
  for _, kind in ipairs({ "video", "audio" }) do
    tracks[kind] = {}
    for t = 1, src:GetTrackCount(kind) do tracks[kind][t] = src:GetItemListInTrack(kind, t) or {} end
  end
  local dst, pool = new_timeline(name, src)
  ensure_tracks(dst, "video", #tracks.video)
  ensure_tracks(dst, "audio", #tracks.audio)
  local rec = dst:GetStartFrame()
  local pieces, skipped = 0, 0
  for _, range in ipairs(params.kept) do
    local a = s0 + frames(range[1], fps)
    local b = s0 + frames(range[2], fps)
    if b > a then
      for _, kind in ipairs({ "video", "audio" }) do
        for t, items in ipairs(tracks[kind]) do
          for _, item in ipairs(items) do
            if item:GetEnd() > a and item:GetStart() < b then
              if append_piece(pool, item, kind, t, a, b, rec) then pieces = pieces + 1 else skipped = skipped + 1 end
              keep_alive()
            end
          end
        end
      end
      rec = rec + (b - a)
    end
  end
  return { timeline = name, pieces = pieces, skipped = skipped }
end

--- Multicam decisions → a new timeline: chosen camera on V1, all audio kept.
--- params.shots = { {start_s, end_s, track}, ... } (track = source video track)
function actions.build_multicam(params)
  local src = current_timeline()
  local fps = fps_of(src)
  local s0 = src:GetStartFrame()
  local e0 = src:GetEndFrame()
  local name = params.name or (src:GetName() .. " · ClipFlow multicam")
  local video, audio = {}, {}
  for t = 1, src:GetTrackCount("video") do video[t] = src:GetItemListInTrack("video", t) or {} end
  for t = 1, src:GetTrackCount("audio") do audio[t] = src:GetItemListInTrack("audio", t) or {} end
  local dst, pool = new_timeline(name, src)
  ensure_tracks(dst, "audio", #audio)
  local base = dst:GetStartFrame()
  local pieces, missing = 0, 0
  for _, shot in ipairs(params.shots) do
    local a = s0 + frames(shot[1], fps)
    local b = s0 + frames(shot[2], fps)
    local found = false
    for _, item in ipairs(video[shot[3]] or {}) do
      if item:GetEnd() > a and item:GetStart() < b then
        -- Same position as on the source timeline.
        if append_piece(pool, item, "video", 1, a, b, base + (a - s0)) then
          pieces = pieces + 1
          found = true
        end
        keep_alive()
      end
    end
    if not found then missing = missing + 1 end
  end
  for t, items in ipairs(audio) do
    for _, item in ipairs(items) do
      if append_piece(pool, item, "audio", t, s0, e0, base) then pieces = pieces + 1 end
    end
  end
  return { timeline = name, pieces = pieces, shots_without_media = missing }
end

--- A Fusion Title (Text+) in the media pool to use as the caption template.
local function find_title_template(folder)
  for _, clip in ipairs(folder:GetClipList() or {}) do
    local t = clip:GetClipProperty("Type") or ""
    if t:find("Fusion Title") or t:find("Title") then return clip end
  end
  for _, sub in ipairs(folder:GetSubFolderList() or {}) do
    local found = find_title_template(sub)
    if found then return found end
  end
  return nil
end

local function hex_rgb(h)
  h = (h or "#FFFFFF"):gsub("#", "")
  local function c(i) return (tonumber(h:sub(i, i + 1), 16) or 255) / 255 end
  local a = #h >= 8 and c(7) or 1
  return c(1), c(3), c(5), a
end

local function style_text(item, text, style, height)
  local comp = item:GetFusionCompByIndex(1)
  if not comp then return false end
  local tools = comp:GetToolList(false, "TextPlus") or {}
  local tool = tools[1]
  if not tool then return false end
  local function set(k, v) pcall(function() tool:SetInput(k, v) end) end
  set("StyledText", text)
  set("Font", style.font_family)
  set("Style", style.bold and "Bold" or "Regular")
  -- Text+ size is relative to frame height; ClipFlow sizes are pixels at 1080/1920.
  local ref_h = style.aspect == "portrait" and 1920 or 1080
  set("Size", (style.font_size / ref_h) * 1.15 * (ref_h / (height or ref_h)))
  local r, g, b = hex_rgb(style.text_color)
  set("Red1", r) set("Green1", g) set("Blue1", b)
  if (style.outline_width or 0) > 0 and not style.box_color then
    local orr, og, ob = hex_rgb(style.outline_color)
    set("Enabled2", 1)
    set("Red2", orr) set("Green2", og) set("Blue2", ob)
    set("Thickness2", style.outline_width / 100)
  end
  if style.box_color then
    local br, bg, bb, ba = hex_rgb(style.box_color)
    set("Enabled4", 1)
    set("Red4", br) set("Green4", bg) set("Blue4", bb) set("Alpha4", ba)
  end
  local y = 0.5
  if style.position == "bottom" then y = (style.margin_percent or 7) / 100 + 0.04 end
  if style.position == "top" then y = 1 - (style.margin_percent or 7) / 100 - 0.04 end
  set("Center", { 0.5, y })
  return true
end

--- Styled Text+ captions on a new video track of the current timeline.
--- params.captions = { {start_s, end_s, text}, ... }, params.style = CaptionStyle
function actions.add_captions(params)
  local p = project()
  local tl = current_timeline()
  local pool = p:GetMediaPool()
  local tpl = find_title_template(pool:GetRootFolder())
  if not tpl then
    error("Drag a Text+ title from Effects › Titles into the Media Pool once, then try again")
  end
  local fps = fps_of(tl)
  local s0 = tl:GetStartFrame()
  tl:AddTrack("video")
  local track = tl:GetTrackCount("video")
  local height = tonumber(tl:GetSetting("timelineResolutionHeight")) or 1080
  local added, styled = 0, 0
  for _, cap in ipairs(params.captions) do
    local a = frames(cap[1], fps)
    local b = math.max(a + 1, frames(cap[2], fps))
    local res = pool:AppendToTimeline({ {
      mediaPoolItem = tpl,
      startFrame = 0,
      endFrame = b - a - 1,
      recordFrame = s0 + a,
      trackIndex = track,
      mediaType = 1,
    } })
    local item = res and res[1]
    keep_alive()
    if item then
      added = added + 1
      -- ClipFlow sends the final text (uppercasing done there: Lua's upper() breaks diacritics).
      if style_text(item, cap[3], params.style, height) then styled = styled + 1 end
    end
  end
  return { track = track, added = added, styled = styled }
end

-- ------------------------------------------------------------------ loop

local last_status = "Waiting for ClipFlow…"

-- Project/timeline names for the heartbeat. Asking Resolve is slow while
-- Resolve is in the background (Windows throttles it), so ask at most every
-- few seconds and never from inside an action; the heartbeat itself only
-- writes a file and keeps ClipFlow connected however slow Resolve is.
local names = { project = json.null, timeline = json.null }
local names_at = -100
local in_action = false

local function refresh_names()
  local now = os.time()
  if in_action or now - names_at < 3 then return end
  names_at = now
  local ok, info = pcall(function()
    local tl = project():GetCurrentTimeline()
    return { project = project():GetName(), timeline = tl and tl:GetName() or json.null }
  end)
  if ok and info then names = info else names = { project = json.null, timeline = json.null } end
end

local function heartbeat()
  write_atomic(path("heartbeat.json"), json.encode({
    time = os.time(),
    version = VERSION,
    busy = in_action or pending_render ~= nil,
    project = names.project,
    timeline = names.timeline,
  }))
end

-- Refresh the heartbeat at most once a second from inside long actions.
local last_beat = 0
keep_alive = function()
  local now = os.time()
  if now ~= last_beat then
    last_beat = now
    pcall(heartbeat)
  end
end

--- "…/ClipFlow.lua:277: message" → "message"
local function clean_error(e)
  return (tostring(e):gsub("^.-:%d+: ", ""))
end

local function respond(id, result, err)
  local body = { id = id, ok = err == nil, result = result, error = err }
  write_atomic(path("response-" .. tostring(id) .. ".json"), json.encode(body))
end

--- One poll step; returns a short status line for the window.
local function poll()
  pcall(refresh_names)
  pcall(heartbeat)
  local rid, rres, rerr = check_render()
  if rid then
    respond(rid, rres, rerr)
    last_status = rerr and ("Render failed: " .. rerr) or "Timeline audio rendered"
  end
  local raw = read_file(path("request.json"))
  if not raw then return last_status end
  os.remove(path("request.json"))
  local ok, req = pcall(json.decode, raw)
  if not ok or type(req) ~= "table" or not req.id then return "Ignored a malformed request" end
  local fn = actions[req.action]
  if not fn then
    respond(req.id, nil, "Unknown action " .. tostring(req.action))
    return last_status
  end
  local params = req.params or {}
  params._id = req.id
  in_action = true
  pcall(heartbeat)
  local ok2, result = pcall(fn, params)
  in_action = false
  names_at = -100 -- the action may have opened another timeline
  if not ok2 then
    respond(req.id, nil, clean_error(result))
    last_status = "Error: " .. clean_error(result)
  elseif result ~= nil then
    respond(req.id, result, nil)
    last_status = "Done: " .. req.action
  else
    last_status = "Working: " .. req.action
  end
  return last_status
end

-- ------------------------------------------------------------------ lifecycle

-- Set to true to show a small status window instead of running silently.
local SHOW_WINDOW = false
-- Quit when the ClipFlow app has not been seen for this long.
local APP_GONE_S = 15 * 60
local started_at = os.time()

local function read_json(p)
  local raw = read_file(p)
  if not raw then return nil end
  local ok, v = pcall(json.decode, raw)
  return ok and v or nil
end

--- Another ClipFlow script is already connected (fresh heartbeat).
local function already_running()
  local hb = read_json(path("heartbeat.json"))
  return hb ~= nil and type(hb.time) == "number" and os.time() - hb.time <= 3
end

--- ClipFlow (or a second run of this script) asked us to stop.
local function stop_requested()
  if read_file(path("stop.flag")) then
    os.remove(path("stop.flag"))
    return true
  end
  return false
end

--- The ClipFlow app writes app.json every few seconds while it is open.
local function app_gone(now)
  local app = read_json(path("app.json"))
  local seen = math.max(started_at, (app and tonumber(app.time)) or 0)
  return (now or os.time()) - seen > APP_GONE_S
end

-- Exposed for tests (run outside Resolve with a mock).
ClipFlowBridge = {
  json = json, actions = actions, poll = poll, LIVE = LIVE,
  set_resolve = function(r) resolve = r end,
  already_running = already_running, stop_requested = stop_requested, app_gone = app_gone,
}

if CLIPFLOW_TEST then return ClipFlowBridge end

ensure_dir()

-- Running the script again while connected disconnects (toggle).
if already_running() then
  write_atomic(path("stop.flag"), "stop")
  print("[ClipFlow] Disconnected from ClipFlow.")
  return
end
os.remove(path("stop.flag"))

local ui = fu.UIManager
local disp = bmd.UIDispatcher(ui)
local win = disp:AddWindow({
  ID = "ClipFlowWin",
  WindowTitle = "ClipFlow",
  Geometry = { 120, 120, 340, 110 },
  ui:VGroup({
    ui:Label({ ID = "Status", Text = last_status, WordWrap = true }),
    ui:Button({ ID = "Close", Text = "Disconnect" }),
  }),
})
local items = win:GetItems()
local timer = ui:Timer({ ID = "Poll", Interval = 400 })

local function tick()
  if stop_requested() or app_gone() then
    disp:ExitLoop()
    return
  end
  local ok, status = pcall(poll)
  if SHOW_WINDOW then items.Status.Text = ok and status or ("Error: " .. tostring(status)) end
end

disp.On.Timeout = function(ev) tick() end
function win.On.Poll.Timeout(ev) tick() end
function win.On.Close.Clicked(ev) disp:ExitLoop() end
function win.On.ClipFlowWin.Close(ev) disp:ExitLoop() end

print("[ClipFlow] Connected. Runs in the background; run ClipFlow again to disconnect.")
timer:Start()
if SHOW_WINDOW then win:Show() end
disp:RunLoop()
timer:Stop()
win:Hide()
os.remove(path("heartbeat.json"))
print("[ClipFlow] Disconnected.")
