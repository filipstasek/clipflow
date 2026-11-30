// ClipFlow — Premiere Pro bridge (runs in the extension's hidden page, with
// Node.js enabled). Same file protocol as the Resolve script:
// ~/ClipFlow/bridge/premiere/{request.json, response-<id>.json,
// heartbeat.json, app.json, stop.flag, start.flag}.

(function () {
  var fs = require("fs");
  var path = require("path");
  var os = require("os");

  var DIR = path.join(os.homedir(), "ClipFlow", "bridge", "premiere");
  var APP_GONE_S = 15 * 60;

  function createBridge(opts) {
    var evalScript = opts.evalScript;
    var dir = opts.dir || DIR;
    var owner = opts.owner || "bridge";
    var now = opts.now || function () { return Date.now() / 1000; };
    var onStatus = opts.onStatus || function () {};
    var info = { project: null, timeline: null, version: null };
    var busy = false;
    var stopped = false;
    var lastInfo = 0;
    var timer = null;

    function file(name) { return path.join(dir, name); }

    // Temporary file + rename; if Windows refuses the rename (ClipFlow has
    // the file open for a moment), write in place rather than fail.
    function writeAtomic(name, body) {
      try {
        fs.writeFileSync(file(name) + ".tmp", body);
        fs.renameSync(file(name) + ".tmp", file(name));
      } catch (e) {
        try { fs.unlinkSync(file(name) + ".tmp"); } catch (e2) { /* not there */ }
        fs.writeFileSync(file(name), body);
      }
    }

    function readJson(name) {
      try { return JSON.parse(fs.readFileSync(file(name), "utf8")); } catch (e) { return null; }
    }

    function exists(name) {
      try { fs.statSync(file(name)); return true; } catch (e) { return false; }
    }

    function remove(name) {
      try { fs.unlinkSync(file(name)); } catch (e) { /* already gone */ }
    }

    function heartbeat() {
      writeAtomic("heartbeat.json", JSON.stringify({
        time: Math.floor(now()), project: info.project, timeline: info.timeline,
        version: info.version, busy: busy, owner: owner
      }));
    }

    // The hidden bridge always wins; the panel only steps in when it is missing.
    function yieldsTo() {
      var hb = readJson("heartbeat.json");
      return !!(hb && hb.owner && hb.owner !== owner && owner !== "bridge" && now() - hb.time <= 3);
    }

    function appSeen() {
      var a = readJson("app.json");
      return !!(a && now() - Number(a.time) <= APP_GONE_S);
    }

    // Text inside evalScript must be valid ExtendScript: JSON is, except two separators.
    var LS = new RegExp(String.fromCharCode(0x2028), "g"), PS = new RegExp(String.fromCharCode(0x2029), "g");
    function literal(v) {
      return JSON.stringify(v).replace(LS, "\\u2028").replace(PS, "\\u2029");
    }

    function refreshInfo() {
      if (busy || now() - lastInfo < 2) return;
      lastInfo = now();
      evalScript("ClipFlow.status()", function (r) {
        try {
          var v = JSON.parse(r);
          info.project = v.project; info.timeline = v.timeline; info.version = v.version;
        } catch (e) { /* host script not loaded yet */ }
      });
    }

    function handleRequest() {
      if (busy) return;
      var raw;
      try { raw = fs.readFileSync(file("request.json"), "utf8"); } catch (e) { return; }
      remove("request.json");
      var req;
      try { req = JSON.parse(raw); } catch (e) { return; }
      if (!req || req.id === undefined || req.id === null) return;
      busy = true;
      heartbeat();
      onStatus("Working: " + req.action);
      var script = "ClipFlow.run(" + literal(String(req.action)) + ", " + literal(req.params || {}) + ")";
      evalScript(script, function (r) {
        busy = false;
        var body;
        try { body = JSON.parse(r); } catch (e) {
          body = { ok: false, error: "Premiere could not run the ClipFlow script (" + String(r) + ")" };
        }
        body.id = req.id;
        writeAtomic("response-" + req.id + ".json", JSON.stringify(body));
        onStatus(body.ok ? "Done: " + req.action : "Error: " + body.error);
        heartbeat();
      });
    }

    function tick() {
      try {
        fs.mkdirSync(dir, { recursive: true });
        if (exists("stop.flag")) {
          remove("stop.flag");
          stopped = true;
          remove("heartbeat.json");
          onStatus("Disconnected");
        }
        if (stopped && exists("start.flag")) {
          remove("start.flag");
          stopped = false;
        }
        if (!stopped && !yieldsTo()) {
          refreshInfo();
          heartbeat();
          handleRequest();
          if (!busy) onStatus(appSeen() ? "Connected to ClipFlow" : "Waiting for the ClipFlow app");
        }
      } catch (e) {
        onStatus("Error: " + (e && e.message ? e.message : e));
      }
      return appSeen() && !stopped ? 500 : 2000;
    }

    function loop() {
      var next = tick();
      timer = setTimeout(loop, next);
    }

    return {
      tick: tick,
      start: function () { if (!timer) loop(); },
      stop: function () { if (timer) clearTimeout(timer); timer = null; },
      dir: dir
    };
  }

  var api = { createBridge: createBridge, DIR: DIR };
  if (typeof window !== "undefined") window.ClipFlowBridge = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})();
