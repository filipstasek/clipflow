// Per-page working state that survives navigating between pages.
import type {
  Caption, CaptionLayout, CaptionStyle,
  AnalysisResult, Camera, ManualOverride, MulticamPlan, MulticamRules, SilenceParams, SilenceResult, SpeakerTurn, Transcript,
} from "./types";

export type Source = "file" | "live";

export const silence = $state({
  source: "file" as Source,
  /** Live timeline: audio tracks to analyse (null = all). */
  tracks: null as number[] | null,
  path: null as string | null,
  taskId: null as number | null,
  analysis: null as AnalysisResult | null,
  result: null as SilenceResult | null,
  params: {
    threshold_db: -40,
    auto_threshold: true,
    auto_margin_db: 8,
    min_silence_ms: 500,
    padding_ms: 120,
    merge_gap_ms: 150,
    keep_breaths: false,
    breath_max_ms: 450,
    breath_band_db: 14,
  } as SilenceParams,
});

export const transcribe = $state({
  source: "file" as Source,
  path: null as string | null,
  language: "sk",
  modelId: null as string | null,
  taskId: null as number | null,
  transcript: null as Transcript | null,
});

export interface MicRow {
  speaker: string;
  path: string | null;
  channel: number | null;
  /** file_time = timeline_time + offset (from an imported editor timeline) */
  offset_s?: number;
}

export const multicam = $state({
  cameras: [] as Camera[],
  mics: [
    { speaker: "Anna", path: null, channel: null },
    { speaker: "Boris", path: null, channel: null },
  ] as MicRow[],
  masterAudio: null as string | null,
  /** Name of the editor timeline the setup came from. */
  source: null as string | null,
  /** Cameras came from the editor's live timeline (can build the edit there). */
  live: false,
  taskId: null as number | null,
  turns: null as SpeakerTurn[] | null,
  duration: 0,
  plan: null as MulticamPlan | null,
  overrides: [] as ManualOverride[],
  rules: {
    min_shot_s: 2,
    switch_cooldown_s: 1.5,
    min_turn_s: 0.8,
    lead_in_s: 0.2,
    on_overlap: "wide",
    on_unknown: "hold",
    min_confidence: 0.35,
    max_closeup_s: 25,
    wide_insert_s: 3,
  } as MulticamRules & { max_closeup_s: number },
});

export const captions = $state({
  presetId: "reels_bold",
  style: null as CaptionStyle | null,
  layout: null as CaptionLayout | null,
  captions: [] as Caption[],
});
