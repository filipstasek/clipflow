// Keeps release pages down to the installers people download.
//
// tauri-action uploads installers *and* updater files (latest.json, .sig,
// .app.tar.gz) to the version release. This script moves the updater files
// to the channel releases ("beta-channel", "stable-channel"), rewrites the
// manifest URLs to point there, and removes updater files from version
// releases once no channel manifest uses them.
//
//   node updates.mjs publish v0.1.0-beta.9   (after a beta build)
//   node updates.mjs promote v0.1.0-beta.9   (copy that beta to stable)
//
// Needs GH_TOKEN and GH_REPO (the gh CLI does the work).

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const REPO = process.env.GH_REPO;
const gh = (...args) => execFileSync("gh", args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
const ghQuiet = (...args) => {
  try {
    return execFileSync("gh", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return null;
  }
};
const work = mkdtempSync(join(tmpdir(), "updates-"));

const isUpdaterFile = (name) => name === "latest.json" || name.endsWith(".sig") || name.endsWith(".app.tar.gz");
const assetUrl = (tag, name) => `https://github.com/${REPO}/releases/download/${tag}/${name}`;

function assets(tag) {
  const out = ghQuiet("api", `repos/${REPO}/releases/tags/${tag}`, "--jq", ".assets[] | [.id, .name] | @tsv");
  if (out == null) return null;
  return out.split("\n").filter(Boolean).map((l) => {
    const [id, name] = l.split("\t");
    return { id, name };
  });
}

function download(tag, name) {
  const dir = mkdtempSync(join(work, "dl-"));
  gh("release", "download", tag, "-p", name, "-D", dir);
  return join(dir, name);
}

function readManifest(tag, name = "latest.json") {
  const list = assets(tag);
  if (!list?.some((a) => a.name === name)) return null;
  return JSON.parse(readFileSync(download(tag, name), "utf8"));
}

function ensureChannel(tag, title, notes) {
  if (ghQuiet("release", "view", tag) == null) {
    gh("release", "create", tag, "--prerelease", "--title", title, "--notes", notes);
  }
}

function upload(tag, file, name) {
  const target = join(mkdtempSync(join(work, "up-")), name);
  writeFileSync(target, readFileSync(file));
  gh("release", "upload", tag, target, "--clobber");
}

/** Copy every file a manifest points to into `channel`, under names that carry the version. */
function moveInto(manifest, channel) {
  const done = new Map();
  for (const p of Object.values(manifest.platforms ?? {})) {
    if (!p?.url) continue;
    if (!done.has(p.url)) {
      const m = p.url.match(/releases\/download\/([^/]+)\/([^/]+)$/);
      if (!m) throw new Error(`unexpected update URL ${p.url}`);
      const [, fromTag, file] = m;
      const name = file.includes(manifest.version) ? file : `${manifest.version}_${file}`;
      if (fromTag !== channel || file !== name) upload(channel, download(fromTag, decodeURIComponent(file)), name);
      done.set(p.url, assetUrl(channel, name));
    }
    p.url = done.get(p.url);
  }
  return manifest;
}

function writeJson(tag, name, value) {
  const f = join(mkdtempSync(join(work, "json-")), name);
  writeFileSync(f, JSON.stringify(value, null, 2) + "\n");
  gh("release", "upload", tag, f, "--clobber");
}

/** Names inside `channel` that its manifests still use. */
function usedIn(channel, manifests) {
  const used = new Set(["latest.json"]);
  for (const m of manifests) {
    if (!m) continue;
    used.add(`manifest-${m.version}.json`);
    for (const p of Object.values(m.platforms ?? {})) {
      const mm = p?.url?.match(/releases\/download\/([^/]+)\/([^/]+)$/);
      if (mm && mm[1] === channel) used.add(decodeURIComponent(mm[2]));
    }
  }
  return used;
}

function deleteAsset(id) {
  gh("api", "-X", "DELETE", `repos/${REPO}/releases/assets/${id}`);
}

/** Remove updater files from version releases; keep the last few versions in beta-channel. */
function tidy() {
  const beta = readManifest("beta-channel");
  const stable = readManifest("stable-channel");
  const referenced = new Set(
    [beta, stable].flatMap((m) => Object.values(m?.platforms ?? {}).map((p) => p?.url)).filter(Boolean),
  );
  const tags = gh("release", "list", "--limit", "100", "--json", "tagName", "--jq", ".[].tagName").split("\n").filter(Boolean);
  for (const tag of tags) {
    if (tag.endsWith("-channel")) continue;
    for (const a of assets(tag) ?? []) {
      if (isUpdaterFile(a.name) && !referenced.has(assetUrl(tag, a.name))) {
        console.log(`tidy: ${tag}/${a.name}`);
        deleteAsset(a.id);
      }
    }
  }
  // beta-channel: keep the files of the five newest versions (and whatever stable uses from it).
  const list = assets("beta-channel") ?? [];
  const versions = list
    .map((a) => a.name.match(/^manifest-(.+)\.json$/)?.[1])
    .filter(Boolean)
    .sort(compareVersions)
    .slice(-5);
  const keep = usedIn("beta-channel", [beta, stable, ...versions.map((v) => readManifest("beta-channel", `manifest-${v}.json`))]);
  for (const a of list) if (!keep.has(a.name)) deleteAsset(a.id);
}

function compareVersions(a, b) {
  const parse = (v) => {
    const [core, pre] = v.replace(/^v/, "").split("-");
    const n = core.split(".").map(Number);
    const p = pre ? Number(pre.split(".").pop()) : Infinity;
    return [...n, p];
  };
  const x = parse(a), y = parse(b);
  for (let i = 0; i < x.length; i++) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
  return 0;
}

function publish(tag) {
  ensureChannel("beta-channel", "Update channel: beta", "Update files for apps on the Beta channel. Not an installer — download from the newest release instead.");
  const version = tag.replace(/^v/, "");
  const sameVersion = (m) => (m && m.version === version ? m : null);
  // Older releases: the manifest may only survive in a channel that points at this version.
  const manifest =
    readManifest(tag) ??
    readManifest("beta-channel", `manifest-${version}.json`) ??
    sameVersion(readManifest("stable-channel")) ??
    sameVersion(readManifest("beta-channel"));
  if (!manifest) throw new Error(`${tag} has no update manifest`);
  moveInto(manifest, "beta-channel");
  writeJson("beta-channel", `manifest-${manifest.version}.json`, manifest);
  const current = readManifest("beta-channel");
  if (!current || compareVersions(current.version, manifest.version) <= 0) writeJson("beta-channel", "latest.json", manifest);
  return manifest;
}

function promote(tag) {
  const version = tag.replace(/^v/, "");
  const manifest = readManifest("beta-channel", `manifest-${version}.json`) ?? publish(tag);
  ensureChannel("stable-channel", "Update channel: stable", "Update files for apps on the Stable channel. Not an installer — see the latest release instead.");
  moveInto(manifest, "stable-channel");
  writeJson("stable-channel", "latest.json", manifest);
  const keep = usedIn("stable-channel", [manifest]);
  for (const a of assets("stable-channel") ?? []) if (!keep.has(a.name)) deleteAsset(a.id);
}

const [cmd, tag] = process.argv.slice(2);
if (!REPO || !tag || !["publish", "promote"].includes(cmd)) {
  console.error("usage: GH_REPO=owner/repo node updates.mjs publish|promote <tag>");
  process.exit(2);
}
if (cmd === "publish") publish(tag);
else promote(tag);
tidy();
console.log(`${cmd} ${tag}: done`);
