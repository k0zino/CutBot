// Shapes returned by the Rust harness. Fields the console does not read are
// intentionally omitted; anything optional here is optional on the wire too.

export type Actor = 'human' | 'ai' | 'system';

export type ProjectStatus = 'ready' | 'draft' | 'failed' | (string & {});

export interface ArtifactMetadata {
  name?: string;
  kind?: 'video' | 'image' | 'audio' | (string & {});
  asset_role?: string;
  /** Wire values are strings; read them through Number(). */
  duration_ticks?: string;
  size?: string;
  width?: string;
  height?: string;
  library_id?: string;
  frames?: string;
  template_id?: string;
  [key: string]: unknown;
}

export interface Artifact {
  role: string;
  path: string;
  provider?: string;
  metadata?: ArtifactMetadata;
}

export interface ProjectSummary {
  id: string;
  name: string;
  status: ProjectStatus;
  revision: number;
  updated_at: string;
  preset_id?: string;
  duration_ticks?: string;
  thumbnail?: string | null;
}

export interface Project extends ProjectSummary {
  brief: string;
  duration_ticks: string;
  artifacts: Artifact[];
  native: { filmcraft?: { path: string }; effectcraft?: { path: string } };
}

export interface Operation {
  revision: number;
  actor: Actor;
  kind: string;
  summary: string;
  created_at: string;
  payload?: Record<string, any>;
}

export interface HealthItem {
  available: boolean;
  status: string;
  version?: string | null;
  path?: string | null;
  detail?: string | null;
  source?: string;
  cli_download_url?: string;
  desktop_available?: boolean;
  configured?: boolean;
}

export type Health = Record<string, HealthItem> & { cutecube: HealthItem };

export interface LibraryItem {
  id: string;
  name: string;
  kind: 'music' | 'sfx';
  tags: string[];
  built_in: boolean;
  path: string;
}

export interface Preset {
  id: string;
  name: string;
  description: string;
}

export interface Bootstrap {
  project: Project | null;
  projects: ProjectSummary[];
  presets: Preset[];
  operations: Operation[];
  library: LibraryItem[];
  health: Health;
  live_filmcraft: boolean;
}

export interface RevisionView {
  revision: number;
  kind?: string;
  actor?: Actor;
  created_at?: string;
  summary: string;
  restorable: boolean;
  reason?: string;
}

/* --- model services ----------------------------------------------------- */

export interface ProviderCapabilities {
  vision?: boolean;
  [key: string]: unknown;
}

export interface ProviderStatus {
  id: string;
  protocol: string;
  configured: boolean;
  adapter_available: boolean;
  capabilities: ProviderCapabilities;
  default_model?: string;
  display_name?: string;
  image_generation_model?: string;
  credential_present?: boolean;
  /** Added in the console so a model can be labelled by its service. */
  serviceName?: string;
}

export interface MagpieModel {
  id: string;
  name: string;
  vision: boolean;
  kind: 'chat' | 'image';
}

export interface MagpieGroup {
  id: string;
  name: string;
  providers: string[];
  models: MagpieModel[];
}

export interface MagpieCatalog {
  available: boolean;
  version?: string;
  base_url?: string;
  groups: MagpieGroup[];
}

export interface ServiceConfig {
  name: string;
  url: string;
  protocol: string;
  models: { name: string; vision: boolean }[];
}

export interface ServicesCatalog {
  revision: number;
  editable: boolean;
  providers: ProviderStatus[];
  services: { id: string; providers: string[]; config: ServiceConfig }[];
  disabled: string[];
  imports: Record<string, string[]>;
  magpie: MagpieCatalog;
  mcp?: { command: string; env: Record<string, string> };
}

/* --- desktop Magpie sidecar --------------------------------------------- */

export type MagpiePhase =
  | 'idle'
  | 'checking'
  | 'downloading'
  | 'installing'
  | 'starting'
  | 'running'
  | 'stopping'
  | 'signing_in'
  | 'error';

export interface DesktopMagpieProvider {
  id: string;
  name: string;
  signedIn: boolean;
  accountId: string | null;
  modelCount: number;
  oauth: boolean;
  methods: string[];
}

export interface DesktopMagpieStatus {
  installed: boolean;
  running: boolean;
  enabled: boolean;
  phase: MagpiePhase;
  version: string | null;
  port: number | null;
  gatewayUrl: string | null;
  qoderCn: boolean;
  providers: DesktopMagpieProvider[];
  message: string;
  progress: { received: number; total: number } | null;
  system: { running: boolean; version: string | null; url: string };
}

export interface DesktopMagpieBridge {
  status: () => Promise<DesktopMagpieStatus>;
  install: () => Promise<DesktopMagpieStatus>;
  start: () => Promise<DesktopMagpieStatus>;
  stop: () => Promise<DesktopMagpieStatus>;
  upgrade: () => Promise<DesktopMagpieStatus>;
  login: (provider?: string) => Promise<DesktopMagpieStatus>;
  open: () => Promise<DesktopMagpieStatus>;
  refresh: () => Promise<DesktopMagpieStatus>;
  onStatus: (callback: (status: DesktopMagpieStatus) => void) => () => void;
  onChanged: (callback: () => void) => () => void;
}

declare global {
  interface Window {
    cutbotDesktop?: {
      magpie: DesktopMagpieBridge;
      appearance?: { initial: Record<string, string>; save: (name: string, value: string) => void };
    };
  }
}

/* --- prompts ------------------------------------------------------------ */

export type PromptPurpose = 'skill' | 'general' | 'planning' | 'subtitles';

export interface PromptEntry {
  id: string;
  revision: number;
  updated_at: string;
  draft: { title: string; purpose: PromptPurpose; body: string };
}

/* --- native inspection -------------------------------------------------- */

export interface FrameRate {
  num: number;
  den: number;
}

export interface TimelineClip {
  clip: number;
  name?: string;
  start: number;
  end: number;
  durationFrames?: number;
  gainDb?: number;
  enabled?: boolean;
}

export interface TimelineTrack {
  name?: string;
  enabled?: boolean;
  muted?: boolean;
  locked?: boolean;
  items?: TimelineClip[];
}

export interface TimelineMarker {
  id: number | string;
  name: string;
  start: number;
  comment?: string;
}

export interface Sequence {
  name?: string;
  duration: number;
  settings?: { frame_rate?: FrameRate };
  video?: TimelineTrack[];
  audio?: TimelineTrack[];
  markers?: TimelineMarker[];
}

export interface FilmCraftView {
  revision: number;
  sequence: Sequence;
}

export interface CompositionLayer {
  index: number | null;
  id: string | number;
  type: string;
  name: string;
}

export interface EffectCraftView {
  revision: number;
  info: {
    activeComp: null | {
      name: string;
      width: number;
      height: number;
      duration: number | string;
      layers: CompositionLayer[];
    };
  };
  editable_title?: string;
}

export interface LiveStatus {
  session_id: string;
  project_id: string;
  base_revision: number;
  active_sequence: number;
  playhead_ticks: number;
  playing: boolean;
  dirty: boolean;
  native_revision: number;
  selected_clips: number[];
}

export interface LiveTimeline {
  status: LiveStatus;
  sequence: Sequence;
}

/* --- rough cuts --------------------------------------------------------- */

export interface RoughCutSource {
  name: string;
  width?: number;
  height?: number;
  frames: number;
  has_audio?: boolean;
  analysis_reused?: boolean;
  shots?: unknown[];
  sample_frames: number[];
  motion_frames?: number[];
}

export interface CropKey {
  frame: number;
  x: number;
  y: number;
}

export interface RoughCutClip {
  source: number;
  in_frame: number;
  out_frame: number;
  layout?: { framing: 'fill' | 'fit' | string; x: number; y: number };
  pan?: CropKey[];
}

export interface SoundCue {
  start_frame: number;
  source: number;
  in_frame: number;
  out_frame: number;
  gain_db: number;
}

export interface TitleCue {
  start_frame: number;
  end_frame: number;
  position: 'top' | 'center' | 'bottom' | string;
  text: string;
}

export interface Delivery {
  duration_ms?: number;
  end_title?: { text: string; min_ms: number };
  keep_voice: { quote: string; source: number; in_frame: number; out_frame: number }[];
}

export interface DeliveryCheck {
  key: string;
  voice_starts: number[];
  end_title_frames: number;
}

export interface ReviewFinding {
  frame: number;
  problem: string;
  suggestion: string;
}

export interface CutReview {
  parent: { project_id: string; revision: number };
  frames: number;
  dialogue?: string;
  local: ReviewFinding[];
  original: {
    output: { width: number; height: number; framing: string; reason: string };
    delivery?: Delivery;
    clips: RoughCutClip[];
    music: SoundCue[];
    titles: TitleCue[];
    [key: string]: unknown;
  };
  delivery_check?: DeliveryCheck;
  has_narration?: boolean;
  comparison?: { kind: 'narration'; revision: number } | { kind: 'edit'; parent: { project_id: string; revision: number } };
}

export interface CutTask {
  run_id: string;
  project_id: string;
  expected_revision: number;
  review: boolean;
  phase: 'analyzing' | 'planning' | 'building' | 'verifying' | 'verified' | 'reviewed' | 'stopped' | 'failed';
  has_plan: boolean;
  retryable: boolean;
  error: string | null;
  result_project: string | null;
}

export type RoughCutStatus = 'awaiting_proposal' | 'pending_confirmation' | 'reviewed' | 'verified';
export type RoughCutEncoding = 'legacy' | 'publish' | 'compact' | 'master' | { limit: { mib: number } };

export interface RoughCutRun {
  run_id: string;
  status: RoughCutStatus;
  name: string;
  brief: string;
  expected_revision: number;
  frame_rate: FrameRate;
  encoding: RoughCutEncoding;
  duration_frames: number;
  sources: RoughCutSource[];
  output?: { width: number; height: number; framing: string; reason: string };
  target?: { kind: 'size' | 'ratio' | string; width?: number; height?: number };
  clips: RoughCutClip[];
  voice?: SoundCue[] | null;
  music: SoundCue[];
  titles: TitleCue[];
  skills?: PromptEntry[];
  planner: {
    kind: 'provider' | 'external_agent' | string;
    provider?: string | null;
    model?: string | null;
    key?: string;
    usage?: { input_tokens?: number | null; output_tokens?: number | null };
    reviewed_frames?: { source: number; frame: number }[];
  };
  delivery?: Delivery;
  delivery_check?: DeliveryCheck;
  review?: CutReview;
  report?: { summary: string; findings: ReviewFinding[] };
  project?: { id: string };
}

/* --- dialogue ----------------------------------------------------------- */

export interface FrameSpan {
  start_frame: number;
  end_frame: number;
}

export interface DialogueCue {
  text: string;
  span: FrameSpan;
}

export interface DialoguePreview {
  id: string;
  actor: Actor;
  cut: FrameSpan;
  after_frames: number;
  after_cues: DialogueCue[];
  after_pairs: DialoguePair[];
  quality: { decoded_frames: number; black: FrameSpan[]; quiet: FrameSpan[] };
  warnings: string[];
}

export interface DialoguePair {
  video: string;
  audio: string;
  span: FrameSpan;
}

export interface DialogueTask {
  id: string;
  project_id: string;
  revision: number;
  frames: number;
  frame_rate: FrameRate;
  max_remove: number;
  noisy?: boolean;
  protected: string[];
  protected_lanes?: Record<string, FrameSpan[]>;
  pauses: FrameSpan[];
  cues: DialogueCue[];
  waveform: number[];
  pairs: DialoguePair[];
  native_captions?: boolean;
  whisper_model?: string | null;
  import_captions?: boolean;
  share?: boolean;
  preview?: DialoguePreview | null;
}

export interface DialogueState {
  task: DialogueTask | null;
  undo?: { revision: number; preview_id: string; captions?: boolean; cut?: FrameSpan } | null;
  whisper: boolean;
}

/* --- subtitles ---------------------------------------------------------- */

export interface SubtitleSpeaker {
  id: number;
  name: string;
  /** `#rrggbb` */
  color: string;
}

export interface SubtitleCue {
  start_ticks: number;
  end_ticks: number;
  text: string;
  raw_index: number | null;
  reviewed: boolean;
  /** Speaker id; the name and colour live in `SubtitleReview.speakers`. */
  speaker?: number | null;
}

export interface SubtitleRaw {
  source_start_ms: number;
  source_end_ms: number;
  text: string;
  low_confidence?: boolean;
}

export interface SubtitlePart {
  id: number;
  title: string;
  start_ticks: number;
  end_ticks: number;
}

export interface SubtitleExported {
  id: number;
  title: string;
  video: string;
  srt: string;
  ass: string;
}

export interface SubtitleReview {
  id: string;
  name: string;
  revision: number;
  language: string;
  model: string;
  duration_ticks: number;
  cues: SubtitleCue[];
  speakers: SubtitleSpeaker[];
  parts: SubtitlePart[];
  raw: SubtitleRaw[];
  gaps: { start_ticks: number; end_ticks: number }[];
}

export interface SubtitleCatalog {
  engine: { state: 'configured' | 'cli_missing' | 'model_missing' | (string & {}); model?: string | null };
  diarization?: { state: 'configured' | 'cli_missing' | 'model_missing' | (string & {}); model?: string | null };
  reviews: { id: string; name: string; revision: number }[];
}

/* --- covers ------------------------------------------------------------- */

export interface Cover {
  id: string;
  editor: 'photocraft' | 'gimp' | (string & {});
  initial_title: string;
  revision: number;
  /** Frame-based covers only. */
  ticks?: number;
  source_export_revision?: number;
  generation?: { provider: string; model: string };
}

export interface CoverTarget {
  projectId: string;
  projectName: string;
  revision: number;
  exportRevision: number;
  ticks: number | null;
}

/* --- motion ------------------------------------------------------------- */

export interface MotionPlan {
  scene: string;
  reason: string;
  candidate?: { id: number; name: string; duration_ticks: string | number; default_assets: string[] };
}

/* --- assistant ---------------------------------------------------------- */

export interface AssistantTurn {
  action: 'chat' | 'brief' | 'skill' | 'footage' | (string & {});
  text: string;
  reply: string;
  model: string;
  provider: string;
  project_revision: number;
  thumbnail?: boolean;
  skills: { id: string; revision: number }[];
}

export interface AssistantHistory {
  revision: number;
  turns: AssistantTurn[];
}
