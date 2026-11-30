// ClipFlow — Premiere Pro side (ExtendScript). Called by bridge.js through
// evalScript; every entry point returns a JSON string. ClipFlow does the
// heavy work (audio mix, cut and multicam sequences as FCP7 XML, SRT), so
// this file only reads the sequence and imports finished files.

var ClipFlow = (function () {
  var TICKS = 254016000000; // Premiere ticks per second
  var VERSION = "0.1.0";

  function str(s) {
    var o = '"';
    s = String(s);
    for (var i = 0; i < s.length; i++) {
      var c = s.charAt(i), n = s.charCodeAt(i);
      if (c === '"') o += '\\"';
      else if (c === "\\") o += "\\\\";
      else if (c === "\n") o += "\\n";
      else if (c === "\r") o += "\\r";
      else if (c === "\t") o += "\\t";
      else if (n < 32) o += "\\u" + ("000" + n.toString(16)).slice(-4);
      else o += c;
    }
    return o + '"';
  }

  function enc(v) {
    if (v === null || v === undefined) return "null";
    var t = typeof v;
    if (t === "number") return isFinite(v) ? String(v) : "null";
    if (t === "boolean") return v ? "true" : "false";
    if (t === "string") return str(v);
    if (Object.prototype.toString.call(v) === "[object Array]") {
      var a = [];
      for (var i = 0; i < v.length; i++) a.push(enc(v[i]));
      return "[" + a.join(",") + "]";
    }
    var parts = [];
    for (var k in v) if (v.hasOwnProperty(k)) parts.push(str(k) + ":" + enc(v[k]));
    return "{" + parts.join(",") + "}";
  }

  function project() {
    if (!app.project) throw new Error("No project open");
    return app.project;
  }

  function sequence() {
    var s = project().activeSequence;
    if (!s) throw new Error("Open a sequence first");
    return s;
  }

  function seconds(t) {
    if (t === undefined || t === null) return 0;
    if (t.ticks !== undefined) return Number(t.ticks) / TICKS;
    return Number(t.seconds) || 0;
  }

  function fps(s) {
    var tb = Number(s.timebase);
    return tb > 0 ? TICKS / tb : 25;
  }

  function samePath(a, b) {
    return String(a).replace(/\\/g, "/").toLowerCase() === String(b).replace(/\\/g, "/").toLowerCase();
  }

  function sequenceIds() {
    var ids = {}, list = project().sequences;
    for (var i = 0; i < list.numSequences; i++) ids[list[i].sequenceID] = true;
    return ids;
  }

  function newSequence(before) {
    var list = project().sequences;
    for (var i = list.numSequences - 1; i >= 0; i--) if (!before[list[i].sequenceID]) return list[i];
    return null;
  }

  /** Last project item (anywhere in the bins) whose file is `path`. */
  function findItem(path) {
    var found = null;
    function walk(item) {
      if (!item) return;
      if (item.children && item.children.numItems !== undefined) {
        for (var i = 0; i < item.children.numItems; i++) walk(item.children[i]);
      }
      if (item.getMediaPath && samePath(item.getMediaPath(), path)) found = item;
    }
    walk(project().rootItem);
    return found;
  }

  function importFile(path) {
    var p = project();
    if (!p.importFiles([path], true, p.getInsertionBin ? p.getInsertionBin() : p.rootItem, false)) {
      throw new Error("Premiere could not import " + path);
    }
  }

  var actions = {};

  actions.ping = function () {
    return { version: VERSION };
  };

  /** Tracks, clips, file paths and positions of the active sequence (frames). */
  actions.timeline_info = function () {
    var s = sequence(), f = fps(s);
    var frames = function (t) { return Math.round(seconds(t) * f); };
    var out = {
      project: project().name,
      name: s.name,
      fps: f,
      start_frame: 0,
      end_frame: Math.round((Number(s.end) / TICKS) * f),
      width: Number(s.frameSizeHorizontal) || 1920,
      height: Number(s.frameSizeVertical) || 1080,
      clips: []
    };
    var kinds = [["video", s.videoTracks], ["audio", s.audioTracks]];
    for (var k = 0; k < kinds.length; k++) {
      var tracks = kinds[k][1];
      for (var t = 0; t < tracks.numTracks; t++) {
        var items = tracks[t].clips;
        for (var c = 0; c < items.numItems; c++) {
          var it = items[c], pi = it.projectItem;
          var path = pi && pi.getMediaPath ? pi.getMediaPath() : "";
          if (!path) continue;
          out.clips.push({
            kind: kinds[k][0],
            track: t + 1,
            name: it.name,
            path: path,
            start_frame: frames(it.start),
            end_frame: frames(it.end),
            left_offset: frames(it.inPoint)
          });
        }
      }
    }
    return out;
  };

  /** Import an FCP7 XML sequence made by ClipFlow and open it. */
  actions.import_sequence = function (params) {
    var before = sequenceIds();
    importFile(params.path);
    var s = newSequence(before);
    if (!s) throw new Error("The imported file contained no sequence");
    if (params.name) s.name = params.name;
    project().openSequence(s.sequenceID);
    return { timeline: s.name, pieces: params.pieces || 0 };
  };

  /** Add an SRT file as a caption track of the active sequence. */
  actions.add_captions = function (params) {
    var s = sequence();
    if (typeof s.createCaptionTrack !== "function") {
      throw new Error("Captions need Premiere Pro 2021 (15.0) or newer");
    }
    importFile(params.path);
    var item = findItem(params.path);
    if (!item) throw new Error("Premiere imported the captions but they are not in the project");
    var format = typeof Sequence !== "undefined" && Sequence.CAPTION_FORMAT_SUBTITLE !== undefined ? Sequence.CAPTION_FORMAT_SUBTITLE : undefined;
    var ok = format === undefined ? s.createCaptionTrack(item, 0) : s.createCaptionTrack(item, 0, format);
    if (ok === false) throw new Error("Premiere did not create the caption track");
    return { added: params.count || 0, styled: 0, track: 0 };
  };

  return {
    /** Project and sequence names for the heartbeat. */
    status: function () {
      var p = app.project, s = p && p.activeSequence;
      return enc({ project: p ? p.name : null, timeline: s ? s.name : null, version: VERSION });
    },
    run: function (action, params) {
      try {
        var fn = actions[action];
        if (!fn) throw new Error("Unknown action " + action);
        return enc({ ok: true, result: fn(params || {}) });
      } catch (e) {
        return enc({ ok: false, error: String(e && e.message ? e.message : e) });
      }
    },
    _enc: enc
  };
})();
