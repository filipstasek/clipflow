// Thin bridge to the Rust backend. In a plain browser (`npm run dev`) the UI
// runs against an in-memory demo backend so it can be developed and
// screenshotted without Tauri; a banner makes that obvious to the user.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { mockCall, mockListen, mockPick, mockSave } from "./mock";

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri) return mockCall<T>(cmd, args);
  return invoke<T>(cmd, args);
}

export async function on<T>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  if (!isTauri) return mockListen(event, cb);
  return listen<T>(event, (e) => cb(e.payload));
}

const MEDIA = ["mp4", "mov", "mxf", "mkv", "avi", "m4v", "wav", "mp3", "m4a", "aac", "flac", "aif", "aiff", "ogg"];

export async function pickMedia(title = "Choose media"): Promise<string | null> {
  if (!isTauri) return mockPick();
  const r = await open({ title, multiple: false, filters: [{ name: "Audio & video", extensions: MEDIA }] });
  return typeof r === "string" ? r : null;
}

export async function pickTimeline(): Promise<string | null> {
  if (!isTauri) return "D:/Podcast/E042/Podcast E42.fcpxml";
  const r = await open({ title: "Timeline exported from Resolve (FCPXML) or Premiere (XML)", multiple: false, filters: [{ name: "Editor timeline", extensions: ["fcpxml", "xml"] }] });
  return typeof r === "string" ? r : null;
}

export async function pickSave(defaultPath: string, ext: string, label: string): Promise<string | null> {
  if (!isTauri) return mockSave(defaultPath);
  return save({ defaultPath, filters: [{ name: label, extensions: [ext] }] });
}

export const TARGETS = {
  premiere_pro: { ext: "xml", label: "Premiere Pro XML", app: "Premiere Pro" },
  davinci_resolve: { ext: "fcpxml", label: "DaVinci Resolve FCPXML", app: "DaVinci Resolve" },
} as const;

/** Short name of the connected editor, for labels. */
export function editorName(s: { editor: "resolve" | "premiere" } | null): string {
  return s?.editor === "premiere" ? "Premiere" : "Resolve";
}

export const SENT_TO_RESOLVE = "Sent to Resolve — run Workspace › Scripts › ClipFlow - Import Result";

/** Output path for an export: a save dialog, or the Resolve bridge outbox. */
export async function exportOutput(opts: { toResolve: boolean; name: string; ext: string; label: string }): Promise<string | null> {
  if (opts.toResolve) return call<string>("bridge_output_path", { name: opts.name, ext: opts.ext });
  return pickSave(`${opts.name}.${opts.ext}`, opts.ext, opts.label);
}

export async function pickFolder(title: string): Promise<string | null> {
  if (!isTauri) return "/home/demo/folder";
  const r = await open({ title, directory: true });
  return typeof r === "string" ? r : null;
}
