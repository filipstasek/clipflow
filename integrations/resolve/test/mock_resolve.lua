-- Minimal stand-in for the DaVinci Resolve scripting API, enough to run
-- ClipFlow.lua's actions outside Resolve. Records what the script does.
local M = { log = {} }

local function Item(t)
  t.props = t.props or {}
  return setmetatable(t, { __index = {
    GetStart = function(self) return self.start end,
    GetEnd = function(self) return self.start + self.dur end,
    GetDuration = function(self) return self.dur end,
    GetLeftOffset = function(self) return self.left or 0 end,
    GetName = function(self) return self.name end,
    GetMediaPoolItem = function(self) return self.mpi end,
    GetFusionCompByIndex = function(self, i)
      if not self.mpi or not self.mpi.title then return nil end
      self.inputs = self.inputs or {}
      local inputs = self.inputs
      local tool = { SetInput = function(_, k, v) inputs[k] = v end }
      return { GetToolList = function(_, sel, id) return { tool } end }
    end,
  } })
end

local function MPI(path, opts)
  opts = opts or {}
  return setmetatable({ path = path, title = opts.title, type = opts.type or "Video" }, { __index = {
    GetClipProperty = function(self, k)
      if k == "File Path" then return self.title and "" or self.path end
      if k == "Type" then return self.type end
      return ""
    end,
  } })
end

local function Timeline(name, start, fps)
  local tl = { name = name, start = start or 86400, fps = fps or 25, tracks = { video = { {} }, audio = { {} } } }
  return setmetatable(tl, { __index = {
    GetName = function(self) return self.name end,
    GetStartFrame = function(self) return self.start end,
    GetEndFrame = function(self)
      local e = self.start
      for _, kind in pairs(self.tracks) do for _, tr in ipairs(kind) do for _, it in ipairs(tr) do e = math.max(e, it:GetEnd()) end end end
      return e
    end,
    GetSetting = function(self, k)
      if k == "timelineFrameRate" then return tostring(self.fps) end
      if k == "timelineResolutionWidth" then return "1920" end
      if k == "timelineResolutionHeight" then return "1080" end
    end,
    SetSetting = function() return true end,
    GetTrackCount = function(self, kind) return #self.tracks[kind] end,
    GetItemListInTrack = function(self, kind, i) return self.tracks[kind][i] end,
    AddTrack = function(self, kind) table.insert(self.tracks[kind], {}) return true end,
  } })
end

function M.build()
  local wide = MPI("/media/wide.mp4")
  local anna = MPI("/media/anna.mp4")
  local mic = MPI("/media/zoom.wav")
  local src = Timeline("Podcast E42", 86400, 25)
  src.tracks.video = {
    { Item({ name = "wide.mp4", start = 86400, dur = 1500, left = 50, mpi = wide }) },
    { Item({ name = "anna.mp4", start = 86400, dur = 1500, left = 125, mpi = anna }) },
  }
  src.tracks.audio = {
    { Item({ name = "zoom.wav", start = 86400 + 13, dur = 1487, left = 0, mpi = mic }) },
  }
  local template = MPI("", { title = true, type = "Fusion Title" })
  local project
  local timelines = { src }
  local pool = {
    GetRootFolder = function()
      return {
        GetClipList = function() return { wide, anna, mic } end,
        GetSubFolderList = function()
          return { { GetClipList = function() return { template } end, GetSubFolderList = function() return {} end } }
        end,
      }
    end,
    CreateEmptyTimeline = function(_, name)
      local tl = Timeline(name, 86400, 25)
      table.insert(timelines, tl)
      return tl
    end,
    AppendToTimeline = function(_, infos)
      local out = {}
      for _, info in ipairs(infos) do
        local tl = project.current
        local kind = info.mediaType == 2 and "audio" or "video"
        assert(info.trackIndex <= #tl.tracks[kind], "track " .. info.trackIndex .. " missing")
        assert(info.endFrame >= info.startFrame, "empty piece")
        local it = Item({ name = "piece", start = info.recordFrame, dur = info.endFrame - info.startFrame + 1, left = info.startFrame, mpi = info.mediaPoolItem })
        table.insert(tl.tracks[kind][info.trackIndex], it)
        table.insert(M.log, { kind = kind, track = info.trackIndex, rec = info.recordFrame, src = info.startFrame, len = it.dur, path = info.mediaPoolItem.path })
        out[#out + 1] = it
      end
      return out
    end,
  }
  project = {
    current = src,
    rendering = 0,
    GetName = function() return "Demo project" end,
    GetCurrentTimeline = function(self) return self.current end,
    SetCurrentTimeline = function(self, tl) self.current = tl return true end,
    GetMediaPool = function() return pool end,
    GetRenderFormats = function() return { Wave = "wav", QuickTime = "mov" } end,
    GetRenderCodecs = function() return { ["Linear PCM"] = "LinearPCM" } end,
    -- refuse_wav simulates a Resolve that rejects every format/codec pair.
    SetCurrentRenderFormatAndCodec = function(self) return not self.refuse_wav end,
    LoadRenderPreset = function(self, name) self.preset = name return name == "Audio Only" end,
    SetRenderSettings = function(self, s) self.render = s return true end,
    AddRenderJob = function() return "job1" end,
    StartRendering = function(self) self.rendering = 2 return true end,
    IsRenderingInProgress = function(self)
      self.rendering = self.rendering - 1
      if self.rendering <= 0 then
        local ext = self.preset == "Audio Only" and ".mov" or ".wav"
        local f = io.open(self.render.TargetDir .. "/" .. self.render.CustomName .. ext, "wb")
        f:write("RIFF") f:close()
        return false
      end
      return true
    end,
    DeleteRenderJob = function() return true end,
  }
  M.project = project
  M.source = src
  return { GetProjectManager = function() return { GetCurrentProject = function() return project end } end }
end

return M
