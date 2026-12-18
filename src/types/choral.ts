export type MixMode = "solo" | "focus" | "normal" | "mute";

export type TouchMode = "ear" | "follow";

export type DriveRole = "reader" | "writer";

export interface PartConfig {
  part_id: string;
  label: string;
  midi_channel: number;
  gm_program: number;
  octave_offset: number;
  mix_mode: MixMode;
}

export interface ProjectMeta {
  schema_version: number;
  title: string;
  bpm: number;
  transposition_semitones: number;
  parts: PartConfig[];
}

export interface ProjectPayload {
  path: string;
  meta: ProjectMeta;
  musicxml: string;
}

export interface ScoreSummary {
  score_id: string;
  title: string;
  file_path: string;
  part_count: number;
  bpm: number;
}

export interface NoteEntry {
  id: string;
  partId: string;
  measureNumber: number;
  /** Position absolue en noires depuis le début de la partition */
  beatPosition: number;
  durationBeats: number;
  /** Hauteur MIDI avant décalage d'octave et transposition globale */
  midiPitch: number;
}

export interface BookItem {
  score_id: string;
  file_path: string;
  order: number;
  custom_label?: string | null;
  note?: string | null;
  override_bpm?: number | null;
  override_transposition?: number | null;
}

export interface BookPayload {
  schema_version: number;
  book_id: string;
  title: string;
  updated_at: string;
  items: BookItem[];
}

export interface BookSummary {
  book_id: string;
  title: string;
  item_count: number;
  updated_at: string;
}

export interface StartingChordNote {
  part_id: string;
  midi_pitch: number;
}

export type TransportAction =
  | { type: "play" }
  | { type: "pause" }
  | { type: "stop" }
  | { type: "seek_beat"; beat: number }
  | { type: "set_loop"; start_beat: number | null; end_beat: number | null };

export interface TransportState {
  is_playing: boolean;
  bpm: number;
  current_beat: number;
  loop_start_beat: number | null;
  loop_end_beat: number | null;
}

export interface DriveFileItem {
  id: string;
  name: string;
  mime_type: string;
  modified_time?: string | null;
  size?: number | null;
}

export interface PlatformCapabilities {
  runtime: "tauri" | "web";
  supportsLocalOmr: boolean;
  supportsNativeAudio: boolean;
  supportsFileSystemPaths: boolean;
}

export interface GmTimbreOption {
  program: number;
  label: string;
}

export const CHORAL_TIMBRE_OPTIONS: GmTimbreOption[] = [
  { program: 0, label: "Piano acoustique" },
  { program: 19, label: "Orgue doux" },
  { program: 52, label: "Chœur Aah" },
  { program: 53, label: "Voix Ooh" },
  { program: 48, label: "Cordes" },
];
