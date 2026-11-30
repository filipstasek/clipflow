-- luajit test/run.lua   (from integrations/resolve, with HOME set to a temp dir)
package.path = "./test/?.lua;" .. package.path
CLIPFLOW_TEST = true
local mock = require("mock_resolve")
local resolve = mock.build()
Resolve = function() return resolve end
local B = dofile("ClipFlow.lua")
local A, json = B.actions, B.json
local pass, fail = 0, 0
local function check(name, cond, msg)
  if cond then pass = pass + 1 else fail = fail + 1 print("FAIL " .. name .. ": " .. tostring(msg)) end
end

-- JSON round trip with Slovak text and an empty array
local s = json.encode({ text = "Dobrý deň, \"ľúbim\" ťa\n", list = json.array(), n = 2.5, ok = true })
local back = json.decode(s)
check("json text", back.text == "Dobrý deň, \"ľúbim\" ťa\n", s)
check("json empty array", s:find('"list":%[%]') ~= nil, s)
check("json number", back.n == 2.5, back.n)
check("json \\u escape", json.decode('"\\u013e\\u00fa"') == "ľú", json.decode('"\\u013e\\u00fa"'))

-- timeline_info
local info = A.timeline_info()
check("info clips", #info.clips == 3, #info.clips)
check("info fps", info.fps == 25, info.fps)
check("info start", info.start_frame == 86400, info.start_frame)
check("info path", info.clips[1].path == "/media/wide.mp4", info.clips[1].path)
check("info audio track", info.clips[3].kind == "audio" and info.clips[3].track == 1, json.encode(info.clips[3]))

-- apply_cuts: keep 0–10 s and 20–30 s
mock.log = {}
local r = A.apply_cuts({ kept = { { 0, 10 }, { 20, 30 } }, name = "Cut" })
check("cuts timeline", mock.project.current.name == "Cut", mock.project.current.name)
check("cuts pieces", r.pieces == 6, json.encode(r))
local v1 = {}
for _, e in ipairs(mock.log) do if e.kind == "video" and e.track == 1 then v1[#v1 + 1] = e end end
check("cut 1 src", v1[1].src == 50 and v1[1].rec == 86400 and v1[1].len == 250, json.encode(v1[1]))
check("cut 2 src", v1[2].src == 50 + 500 and v1[2].rec == 86400 + 250 and v1[2].len == 250, json.encode(v1[2]))
local a1 = {}
for _, e in ipairs(mock.log) do if e.kind == "audio" then a1[#a1 + 1] = e end end
check("cut audio starts late", a1[1].rec == 86400 + 13 and a1[1].src == 0 and a1[1].len == 237, json.encode(a1[1]))

-- build_multicam: V1 for 0–20 s, V2 for 20–60 s
mock.project.current = mock.source
mock.log = {}
r = A.build_multicam({ shots = { { 0, 20, 1 }, { 20, 60, 2 } }, name = "MC" })
check("mc pieces", r.pieces == 3 and r.shots_without_media == 0, json.encode(r))
check("mc shot 2", mock.log[2].path == "/media/anna.mp4" and mock.log[2].rec == 86400 + 500 and mock.log[2].src == 125 + 500, json.encode(mock.log[2]))
check("mc audio whole", mock.log[3].kind == "audio" and mock.log[3].len == 1487 and mock.log[3].rec == 86413, json.encode(mock.log[3]))

-- add_captions
mock.project.current = mock.source
mock.log = {}
r = A.add_captions({ captions = { { 1.0, 2.5, "DOBRÝ DEŇ" }, { 2.5, 3.0, "vitajte" } }, style = { font_family = "Montserrat", font_size = 86, bold = true, uppercase = true, text_color = "#FFFFFF", outline_color = "#000000", outline_width = 6, position = "middle", aspect = "portrait" } })
check("captions added", r.added == 2 and r.styled == 2, json.encode(r))
check("captions track", r.track == 3, r.track)
local cap = mock.source.tracks.video[3][1]
check("caption timing", cap.start == 86425 and cap.dur == 38, cap.start .. "/" .. cap.dur)
check("caption text", cap.inputs.StyledText == "DOBRÝ DEŇ", cap.inputs.StyledText)
check("caption font", cap.inputs.Font == "Montserrat", cap.inputs.Font)

-- poll(): request → response via the bridge folder, incl. async render
local function write(p, s) local f = assert(io.open(p, "wb")) f:write(s) f:close() end
local function read(p) local f = io.open(p, "rb") if not f then return nil end local s = f:read("*a") f:close() return s end
os.execute('mkdir -p "' .. B.LIVE .. '"')
mock.project.current = mock.source
write(B.LIVE .. "/request.json", json.encode({ id = 7, action = "ping" }))
B.poll()
local resp = json.decode(read(B.LIVE .. "/response-7.json"))
check("poll ping", resp.ok == true and resp.result.version == "1", read(B.LIVE .. "/response-7.json"))
check("heartbeat", json.decode(read(B.LIVE .. "/heartbeat.json")).timeline == "Podcast E42", read(B.LIVE .. "/heartbeat.json"))
write(B.LIVE .. "/request.json", json.encode({ id = 8, action = "render_audio" }))
B.poll()
check("render pending", read(B.LIVE .. "/response-8.json") == nil, "answered too early")
B.poll() B.poll()
resp = json.decode(read(B.LIVE .. "/response-8.json") or "{}")
check("render done", resp.ok == true and resp.result.path:find("clipflow_") ~= nil, json.encode(resp))
-- a Resolve that refuses WAV: falls back to the Audio Only preset (.mov)
mock.project.refuse_wav = true
write(B.LIVE .. "/request.json", json.encode({ id = 10, action = "render_audio" }))
B.poll() B.poll() B.poll()
resp = json.decode(read(B.LIVE .. "/response-10.json") or "{}")
check("render fallback", resp.ok == true and resp.result.path:find("%.mov$") ~= nil, json.encode(resp))
mock.project.refuse_wav = false
mock.project.preset = nil

write(B.LIVE .. "/request.json", json.encode({ id = 9, action = "nope" }))
B.poll()
resp = json.decode(read(B.LIVE .. "/response-9.json"))
check("unknown action", resp.ok == false, json.encode(resp))

-- lifecycle: toggle, stop flag, app gone
check("already running", B.already_running() == true, "fresh heartbeat should count as running")
write(B.LIVE .. "/stop.flag", "stop")
check("stop flag", B.stop_requested() == true and B.stop_requested() == false, "flag should be consumed once")
write(B.LIVE .. "/app.json", json.encode({ time = os.time() }))
check("app present", B.app_gone() == false, "app just seen")
check("app gone", B.app_gone(os.time() + 3600) == true, "app gone after an hour")

-- Windows: rename() refuses to replace an existing file; heartbeats and
-- responses must still be written.
local real_rename = os.rename
os.rename = function(from, to)
  local f = io.open(to, "rb")
  if f then f:close() return nil, "File exists" end
  return real_rename(from, to)
end
write(B.LIVE .. "/heartbeat.json", "{}")
write(B.LIVE .. "/request.json", json.encode({ id = 21, action = "ping" }))
B.poll()
os.rename = real_rename
check("windows heartbeat", (json.decode(read(B.LIVE .. "/heartbeat.json") or "{}").time or 0) > 0, read(B.LIVE .. "/heartbeat.json"))
check("windows response", read(B.LIVE .. "/response-21.json") ~= nil, "no response written")
check("windows no tmp left", read(B.LIVE .. "/heartbeat.json.tmp") == nil, "temp file left behind")

print(string.format("%d passed, %d failed", pass, fail))
os.exit(fail == 0 and 0 or 1)
