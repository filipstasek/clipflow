// node integrations/premiere/test/run.js — host.jsx against a Premiere mock,
// bridge.js against a temporary folder.
const assert = require("assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const vm = require("vm");

let passed = 0, failed = 0;
function test(name, fn) {
  try { fn(); passed++; } catch (e) { failed++; console.log("FAIL " + name + "\n  " + (e.stack || e)); }
}

const TICKS = 254016000000;
const time = (s) => ({ seconds: s, ticks: String(Math.round(s * TICKS)) });
const coll = (arr, key) => Object.assign([...arr], { [key]: arr.length });

function mockPremiere() {
  const items = [];
  const item = (p) => ({ name: path.basename(p), getMediaPath: () => p, children: undefined });
  const clip = (p, start, end, inp) => ({ name: path.basename(p), start: time(start), end: time(end), inPoint: time(inp), projectItem: item(p) });
  const seq = {
    name: "E42", sequenceID: "s1", timebase: String(TICKS / 25), end: String(60 * TICKS),
    frameSizeHorizontal: 1920, frameSizeVertical: 1080,
    videoTracks: coll([{ clips: coll([clip("/m/wide.mp4", 0, 60, 2)], "numItems") }, { clips: coll([clip("/m/anna.mp4", 0, 60, 5)], "numItems") }], "numTracks"),
    audioTracks: coll([{ clips: coll([clip("/m/zoom.wav", 0.52, 60, 0)], "numItems") }], "numTracks"),
    captions: [],
    createCaptionTrack(it, at, fmt) { this.captions.push([it.getMediaPath(), at, fmt]); return true; },
  };
  const sequences = [seq];
  const project = {
    name: "Podcast", activeSequence: seq, opened: null,
    get sequences() { return coll(sequences, "numSequences"); },
    rootItem: { children: coll(items, "numItems") },
    getInsertionBin() { return this.rootItem; },
    importFiles(paths) {
      for (const p of paths) {
        if (p.endsWith(".xml")) sequences.push({ name: "imported", sequenceID: "s" + (sequences.length + 1) });
        else items.push(item(p));
      }
      project.rootItem = { children: coll(items, "numItems") };
      return true;
    },
    openSequence(id) { this.opened = id; },
  };
  return { app: { project }, Sequence: { CAPTION_FORMAT_SUBTITLE: 5 }, seq, sequences };
}

function loadHost(ctx) {
  vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(path.join(__dirname, "..", "host.jsx"), "utf8"), ctx);
  return ctx.ClipFlow;
}

test("timeline_info has the Resolve shape in frames", () => {
  const ctx = mockPremiere();
  const r = JSON.parse(loadHost(ctx).run("timeline_info", {}));
  assert.ok(r.ok, r.error);
  assert.strictEqual(r.result.fps, 25);
  assert.strictEqual(r.result.end_frame, 1500);
  assert.strictEqual(r.result.clips.length, 3);
  const zoom = r.result.clips[2];
  assert.deepStrictEqual([zoom.kind, zoom.track, zoom.start_frame, zoom.left_offset], ["audio", 1, 13, 0]);
  assert.strictEqual(r.result.clips[1].left_offset, 125);
});

test("import_sequence opens and names the new sequence", () => {
  const ctx = mockPremiere();
  const r = JSON.parse(loadHost(ctx).run("import_sequence", { path: "/tmp/cut.xml", name: "E42 cut", pieces: 7 }));
  assert.ok(r.ok, r.error);
  assert.deepStrictEqual(r.result, { timeline: "E42 cut", pieces: 7 });
  assert.strictEqual(ctx.app.project.opened, "s2");
});

test("add_captions makes a subtitle caption track from the SRT", () => {
  const ctx = mockPremiere();
  const r = JSON.parse(loadHost(ctx).run("add_captions", { path: "/tmp/c.srt", count: 12 }));
  assert.ok(r.ok, r.error);
  assert.deepStrictEqual(ctx.seq.captions, [["/tmp/c.srt", 0, 5]]);
});

test("errors come back as JSON, not exceptions", () => {
  const ctx = mockPremiere();
  ctx.app.project.activeSequence = null;
  const r = JSON.parse(loadHost(ctx).run("timeline_info", {}));
  assert.deepStrictEqual(r, { ok: false, error: "Open a sequence first" });
  assert.strictEqual(JSON.parse(loadHost(mockPremiere()).run("nope")).error, "Unknown action nope");
});

test("encoder escapes quotes, newlines and diacritics safely", () => {
  const host = loadHost(mockPremiere());
  const v = { a: 'Š"\n\\', b: [1, true, null], c: 1.5 };
  assert.deepStrictEqual(JSON.parse(host._enc(JSON.parse(JSON.stringify(v)))), v);
});

// ---------------------------------------------------------------- bridge.js

const { createBridge } = require("../bridge.js");

function tmp() { return fs.mkdtempSync(path.join(os.tmpdir(), "clipflow-pr-")); }
const readJ = (d, n) => JSON.parse(fs.readFileSync(path.join(d, n), "utf8"));

test("bridge answers a request through host.jsx", () => {
  const dir = tmp();
  const host = loadHost(mockPremiere());
  const b = createBridge({ dir, evalScript: (s, cb) => cb(vm.runInNewContext(s, { ClipFlow: host })) });
  fs.writeFileSync(path.join(dir, "request.json"), JSON.stringify({ id: 42, action: "timeline_info", params: {} }));
  b.tick();
  const r = readJ(dir, "response-42.json");
  assert.ok(r.ok);
  assert.strictEqual(r.result.name, "E42");
  assert.ok(!fs.existsSync(path.join(dir, "request.json")));
  const hb = readJ(dir, "heartbeat.json");
  assert.strictEqual(hb.timeline, "E42");
  assert.strictEqual(hb.busy, false);
});

test("bridge passes text with quotes and line separators to ExtendScript intact", () => {
  const dir = tmp();
  let seen = null;
  const b = createBridge({ dir, evalScript: (s, cb) => { if (s.startsWith("ClipFlow.run")) seen = s; cb('{"ok":true,"result":{}}'); } });
  fs.writeFileSync(path.join(dir, "request.json"), JSON.stringify({ id: 1, action: "x", params: { t: 'a"b\u2028c' } }));
  b.tick();
  const args = vm.runInNewContext("[" + seen.slice("ClipFlow.run(".length, -1) + "]");
  assert.strictEqual(args[1].t, 'a"b\u2028c');
});

test("stop.flag disconnects, start.flag reconnects", () => {
  const dir = tmp();
  const b = createBridge({ dir, evalScript: (s, cb) => cb('{"project":"P","timeline":"T"}') });
  b.tick();
  assert.ok(fs.existsSync(path.join(dir, "heartbeat.json")));
  fs.writeFileSync(path.join(dir, "stop.flag"), "1");
  b.tick();
  assert.ok(!fs.existsSync(path.join(dir, "heartbeat.json")));
  fs.writeFileSync(path.join(dir, "request.json"), JSON.stringify({ id: 2, action: "ping" }));
  b.tick();
  assert.ok(!fs.existsSync(path.join(dir, "response-2.json")), "a stopped bridge must not answer");
  fs.writeFileSync(path.join(dir, "start.flag"), "1");
  b.tick();
  assert.ok(fs.existsSync(path.join(dir, "response-2.json")));
});

test("panel bridge stays passive while the hidden bridge is alive", () => {
  const dir = tmp();
  const hidden = createBridge({ dir, owner: "bridge", evalScript: (s, cb) => cb('{"ok":true,"result":{}}') });
  const panel = createBridge({ dir, owner: "panel", evalScript: (s, cb) => cb('{"ok":true,"result":"panel"}') });
  hidden.tick();
  fs.writeFileSync(path.join(dir, "request.json"), JSON.stringify({ id: 3, action: "ping" }));
  panel.tick();
  assert.ok(fs.existsSync(path.join(dir, "request.json")), "panel must leave the request to the hidden bridge");
  assert.strictEqual(readJ(dir, "heartbeat.json").owner, "bridge");
});

test("a broken host script still produces an error response", () => {
  const dir = tmp();
  const b = createBridge({ dir, evalScript: (s, cb) => cb(s.startsWith("ClipFlow.run") ? "EvalScript error." : "x") });
  fs.writeFileSync(path.join(dir, "request.json"), JSON.stringify({ id: 4, action: "ping" }));
  b.tick();
  const r = readJ(dir, "response-4.json");
  assert.strictEqual(r.ok, false);
  assert.match(r.error, /could not run/);
});

console.log(`${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
