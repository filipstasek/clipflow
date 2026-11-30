// Mirrors the serde types of clipflow-core / src-tauri.

export type Profile = "eco" | "balanced" | "performance";
export type GpuPolicy = "off" | "auto" | "prefer";
export type Backend = "cpu" | "cuda" | "vulkan" | "metal";

export interface GpuInfo {
  name: string;
  vendor: string;
  vram_total_bytes: number | null;
  vram_free_bytes: number | null;
  driver_version: string | null;
  integrated: boolean;
  source: string;
}

export interface BackendSupport {
  backend: Backend;
  available_on_system: boolean;
  compiled_in: boolean;
  note: string;
}

export interface HardwareInfo {
  os: string;
  os_version: string;
  cpu: { model: string; vendor: string; arch: string; physical_cores: number | null; logical_threads: number; features: string[] };
  memory: { total_bytes: number; available_bytes: number };
  gpus: GpuInfo[];
  backends: BackendSupport[];
  storage: { mount: string; name: string; total_bytes: number; available_bytes: number; removable: boolean }[];
  detected_at_unix: number;
  warnings: string[];
}

export interface ProcessingParams {
  profile: Profile;
  cpu_thread_budget: number;
  threads_per_inference: number;
  max_concurrent_tasks: number;
  max_concurrent_inference: number;
  gpu_policy: GpuPolicy;
  gpu_backend: Backend | null;
  whisper_model: string;
  transcription_chunk_s: number;
  transcription_overlap_s: number;
  audio_block_samples: number;
  analysis_window_ms: number;
  cache_budget_bytes: number;
  memory_budget_bytes: number;
  min_free_system_ram_bytes: number;
  model_idle_unload_s: number;
  proxy_height: number;
  live_multicam_preview: boolean;
  max_preview_streams: number;
  reasons: string[];
}

export interface ProfileOverrides {
  cpu_threads: number | null;
  max_concurrent_tasks: number | null;
  gpu_policy: GpuPolicy | null;
  whisper_model: string | null;
  chunk_seconds: number | null;
  chunk_overlap_seconds: number | null;
  memory_budget_mb: number | null;
  cache_budget_mb: number | null;
  proxy_height: number | null;
  live_multicam_preview: boolean | null;
}

export interface AppSettings {
  profile: Profile | null;
  overrides: ProfileOverrides;
  processing_priority: "normal" | "low";
  low_priority_consent: boolean;
  ffmpeg_path: string | null;
  model_dir: string | null;
  cache_dir: string | null;
  detect_on_startup: boolean;
  update_channel: "stable" | "beta";
  check_updates_on_start: boolean;
}

export interface SystemInfo {
  hardware: HardwareInfo;
  params: ProcessingParams;
  recommended: Profile;
  all_profiles: ProcessingParams[];
  settings: AppSettings;
  ffmpeg: string | null;
  whisper_available: boolean;
  model_dir: string;
  cache_dir: string;
  cache_size_bytes: number;
  version: string;
}

export interface ResourceSnapshot {
  process_rss_bytes: number;
  process_cpu_percent: number;
  system_cpu_percent: number;
  system_total_bytes: number;
  system_available_bytes: number;
  pressure: "normal" | "elevated" | "critical";
}

export type TaskState = "queued" | "running" | "completed" | "failed" | "cancelled";

export interface TaskInfo {
  id: number;
  kind: string;
  title: string;
  state: TaskState;
  progress: number;
  message: string;
  error: string | null;
  attempts: number;
  max_retries: number;
  created_at: number;
  started_at: number | null;
  finished_at: number | null;
  elapsed_ms: number | null;
  result: any;
}

export interface ModelStatus {
  id: string;
  display_name: string;
  file_name: string;
  size_bytes: number;
  sha256: string;
  est_ram_bytes: number;
  est_vram_bytes: number;
  quantization: string;
  slovak_quality: string;
  license: string;
  notes: string;
  installed: boolean;
  path: string | null;
}

export interface MediaInfo {
  path: string;
  duration_s: number;
  format: string;
  size_bytes: number;
  audio: { index: number; codec: string; channels: number; sample_rate: number; language: string | null }[];
  video: { codec: string; width: number; height: number; fps_num: number; fps_den: number; start_timecode: string | null } | null;
}

export interface AnalysisResult {
  envelope_key: string;
  duration_s: number;
  window_ms: number;
  overview: number[];
  media: MediaInfo;
}

export interface SilenceParams {
  threshold_db: number;
  auto_threshold: boolean;
  auto_margin_db: number;
  min_silence_ms: number;
  padding_ms: number;
  merge_gap_ms: number;
  keep_breaths: boolean;
  breath_max_ms: number;
  breath_band_db: number;
}

export interface CutProposal {
  id: number;
  start_s: number;
  end_s: number;
  kind: "silence";
  mean_db: number;
  confidence: number;
  accepted: boolean;
}

export interface SilenceResult {
  duration_s: number;
  threshold_db: number;
  noise_floor_db: number;
  speech_level_db: number;
  proposals: CutProposal[];
  total_cut_s: number;
  breaths_kept: number;
}

export interface Segment {
  start_s: number;
  end_s: number;
  text: string;
  confidence: number | null;
  speaker: string | null;
  words?: Word[];
}

export interface Transcript {
  segments: Segment[];
  language: string | null;
  model: string;
  backend: Backend | null;
  chunks_total: number;
  chunks_skipped_silent: number;
  chunks_resumed: number;
  audio_s: number;
  inference_s: number;
  speed_factor: number;
}

export interface SpeakerTurn {
  start_s: number;
  end_s: number;
  speaker: string;
  confidence: number;
  overlap_with: string[];
  manual: boolean;
}

export type CameraRole = { type: "wide" } | { type: "closeup"; speakers: string[] };

export interface Camera {
  id: string;
  name: string;
  media_path: string;
  role: CameraRole;
  sync_offset_s: number;
}

export interface MulticamRules {
  min_shot_s: number;
  switch_cooldown_s: number;
  min_turn_s: number;
  lead_in_s: number;
  on_overlap: "wide" | "hold";
  on_unknown: "wide" | "hold";
  min_confidence: number;
  max_closeup_s: number | null;
  wide_insert_s: number;
}

export interface Shot {
  start_s: number;
  end_s: number;
  camera_id: string;
  reason: "speaker" | "overlap" | "unknown" | "start" | "variety" | "manual";
  speaker: string | null;
}

export interface ManualOverride {
  start_s: number;
  end_s: number;
  camera_id: string;
}

export interface MulticamPlan {
  shots: Shot[];
  switches: number;
  average_shot_s: number;
  screen_time: [string, number][];
  warnings: string[];
}

export interface StageResult {
  name: string;
  wall_ms: number;
  audio_s: number | null;
  speed_x: number | null;
  peak_rss_mb: number;
  rss_growth_mb: number;
  mean_cpu_percent: number;
  max_heartbeat_delay_ms: number;
  gpu_util_percent_max: number | null;
  vram_used_mb_max: number | null;
  notes: string[];
  skipped: string | null;
}

export interface BenchReport {
  clipflow_version: string;
  created_unix: number;
  label: string;
  hardware: HardwareInfo;
  params: ProcessingParams;
  whisper_compiled: boolean;
  stages: StageResult[];
}

export type ExportTarget = "premiere_pro" | "davinci_resolve";

export interface Word {
  start_s: number;
  end_s: number;
  text: string;
  probability: number;
}

export interface CaptionStyle {
  font_family: string;
  font_size: number;
  bold: boolean;
  uppercase: boolean;
  text_color: string;
  highlight_color: string | null;
  outline_color: string;
  outline_width: number;
  shadow: number;
  box_color: string | null;
  position: "top" | "middle" | "bottom";
  margin_percent: number;
  aspect: "landscape" | "portrait";
}

export interface CaptionLayout {
  max_chars_per_line: number;
  max_lines: number;
  max_words: number | null;
  min_duration_s: number;
  max_duration_s: number;
  max_cps: number;
  pause_break_s: number;
  min_gap_s: number;
  keep_short_words_together: boolean;
}

export interface CaptionPreset {
  id: string;
  name: string;
  description: string;
  style: CaptionStyle;
  layout: CaptionLayout;
}

export interface Caption {
  start_s: number;
  end_s: number;
  lines: string[];
  words: { start_s: number; end_s: number; text: string; line: number }[];
  speaker: string | null;
}

export interface ImportedClip {
  kind: "video" | "audio";
  track: number;
  name: string;
  path: string;
  record_start_s: number;
  record_end_s: number;
  source_in_s: number;
  channel: number | null;
}

export interface MulticamSuggestion {
  timeline: { name: string; format: string; duration_s: number; clips: ImportedClip[]; warnings: string[] };
  cameras: Camera[];
  mics: { speaker: string; path: string; channel: number | null; offset_s: number; track: number }[];
  warnings: string[];
}

export interface BridgeStatus {
  inbox: string;
  outbox: string;
  latest: string | null;
  latest_age_s: number | null;
  resolve_scripts_dir: string | null;
  resolve_scripts_installed: boolean;
  premiere_extension_dir: string | null;
  premiere_extension_installed: boolean;
}

export interface AudioTrack {
  track: number;
  files: string[];
}

export interface LiveStatus {
  editor: "resolve" | "premiere";
  time: number;
  project: string | null;
  timeline: string | null;
  version: string | null;
  busy: boolean;
}

export interface UpdateInfo {
  version: string;
  current: string;
  notes: string | null;
  date: string | null;
  channel: "stable" | "beta";
}
