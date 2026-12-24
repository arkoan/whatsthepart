use std::f32::consts::TAU;
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use crate::models::{MixMode, PartConfig, PlaybackEvent, StartingChordNote};

const MIDI_CC_COMMAND: i32 = 0xB0;
const MIDI_CC_VOLUME: i32 = 7;
const MIDI_PROGRAM_CHANGE: i32 = 0xC0;
const MIDI_PITCH_BEND: i32 = 0xE0;

const VOLUME_SOLO_OR_FOCUS: i32 = 127;
const VOLUME_NORMAL: i32 = 100;
const VOLUME_BACKGROUND_ON_FOCUS: i32 = 36; // ~28%
const VOLUME_MUTE: i32 = 0;

const VELOCITY_DEFAULT: i32 = 100;
const VELOCITY_CHORD_PRIMARY: i32 = 104;
const VELOCITY_CHORD_BACKGROUND: i32 = 74;

/// Vélocité d'une note de lecture d'après son niveau (`1/√n` pour n notes du pupitre à la fois).
/// Les banques de sons atténuent à peu près selon le carré de la vélocité : la racine du niveau
/// donne une amplitude proportionnelle au niveau.
fn note_velocity(level: Option<f32>) -> i32 {
    let level = level.unwrap_or(1.0).clamp(0.05, 1.0);
    ((VELOCITY_DEFAULT as f32) * level.sqrt()).round().clamp(1.0, 127.0) as i32
}

const DEFAULT_CHORD_DURATION_MS: u32 = 1800;
/// Marge de sécurité ajoutée à chaque événement planifié (absorbe la latence IPC + tampon).
const SCHEDULE_SAFETY_MS: f64 = 12.0;
/// Amplitude d'un clic accentué au niveau maximal (le curseur « Volume du métronome » la module).
const CLICK_LEVEL: f32 = 0.46;
const MAX_CLICK_VOICES: usize = 8;
const RENDER_CHUNK_FRAMES: usize = 256;
const MAX_FALLBACK_VOICES: usize = 64;

/// Commandes envoyées vers le thread audio temps réel sans aucun verrou dans le callback.
#[derive(Debug)]
pub enum AudioCommand {
    LoadSoundFont(PathBuf),
    /// Revient au synthétiseur intégré.
    UnloadSoundFont,
    NoteOn {
        channel: i32,
        key: i32,
        velocity: i32,
        duration_ms: Option<u32>,
    },
    NoteOff {
        channel: i32,
        key: i32,
    },
    NoteOffAll {
        immediate: bool,
    },
    MidiMessage {
        channel: i32,
        command: i32,
        data1: i32,
        data2: i32,
    },
    /// Événements horodatés (échantillon absolu du flux audio) déclenchés par le callback.
    Schedule(Vec<TimedEvent>),
    /// Annule les événements planifiés non encore déclenchés (les notes qui sonnent continuent).
    ClearScheduled,
    /// Pistes chantées (une par pupitre), prêtes à être mixées en temps réel.
    LoadVoices(Box<VoiceSet>),
    UnloadVoices,
    /// Gain de chaque piste chantée (même ordre que `VoiceSet::tracks`).
    SetVoiceGains(Vec<f32>),
}

/// Pistes chantées : échantillons mono 16 bits à `sample_rate`, panoramique fixe par piste.
#[derive(Debug)]
pub struct VoiceSet {
    pub sample_rate: u32,
    pub tracks: Vec<Vec<i16>>,
    /// Gains gauche / droite de chaque piste (panoramique à puissance constante).
    pub pans: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Copy)]
pub struct TimedEvent {
    pub at_frame: u64,
    pub action: TimedAction,
}

#[derive(Debug, Clone, Copy)]
pub enum TimedAction {
    NoteOn {
        channel: i32,
        key: i32,
        velocity: i32,
        duration_frames: u64,
    },
    Click {
        accent: bool,
        /// Niveau sonore `0.0..=1.0`.
        level: f32,
        sound: ClickSound,
    },
    /// Lance les pistes chantées à la position `from_frame` (échantillons de la piste) pendant
    /// `len_frames` (un saut de reprise relance une nouvelle portion).
    VoiceStart { from_frame: u64, len_frames: u64 },
    /// Arrête les pistes chantées (fondu court).
    VoiceStop,
    /// Hauteur d'un canal décalée de `semitones` (note coulée qui glisse vers la suivante).
    PitchBend { channel: i32, semitones: f32 },
}

/// Amplitude du glissé de hauteur (réglée sur chaque canal avant une note coulée).
const GLIDE_RANGE_SEMITONES: i32 = 12;
/// Durée et nombre de paliers du glissé d'une note coulée.
const GLIDE_MS: f64 = 60.0;
const GLIDE_STEPS: u64 = 8;

/// Gain global des pistes chantées dans le mixage.
const VOICE_MASTER: f32 = 0.8;
/// Durée des fondus d'entrée / sortie des pistes chantées (échantillons du flux).
const VOICE_FADE_FRAMES: f32 = 384.0;

/// Horloge partagée du flux audio : écrite par le callback (sans verrou), lue par les commandes
/// pour convertir un délai en millisecondes en position d'échantillon absolue.
#[derive(Debug)]
struct AudioClock {
    epoch: Instant,
    /// Nombre d'échantillons (frames) rendus au début du dernier tampon.
    frames: AtomicU64,
    /// Instant (ns depuis `epoch`) du début du dernier tampon.
    nanos: AtomicU64,
    /// 0 tant qu'aucun flux n'est ouvert (mode silencieux).
    sample_rate: AtomicU32,
}

impl AudioClock {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            frames: AtomicU64::new(0),
            nanos: AtomicU64::new(0),
            sample_rate: AtomicU32::new(0),
        }
    }

    fn now_nanos(&self) -> u64 {
        self.epoch.elapsed().as_nanos() as u64
    }

    /// Position d'échantillon estimée « maintenant » (dernier tampon + temps écoulé depuis).
    fn estimated_frame_now(&self) -> Option<(u64, u32)> {
        let sr = self.sample_rate.load(Ordering::Acquire);
        if sr == 0 {
            return None;
        }
        let frames = self.frames.load(Ordering::Acquire);
        let at = self.nanos.load(Ordering::Acquire);
        let elapsed_ns = self.now_nanos().saturating_sub(at);
        Some((frames + elapsed_ns * sr as u64 / 1_000_000_000, sr))
    }
}

/// Timbre du métronome (synthétisé, indépendant du SoundFont).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClickSound {
    /// Bip électronique (sinusoïde brève).
    #[default]
    Beep,
    /// Bloc de bois (partiels inharmoniques, très bref).
    Wood,
    /// Tic mécanique (souffle bref).
    Tick,
}

impl ClickSound {
    pub fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("wood") => Self::Wood,
            Some("tick") => Self::Tick,
            _ => Self::Beep,
        }
    }
}

/// Clic de métronome synthétisé : 1 ou 2 partiels + part de bruit, décroissance exponentielle.
#[derive(Debug, Clone, Copy)]
struct ClickVoice {
    phase: f32,
    phase_inc: f32,
    phase2: f32,
    phase_inc2: f32,
    /// Poids du 2e partiel.
    mix2: f32,
    /// Part de bruit (0 = son pur, 1 = souffle).
    noise: f32,
    rng: u32,
    amp: f32,
    decay: f32,
    remaining: u32,
}

#[derive(Debug, Clone, Copy)]
struct ScheduledNoteOff {
    channel: i32,
    key: i32,
    remaining_samples: u64,
}

#[derive(Debug, Default)]
struct MixerState {
    parts: Vec<PartConfig>,
    transposition_semitones: i8,
}

/// Moteur audio ChoralReader basé sur un thread dédié `cpal` + `rustysynth`
/// (avec synthétiseur polyphonique Rust intégré en secours si aucun `.sf2` n'est chargé).
pub struct AudioEngine {
    tx: Sender<AudioCommand>,
    mixer_state: Mutex<MixerState>,
    clock: Arc<AudioClock>,
    /// Pupitres des pistes chantées chargées et fréquence de ces pistes.
    voice_parts: Mutex<(Vec<String>, u32)>,
}

impl AudioEngine {
    /// Démarre le thread audio dédié. Si aucun périphérique audio n'est détecté
    /// (ex. environnement CI sans carte son), le moteur reste opérationnel en mode silencieux.
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<AudioCommand>();
        let clock = Arc::new(AudioClock::new());
        let thread_clock = Arc::clone(&clock);

        let _ = thread::Builder::new()
            .name("choral-audio-thread".to_string())
            .spawn(move || {
                run_audio_thread(rx, thread_clock);
            });

        Self {
            tx,
            mixer_state: Mutex::new(MixerState::default()),
            clock,
            voice_parts: Mutex::new((Vec::new(), 44_100)),
        }
    }

    /// Charge les pistes chantées (une par pupitre, mono) et applique le mixage courant.
    pub fn load_voices(&self, tracks: Vec<(String, Vec<f32>)>, sample_rate: u32) -> Result<(), String> {
        let n = tracks.len();
        let pans = (0..n)
            .map(|k| {
                let pan = if n > 1 { -0.5 + k as f32 / (n - 1) as f32 } else { 0.0 };
                let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                (a.cos(), a.sin())
            })
            .collect();
        let ids: Vec<String> = tracks.iter().map(|(id, _)| id.clone()).collect();
        let data = tracks
            .into_iter()
            .map(|(_, t)| t.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16).collect())
            .collect();
        *self.voice_parts.lock().map_err(|_| "Verrou voix corrompu".to_string())? = (ids, sample_rate);
        self.send(AudioCommand::LoadVoices(Box::new(VoiceSet { sample_rate, tracks: data, pans })))?;
        let parts = self.mixer_state.lock().map_err(|_| "Verrou mixer audio corrompu".to_string())?.parts.clone();
        self.apply_voice_gains(&parts)
    }

    pub fn unload_voices(&self) -> Result<(), String> {
        self.voice_parts.lock().map_err(|_| "Verrou voix corrompu".to_string())?.0.clear();
        self.send(AudioCommand::UnloadVoices)
    }

    /// Gains des pistes chantées d'après le mixage des pupitres (même règle que les instruments).
    fn apply_voice_gains(&self, parts: &[PartConfig]) -> Result<(), String> {
        let ids = self.voice_parts.lock().map_err(|_| "Verrou voix corrompu".to_string())?.0.clone();
        if ids.is_empty() {
            return Ok(());
        }
        self.send(AudioCommand::SetVoiceGains(voice_gains(&ids, parts)))
    }

    pub fn load_soundfont(&self, path: PathBuf) -> Result<(), String> {
        self.send(AudioCommand::LoadSoundFont(path))
    }

    pub fn unload_soundfont(&self) -> Result<(), String> {
        self.send(AudioCommand::UnloadSoundFont)
    }

    /// Affecte un canal MIDI par portée (0..=15 en évitant le canal 9 réservé aux percussions GM).
    pub fn assign_midi_channel(index: usize) -> u8 {
        let slot = (index % 15) as u8;
        if slot >= 9 {
            slot + 1
        } else {
            slot
        }
    }

    /// Synchronise les portées d'un projet ouvert et applique les programmes GM + volumes CC 7.
    pub fn sync_project_parts(
        &self,
        parts: Vec<PartConfig>,
        transposition_semitones: i8,
    ) -> Result<(), String> {
        let snapshot = {
            let mut state = self
                .mixer_state
                .lock()
                .map_err(|_| "Verrou mixer audio corrompu".to_string())?;
            state.parts = parts;
            state.transposition_semitones = transposition_semitones;
            state.parts.clone()
        };

        for part in &snapshot {
            self.send(AudioCommand::MidiMessage {
                channel: part.midi_channel as i32,
                command: MIDI_PROGRAM_CHANGE,
                data1: part.gm_program as i32,
                data2: 0,
            })?;
        }
        self.apply_cc7_mix(&snapshot)
    }

    pub fn set_transposition(&self, semitones: i8) -> Result<(), String> {
        let mut state = self
            .mixer_state
            .lock()
            .map_err(|_| "Verrou mixer audio corrompu".to_string())?;
        state.transposition_semitones = semitones;
        Ok(())
    }

    /// Met à jour le mode de mixage, l'octave, le timbre GM et le volume individuel (`0.0..=1.0`)
    /// d'une portée, puis recalcule et envoie le CC 7 de toutes les portées.
    pub fn set_mix(
        &self,
        part_id: &str,
        mode: MixMode,
        octave_offset: i8,
        gm_program: Option<u8>,
        volume: Option<f32>,
    ) -> Result<(), String> {
        let clamped_octave = octave_offset.clamp(-2, 2);
        let (updated_parts, program_change) = {
            let mut state = self
                .mixer_state
                .lock()
                .map_err(|_| "Verrou mixer audio corrompu".to_string())?;

            let mut updated_program = None;
            if let Some(part) = state.parts.iter_mut().find(|p| p.part_id == part_id) {
                part.mix_mode = mode;
                part.octave_offset = clamped_octave;
                if let Some(v) = volume {
                    part.volume = v.clamp(0.0, 1.0);
                }
                if let Some(prog) = gm_program {
                    part.gm_program = prog.min(127);
                    updated_program = Some((part.midi_channel as i32, part.gm_program as i32));
                }
            } else {
                let channel = Self::assign_midi_channel(state.parts.len());
                let program = gm_program.unwrap_or(0).min(127);
                state.parts.push(PartConfig {
                    part_id: part_id.to_string(),
                    label: part_id.to_string(),
                    midi_channel: channel,
                    gm_program: program,
                    octave_offset: clamped_octave,
                    mix_mode: mode,
                    volume: volume.unwrap_or(1.0).clamp(0.0, 1.0),
                });
                updated_program = Some((channel as i32, program as i32));
            }
            (state.parts.clone(), updated_program)
        };

        if let Some((channel, program)) = program_change {
            self.send(AudioCommand::MidiMessage {
                channel,
                command: MIDI_PROGRAM_CHANGE,
                data1: program,
                data2: 0,
            })?;
        }

        self.apply_cc7_mix(&updated_parts)
    }

    /// Joue une note isolée (Mode Oreille) en appliquant le décalage d'octave de sa portée
    /// et la transposition globale sans modifier le MusicXML.
    pub fn play_single_note(
        &self,
        part_id: &str,
        midi_pitch: u8,
        duration_ms: Option<u32>,
    ) -> Result<(), String> {
        let (channel, shifted_pitch) = self.resolve_part_note(part_id, midi_pitch)?;
        self.send(AudioCommand::NoteOn {
            channel,
            key: shifted_pitch,
            velocity: VELOCITY_DEFAULT,
            duration_ms,
        })
    }

    pub fn stop_note(&self, part_id: &str, midi_pitch: u8) -> Result<(), String> {
        let (channel, shifted_pitch) = self.resolve_part_note(part_id, midi_pitch)?;
        self.send(AudioCommand::NoteOff {
            channel,
            key: shifted_pitch,
        })
    }

    pub fn stop_all_notes(&self, immediate: bool) -> Result<(), String> {
        self.send(AudioCommand::NoteOffAll { immediate })
    }

    /// Planifie des notes / clics `delay_ms` après maintenant, à l'échantillon près, sur l'horloge
    /// du flux audio (indépendant du rendu de l'interface).
    pub fn schedule_events(&self, events: &[PlaybackEvent]) -> Result<(), String> {
        let Some((now_frame, sr)) = self.clock.estimated_frame_now() else {
            return Ok(()); // Aucun périphérique audio : mode silencieux.
        };
        let ms_to_frames = |ms: f64| -> u64 { (ms.max(0.0) * sr as f64 / 1000.0).round() as u64 };
        let base = now_frame + ms_to_frames(SCHEDULE_SAFETY_MS);
        let mut timed = Vec::with_capacity(events.len());
        for ev in events {
            let at_frame = base + ms_to_frames(ev.delay_ms);
            match ev.kind.as_str() {
                "voice" => {
                    let vsr = self.voice_parts.lock().map(|v| v.1).unwrap_or(44_100) as f64;
                    let dur = ev.duration_ms.unwrap_or(0) as f64;
                    let action = if dur <= 0.0 {
                        TimedAction::VoiceStop
                    } else {
                        TimedAction::VoiceStart {
                            from_frame: (ev.offset_ms.unwrap_or(0.0).max(0.0) * vsr / 1000.0).round() as u64,
                            len_frames: (dur * vsr / 1000.0).round() as u64,
                        }
                    };
                    timed.push(TimedEvent { at_frame, action });
                }
                "click" => timed.push(TimedEvent {
                    at_frame,
                    action: TimedAction::Click {
                        accent: ev.accent,
                        level: ev.level.unwrap_or(1.0).clamp(0.0, 1.0),
                        sound: ClickSound::from_name(ev.sound.as_deref()),
                    },
                }),
                _ => {
                    let (Some(part_id), Some(pitch)) = (ev.part_id.as_deref(), ev.midi_pitch) else {
                        continue;
                    };
                    let Ok((channel, key)) = self.resolve_part_note(part_id, pitch) else {
                        continue;
                    };
                    timed.push(TimedEvent {
                        at_frame,
                        action: TimedAction::NoteOn {
                            channel,
                            key,
                            velocity: note_velocity(ev.level),
                            duration_frames: ms_to_frames(ev.duration_ms.unwrap_or(500) as f64).max(1),
                        },
                    });
                    // Note coulée : la hauteur glisse vers chaque note suivante, par paliers.
                    let mut prev = 0.0_f32;
                    for g in &ev.glides {
                        let from = at_frame + ms_to_frames(g.offset_ms);
                        let len = ms_to_frames(GLIDE_MS).max(GLIDE_STEPS);
                        for k in 1..=GLIDE_STEPS {
                            timed.push(TimedEvent {
                                at_frame: from + len * k / GLIDE_STEPS,
                                action: TimedAction::PitchBend {
                                    channel,
                                    semitones: prev + (g.semitones - prev) * k as f32 / GLIDE_STEPS as f32,
                                },
                            });
                        }
                        prev = g.semitones;
                    }
                }
            }
        }
        if timed.is_empty() {
            return Ok(());
        }
        self.send(AudioCommand::Schedule(timed))
    }

    pub fn clear_scheduled(&self) -> Result<(), String> {
        self.send(AudioCommand::ClearScheduled)
    }

    /// Joue simultanément l'accord de départ des voix actives sur la mesure sélectionnée :
    /// - Si au moins une voix est en `Solo` : seules les voix `Solo` sont jouées.
    /// - Sinon : toutes les voix sauf `Mute` sont jouées, avec un léger retrait de vélocité
    ///   sur les voix `Normal` si au moins une voix est en `Focus`.
    pub fn play_starting_chord(
        &self,
        notes: &[StartingChordNote],
        duration_ms: Option<u32>,
    ) -> Result<(), String> {
        let duration = duration_ms.unwrap_or(DEFAULT_CHORD_DURATION_MS);
        let commands: Vec<AudioCommand> = {
            let state = self
                .mixer_state
                .lock()
                .map_err(|_| "Verrou mixer audio corrompu".to_string())?;

            let has_solo = state.parts.iter().any(|p| p.mix_mode == MixMode::Solo);
            let has_focus = state.parts.iter().any(|p| p.mix_mode == MixMode::Focus);

            let mut batch = Vec::with_capacity(notes.len());
            for note in notes {
                if let Some(part) = state.parts.iter().find(|p| p.part_id == note.part_id) {
                    let is_active = if has_solo {
                        part.mix_mode == MixMode::Solo
                    } else {
                        part.mix_mode != MixMode::Mute
                    };

                    let part_vol = part.volume.clamp(0.0, 1.0);
                    if !is_active || part_vol <= 0.01 {
                        continue;
                    }

                    let base_velocity =
                        if !has_solo && has_focus && part.mix_mode == MixMode::Normal {
                            VELOCITY_CHORD_BACKGROUND
                        } else {
                            VELOCITY_CHORD_PRIMARY
                        };
                    let velocity = ((base_velocity as f32) * part_vol)
                        .round()
                        .clamp(1.0, 127.0) as i32;

                    let shifted = shift_midi_pitch(
                        note.midi_pitch,
                        part.octave_offset,
                        state.transposition_semitones,
                    );

                    batch.push(AudioCommand::NoteOn {
                        channel: part.midi_channel as i32,
                        key: shifted,
                        velocity,
                        duration_ms: Some(duration),
                    });
                } else {
                    let shifted =
                        shift_midi_pitch(note.midi_pitch, 0, state.transposition_semitones);
                    batch.push(AudioCommand::NoteOn {
                        channel: 0,
                        key: shifted,
                        velocity: VELOCITY_CHORD_PRIMARY,
                        duration_ms: Some(duration),
                    });
                }
            }
            batch
        };

        for cmd in commands {
            self.send(cmd)?;
        }
        Ok(())
    }

    fn resolve_part_note(&self, part_id: &str, midi_pitch: u8) -> Result<(i32, i32), String> {
        let state = self
            .mixer_state
            .lock()
            .map_err(|_| "Verrou mixer audio corrompu".to_string())?;

        if let Some(part) = state.parts.iter().find(|p| p.part_id == part_id) {
            let shifted =
                shift_midi_pitch(midi_pitch, part.octave_offset, state.transposition_semitones);
            Ok((part.midi_channel as i32, shifted))
        } else {
            let shifted = shift_midi_pitch(midi_pitch, 0, state.transposition_semitones);
            Ok((0, shifted))
        }
    }

    fn apply_cc7_mix(&self, parts: &[PartConfig]) -> Result<(), String> {
        let has_solo = parts.iter().any(|p| p.mix_mode == MixMode::Solo);
        let has_focus = parts.iter().any(|p| p.mix_mode == MixMode::Focus);

        for part in parts {
            let base = compute_cc7_volume(part.mix_mode, has_solo, has_focus);
            let scaled = ((base as f32) * part.volume.clamp(0.0, 1.0))
                .round()
                .clamp(0.0, 127.0) as i32;
            self.send(AudioCommand::MidiMessage {
                channel: part.midi_channel as i32,
                command: MIDI_CC_COMMAND,
                data1: MIDI_CC_VOLUME,
                data2: scaled,
            })?;
        }
        self.apply_voice_gains(parts)
    }

    fn send(&self, cmd: AudioCommand) -> Result<(), String> {
        self.tx
            .send(cmd)
            .map_err(|err| format!("Canal audio fermé : {err}"))
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Gain de chaque piste chantée : même règle En avant / Solo / Égal / Muet que le volume des
/// instruments, multipliée par le volume du pupitre.
fn voice_gains(ids: &[String], parts: &[PartConfig]) -> Vec<f32> {
    let has_solo = parts.iter().any(|p| p.mix_mode == MixMode::Solo);
    let has_focus = parts.iter().any(|p| p.mix_mode == MixMode::Focus);
    ids.iter()
        .map(|id| match parts.iter().find(|p| &p.part_id == id) {
            Some(p) => compute_cc7_volume(p.mix_mode, has_solo, has_focus) as f32 / 127.0 * p.volume.clamp(0.0, 1.0),
            None => VOLUME_NORMAL as f32 / 127.0,
        })
        .collect()
}

/// Lecteur des pistes chantées dans le callback temps réel (rééchantillonnage linéaire vers la
/// fréquence du périphérique, fondus d'entrée et de sortie, gains lissés).
#[derive(Default)]
struct VoicePlayer {
    set: Option<Box<VoiceSet>>,
    gains: Vec<f32>,
    current: Vec<f32>,
    pos: f64,
    end: f64,
    active: bool,
    env: f32,
    env_target: f32,
}

impl VoicePlayer {
    fn start(&mut self, from: u64, len: u64) {
        if self.set.is_none() {
            return;
        }
        self.pos = from as f64;
        self.end = (from + len) as f64;
        if !self.active {
            self.env = 0.0;
        }
        self.active = true;
        self.env_target = 1.0;
    }

    fn stop(&mut self) {
        self.env_target = 0.0;
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32], device_rate: u32) {
        let Some(set) = self.set.as_ref() else { return };
        if !self.active {
            return;
        }
        let n = set.tracks.len();
        if self.current.len() != n {
            self.current = vec![0.0; n];
        }
        for k in 0..n {
            let target = self.gains.get(k).copied().unwrap_or(0.8);
            self.current[k] += (target - self.current[k]) * 0.3;
        }
        let step = set.sample_rate as f64 / device_rate.max(8000) as f64;
        let fade = 1.0 / VOICE_FADE_FRAMES;
        for i in 0..left.len() {
            if self.pos >= self.end {
                self.env_target = 0.0;
            }
            if self.env < self.env_target {
                self.env = (self.env + fade).min(self.env_target);
            } else if self.env > self.env_target {
                self.env = (self.env - fade).max(self.env_target);
            }
            if self.env <= 0.0 && self.env_target <= 0.0 {
                self.active = false;
                break;
            }
            let idx = self.pos as usize;
            let frac = (self.pos - idx as f64) as f32;
            let (mut l, mut r) = (0.0f32, 0.0f32);
            for (k, t) in set.tracks.iter().enumerate() {
                if idx + 1 >= t.len() {
                    continue;
                }
                let s = (t[idx] as f32 * (1.0 - frac) + t[idx + 1] as f32 * frac) / 32768.0;
                let g = self.current[k] * VOICE_MASTER;
                l += s * g * set.pans[k].0;
                r += s * g * set.pans[k].1;
            }
            left[i] += l * self.env;
            right[i] += r * self.env;
            self.pos += step;
        }
    }
}

fn shift_midi_pitch(midi_pitch: u8, octave_offset: i8, transposition_semitones: i8) -> i32 {
    (midi_pitch as i32 + (octave_offset as i32 * 12) + transposition_semitones as i32).clamp(0, 127)
}

fn compute_cc7_volume(mode: MixMode, has_solo: bool, has_focus: bool) -> i32 {
    if has_solo {
        if mode == MixMode::Solo {
            VOLUME_SOLO_OR_FOCUS
        } else {
            VOLUME_MUTE
        }
    } else if has_focus {
        match mode {
            MixMode::Focus => VOLUME_SOLO_OR_FOCUS,
            MixMode::Normal => VOLUME_BACKGROUND_ON_FOCUS,
            MixMode::Mute => VOLUME_MUTE,
            MixMode::Solo => VOLUME_SOLO_OR_FOCUS,
        }
    } else {
        match mode {
            MixMode::Normal => VOLUME_NORMAL,
            MixMode::Mute => VOLUME_MUTE,
            MixMode::Solo | MixMode::Focus => VOLUME_SOLO_OR_FOCUS,
        }
    }
}

// ============================================================================
// Synthétiseur polyphonique Rust intégré (zéro allocation, actif sans .sf2)
// ============================================================================

const MAX_HARMONICS: usize = 8;

#[derive(Debug, Clone, Copy, Default)]
struct FallbackVoice {
    active: bool,
    releasing: bool,
    channel: usize,
    key: i32,
    program: u8,
    velocity: f32,
    phase: f32,
    phase_detune_lo: f32,
    phase_detune_hi: f32,
    phase_sub: f32,
    lfo_phase: f32,
    phase_inc: f32,
    harm_amps: [f32; MAX_HARMONICS],
    env: f32,
    age_samples: u32,
    fast_release: bool,
}

fn gaussian_formant(freq_hz: f32, center_hz: f32, width_hz: f32) -> f32 {
    let d = (freq_hz - center_hz) / width_hz;
    (-0.5 * d * d).exp()
}

/// Calcule les amplitudes des 8 premières harmoniques selon le programme GM et la hauteur de la note,
/// afin que Piano (0), Orgue (19), Chœur Aah (52), Voix Ooh (53) et Cordes (48) aient chacun
/// une identité sonore immédiatement reconnaissable.
fn compute_program_harmonics(program: u8, base_freq: f32) -> [f32; MAX_HARMONICS] {
    let mut amps = [0.0_f32; MAX_HARMONICS];

    match program {
        19 => {
            // Orgue d'église : jeux 8', 4', 2⅔', 2', 1⅗' et plein-jeu équilibré
            amps = [0.54, 0.36, 0.19, 0.24, 0.09, 0.08, 0.04, 0.09];
        }
        52 => {
            // Chœur Aah (voyelle ouverte /a/ : formants F1=730 Hz, F2=1150 Hz, F3=2550 Hz)
            for k in 0..MAX_HARMONICS {
                let fk = base_freq * ((k + 1) as f32);
                if fk > 6500.0 {
                    continue;
                }
                let f1 = gaussian_formant(fk, 730.0, 145.0);
                let f2 = 0.90 * gaussian_formant(fk, 1150.0, 210.0);
                let f3 = 0.42 * gaussian_formant(fk, 2550.0, 360.0);
                let base_fund = if k == 0 { 0.30 } else { 0.04 / ((k + 1) as f32) };
                amps[k] = base_fund + (f1 + f2 + f3) / (1.0 + 0.14 * (k as f32));
            }
        }
        53 => {
            // Voix Ooh (voyelle fermée /u/ : formants F1=310 Hz, F2=700 Hz, très douce et ronde)
            for k in 0..MAX_HARMONICS {
                let fk = base_freq * ((k + 1) as f32);
                if fk > 2200.0 {
                    continue;
                }
                let f1 = gaussian_formant(fk, 310.0, 110.0);
                let f2 = 0.42 * gaussian_formant(fk, 700.0, 150.0);
                let low_pass = (1.0 / (1.0 + (fk / 900.0).powi(3))).min(1.0);
                let base_fund = if k == 0 { 0.72 } else { 0.02 };
                amps[k] = (base_fund + f1 + f2) * low_pass;
            }
        }
        48 => {
            // Ensemble de cordes (spectre riche type archet en dents de scie adoucies)
            for k in 0..MAX_HARMONICS {
                let n = (k + 1) as f32;
                let fk = base_freq * n;
                if fk > 7000.0 {
                    continue;
                }
                let tilt = 1.0 / (n.powf(0.85));
                let body = 1.0 + 0.25 * gaussian_formant(fk, 500.0, 220.0);
                amps[k] = tilt * body;
            }
        }
        _ => {
            // Piano acoustique (spectre équilibré à l'attaque, atténuation progressive des aigus en rendu)
            amps = [0.62, 0.40, 0.26, 0.18, 0.12, 0.08, 0.05, 0.03];
        }
    }

    // Normalisation d'énergie pour conserver un niveau sonore homogène entre tous les instruments.
    let norm = amps.iter().map(|a| a * a).sum::<f32>().sqrt().max(0.001);
    for a in &mut amps {
        *a /= norm;
    }
    amps
}

struct FallbackSynth {
    sample_rate: f32,
    voices: [FallbackVoice; MAX_FALLBACK_VOICES],
    channel_volumes: [f32; 16],
    smoothed_channel_volumes: [f32; 16],
    channel_programs: [u8; 16],
    /// Rapport de fréquence du glissé de chaque canal (1 = hauteur écrite).
    channel_bend: [f32; 16],
}

impl FallbackSynth {
    fn new(sample_rate: u32) -> Self {
        let default_vol = VOLUME_NORMAL as f32 / 127.0;
        Self {
            sample_rate: (sample_rate.max(8000)) as f32,
            voices: [FallbackVoice::default(); MAX_FALLBACK_VOICES],
            channel_volumes: [default_vol; 16],
            smoothed_channel_volumes: [default_vol; 16],
            channel_programs: [0; 16],
            channel_bend: [1.0; 16],
        }
    }

    fn note_on(&mut self, channel: i32, key: i32, velocity: i32) {
        let ch = (channel.clamp(0, 15)) as usize;
        let freq = 440.0 * 2.0_f32.powf((key as f32 - 69.0) / 12.0);
        let phase_inc = TAU * freq / self.sample_rate;
        let vel = (velocity.clamp(1, 127) as f32) / 127.0;
        let program = self.channel_programs[ch];
        let harm_amps = compute_program_harmonics(program, freq);

        // Si la même note sonne encore (ou termine son relâchement) sur ce canal, on la bascule
        // en extinction rapide douce (~8 ms) AU LIEU d'écraser son slot brutalement (évite tout clic).
        for voice in &mut self.voices {
            if voice.active && voice.channel == ch && voice.key == key {
                voice.releasing = true;
                voice.fast_release = true;
            }
        }

        // Alloue un slot libre, ou à défaut la voix la plus silencieuse (en priorité en cours de relâchement).
        let slot_idx = self
            .voices
            .iter()
            .position(|v| !v.active)
            .or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.releasing)
                    .min_by(|(_, a), (_, b)| {
                        a.env
                            .partial_cmp(&b.env)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i)
            })
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        a.env
                            .partial_cmp(&b.env)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            });

        self.voices[slot_idx] = FallbackVoice {
            active: true,
            releasing: false,
            channel: ch,
            key,
            program,
            velocity: vel,
            phase: 0.0,
            phase_detune_lo: 1.7,
            phase_detune_hi: 3.9,
            phase_sub: 0.0,
            lfo_phase: 0.0,
            phase_inc,
            harm_amps,
            env: 0.0,
            age_samples: 0,
            fast_release: false,
        };
    }

    fn note_off(&mut self, channel: i32, key: i32) {
        let ch = (channel.clamp(0, 15)) as usize;
        for voice in &mut self.voices {
            if voice.active && voice.channel == ch && voice.key == key {
                voice.releasing = true;
            }
        }
    }

    fn note_off_all(&mut self, immediate: bool) {
        for voice in &mut self.voices {
            if voice.active {
                voice.releasing = true;
                voice.fast_release = immediate;
            }
        }
    }

    fn process_midi_message(&mut self, channel: i32, command: i32, data1: i32, data2: i32) {
        let ch = (channel.clamp(0, 15)) as usize;
        if command == MIDI_CC_COMMAND && data1 == MIDI_CC_VOLUME {
            self.channel_volumes[ch] = (data2.clamp(0, 127) as f32) / 127.0;
        } else if command == MIDI_PITCH_BEND {
            let value = (data2.clamp(0, 127) << 7) | data1.clamp(0, 127);
            let semitones = (value - 8192) as f32 / 8191.0 * GLIDE_RANGE_SEMITONES as f32;
            self.channel_bend[ch] = 2.0_f32.powf(semitones / 12.0);
        } else if command == MIDI_PROGRAM_CHANGE {
            // Applique le nouveau programme aux prochaines notes sans perturber la forme d'onde en cours (zéro clic).
            self.channel_programs[ch] = data1.clamp(0, 127) as u8;
        }
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.fill(0.0);
        right.fill(0.0);

        let sr = self.sample_rate;
        let fast_release = (-1.0 / (0.008 * sr)).exp();
        let vol_smooth = 1.0 - (-1.0 / (0.008 * sr)).exp();

        // Lisse les volumes de canal sur le bloc courant (évite tout clic lors d'un Solo/Focus/Mute).
        let mut ch_vol_start = self.smoothed_channel_volumes;
        let mut ch_vol_step = [0.0_f32; 16];
        let n_frames = left.len().max(1) as f32;
        for ch in 0..16 {
            let target = self.channel_volumes[ch];
            let mut cur = self.smoothed_channel_volumes[ch];
            if (target - cur).abs() < 1e-5 {
                cur = target;
                ch_vol_start[ch] = target;
                ch_vol_step[ch] = 0.0;
            } else {
                let end = cur + (target - cur) * (1.0 - (1.0 - vol_smooth).powf(n_frames));
                ch_vol_start[ch] = cur;
                ch_vol_step[ch] = (end - cur) / n_frames;
                cur = end;
            }
            self.smoothed_channel_volumes[ch] = cur;
        }

        for voice in &mut self.voices {
            if !voice.active {
                continue;
            }

            let prog = voice.program;

            let (attack_sec, release_sec, lfo_hz, lfo_depth, detune_ratio, sustain_level) =
                match prog {
                    19 => (0.018_f32, 0.065_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.88_f32), // Orgue
                    52 => (0.070, 0.16, 5.3, 0.0055, 0.0028, 0.86),                    // Chœur Aah
                    53 => (0.090, 0.18, 4.9, 0.0042, 0.0020, 0.88),                    // Voix Ooh
                    48 => (0.125, 0.24, 5.8, 0.0048, 0.0042, 0.85),                    // Cordes
                    _ => (0.005, 0.085, 0.0, 0.0, 0.0011, 0.06),                       // Piano
                };

            let attack_samples = (attack_sec * sr).max(1.0) as u32;
            let is_piano = prog != 19 && prog != 52 && prog != 53 && prog != 48;
            let attack_target = if is_piano { 1.0 } else { sustain_level };
            let attack_step = attack_target / (attack_samples as f32);
            let normal_release = (-1.0 / (release_sec * sr)).exp();
            let lfo_inc = TAU * lfo_hz / sr;
            // Décroissance pianistique naturelle (plus longue dans le grave, plus courte dans l'aigu).
            let piano_decay_sec = (1.15 - (voice.key.clamp(36, 96) as f32 - 36.0) * 0.012).max(0.32);
            let piano_decay = (-1.0 / (piano_decay_sec * sr)).exp();
            let sustain_smooth = (-1.0 / (0.025 * sr)).exp();
            let bend = self.channel_bend[voice.channel];
            let mut ch_vol = ch_vol_start[voice.channel];
            let vol_inc = ch_vol_step[voice.channel];

            for i in 0..left.len() {
                if !voice.active {
                    break;
                }

                if voice.releasing {
                    voice.env *= if voice.fast_release {
                        fast_release
                    } else {
                        normal_release
                    };
                    if voice.env < 0.0002 {
                        voice.active = false;
                        break;
                    }
                } else if voice.age_samples < attack_samples {
                    voice.env = (voice.env + attack_step).min(attack_target);
                } else if is_piano {
                    voice.env = sustain_level + (voice.env - sustain_level) * piano_decay;
                } else {
                    // Convergence continue sans aucun saut de niveau.
                    voice.env = sustain_level + (voice.env - sustain_level) * sustain_smooth;
                }

                // Vibrato progressif (chœur / cordes)
                let vib_mod = if lfo_depth > 0.0 {
                    let vib_ramp = (voice.age_samples as f32 / (0.16 * sr)).min(1.0);
                    1.0 + lfo_depth * vib_ramp * voice.lfo_phase.sin()
                } else {
                    1.0
                };

                let p = voice.phase;
                let sample_core = match prog {
                    19 => {
                        // Orgue d'église : jeux d'harmoniques + bourdon 16' (sous-octave douce)
                        let mut sum = 0.20 * voice.phase_sub.sin();
                        for (k, &amp) in voice.harm_amps.iter().enumerate() {
                            if amp > 0.001 {
                                sum += amp * (((k + 1) as f32) * p).sin();
                            }
                        }
                        sum * 0.85
                    }
                    52 | 53 => {
                        // Chœur Aah / Voix Ooh : synthèse formantique + léger effet chœur (2 voix décalées)
                        let mut sum_main = 0.0_f32;
                        for (k, &amp) in voice.harm_amps.iter().enumerate() {
                            if amp > 0.001 {
                                sum_main += amp * (((k + 1) as f32) * p).sin();
                            }
                        }
                        let ensemble = 0.5
                            * (voice.harm_amps[0] * voice.phase_detune_lo.sin()
                                + voice.harm_amps[1] * (2.0 * voice.phase_detune_lo).sin()
                                + voice.harm_amps[0] * voice.phase_detune_hi.sin()
                                + voice.harm_amps[1] * (2.0 * voice.phase_detune_hi).sin());
                        0.76 * sum_main + 0.24 * ensemble
                    }
                    48 => {
                        // Ensemble de cordes : 3 voix désaccordées riches en harmoniques (dents de scie douces)
                        let mut sum = 0.0_f32;
                        let p_lo = voice.phase_detune_lo;
                        let p_hi = voice.phase_detune_hi;
                        for (k, &amp) in voice.harm_amps.iter().enumerate() {
                            if amp > 0.001 {
                                let n = (k + 1) as f32;
                                sum += amp
                                    * (0.44 * (n * p).sin()
                                        + 0.28 * (n * p_lo).sin()
                                        + 0.28 * (n * p_hi).sin());
                            }
                        }
                        sum * 0.92
                    }
                    _ => {
                        // Piano acoustique : brillance d'attaque qui s'adoucit + double corde subtile (sans clic numérique)
                        let t_sec = (voice.age_samples as f32) / sr;
                        let brightness = (-t_sec / 0.22).exp().clamp(0.15, 1.0);
                        let mut sum = 0.0_f32;
                        for (k, &amp) in voice.harm_amps.iter().enumerate() {
                            if amp > 0.001 {
                                let n = (k + 1) as f32;
                                let dyn_amp = if k == 0 {
                                    amp
                                } else {
                                    amp * (0.20 + 0.80 * brightness.powf(0.6 + 0.35 * (k as f32)))
                                };
                                sum += dyn_amp * (n * p).sin();
                            }
                        }
                        let second_string = 0.16
                            * (voice.harm_amps[0] * voice.phase_detune_hi.sin()
                                + 0.45 * voice.harm_amps[1] * (2.0 * voice.phase_detune_hi).sin());
                        0.88 * sum + second_string
                    }
                };

                let sample = sample_core * voice.env * voice.velocity * ch_vol * 0.28;
                left[i] += sample;
                right[i] += sample;
                ch_vol += vol_inc;

                let inc = voice.phase_inc * vib_mod * bend;
                voice.phase += inc;
                if voice.phase >= TAU {
                    voice.phase -= TAU;
                }
                if detune_ratio > 0.0 {
                    voice.phase_detune_lo += inc * (1.0 - detune_ratio);
                    if voice.phase_detune_lo >= TAU {
                        voice.phase_detune_lo -= TAU;
                    }
                    voice.phase_detune_hi += inc * (1.0 + detune_ratio);
                    if voice.phase_detune_hi >= TAU {
                        voice.phase_detune_hi -= TAU;
                    }
                }
                if prog == 19 {
                    voice.phase_sub += inc * 0.5;
                    if voice.phase_sub >= TAU {
                        voice.phase_sub -= TAU;
                    }
                }
                if lfo_inc > 0.0 {
                    voice.lfo_phase += lfo_inc;
                    if voice.lfo_phase >= TAU {
                        voice.lfo_phase -= TAU;
                    }
                }
                voice.age_samples = voice.age_samples.saturating_add(1);
            }
        }

        // Limiteur doux pour éviter toute saturation sur les accords choraux.
        for i in 0..left.len() {
            left[i] = left[i].tanh();
            right[i] = right[i].tanh();
        }
    }
}

/// État possédé exclusivement par le callback temps réel `cpal` (zéro Mutex).
struct AudioCallbackState {
    rx: Receiver<AudioCommand>,
    sample_rate: u32,
    channels: usize,
    synthesizer: Option<Synthesizer>,
    fallback: FallbackSynth,
    scheduled_note_offs: Vec<ScheduledNoteOff>,
    /// Événements planifiés, triés par `at_frame` croissant.
    pending: Vec<TimedEvent>,
    clicks: Vec<ClickVoice>,
    voices: VoicePlayer,
    /// Position absolue (frames) du prochain échantillon rendu.
    frame_clock: u64,
    clock: Option<Arc<AudioClock>>,
    left_chunk: [f32; RENDER_CHUNK_FRAMES],
    right_chunk: [f32; RENDER_CHUNK_FRAMES],
    /// Canaux décalés par une note coulée.
    bent: [bool; 16],
    /// Plage du glissé déjà réglée sur le canal (banque de sons courante).
    bend_range_set: [bool; 16],
}

impl AudioCallbackState {
    fn new(rx: Receiver<AudioCommand>, sample_rate: u32, channels: usize) -> Self {
        Self {
            rx,
            sample_rate,
            channels: channels.max(1),
            synthesizer: None,
            fallback: FallbackSynth::new(sample_rate),
            scheduled_note_offs: Vec::with_capacity(64),
            pending: Vec::with_capacity(256),
            clicks: Vec::with_capacity(MAX_CLICK_VOICES),
            voices: VoicePlayer::default(),
            frame_clock: 0,
            clock: None,
            left_chunk: [0.0; RENDER_CHUNK_FRAMES],
            right_chunk: [0.0; RENDER_CHUNK_FRAMES],
            bent: [false; 16],
            bend_range_set: [false; 16],
        }
    }

    /// Décale la hauteur d'un canal (glissé d'une note coulée), sur ±12 demi-tons.
    fn pitch_bend(&mut self, channel: i32, semitones: f32) {
        let ch = channel.clamp(0, 15) as usize;
        if !self.bend_range_set[ch] {
            // Plage du glissé : RPN 0 = 12 demi-tons.
            for (cc, v) in [(101, 0), (100, 0), (6, GLIDE_RANGE_SEMITONES), (38, 0)] {
                if let Some(synth) = self.synthesizer.as_mut() {
                    synth.process_midi_message(channel, MIDI_CC_COMMAND, cc, v);
                }
            }
            self.bend_range_set[ch] = true;
        }
        let value = (8192.0 + semitones / GLIDE_RANGE_SEMITONES as f32 * 8191.0).round().clamp(0.0, 16383.0) as i32;
        if let Some(synth) = self.synthesizer.as_mut() {
            synth.process_midi_message(channel, MIDI_PITCH_BEND, value & 0x7F, value >> 7);
        } else {
            self.fallback.process_midi_message(channel, MIDI_PITCH_BEND, value & 0x7F, value >> 7);
        }
        self.bent[ch] = value != 8192;
    }

    fn note_on_now(&mut self, channel: i32, key: i32, velocity: i32, duration_frames: Option<u64>) {
        // Une note coulée a laissé le canal décalé : il revient à sa hauteur avant l'attaque.
        if self.bent[channel.clamp(0, 15) as usize] {
            self.pitch_bend(channel, 0.0);
        }
        if let Some(synth) = self.synthesizer.as_mut() {
            synth.note_on(channel, key, velocity);
        } else {
            self.fallback.note_on(channel, key, velocity);
        }
        self.scheduled_note_offs
            .retain(|entry| !(entry.channel == channel && entry.key == key));
        if let Some(remaining_samples) = duration_frames {
            self.scheduled_note_offs.push(ScheduledNoteOff {
                channel,
                key,
                remaining_samples: remaining_samples.max(1),
            });
        }
    }

    fn start_click(&mut self, accent: bool, level: f32, sound: ClickSound) {
        if level <= 0.001 {
            return;
        }
        let sr = self.sample_rate.max(8000) as f32;
        // (fréquence, 2e partiel ×, poids du 2e partiel, part de bruit, constante de temps en s)
        let (freq, ratio2, mix2, noise, tau) = match sound {
            ClickSound::Beep => (if accent { 2093.0 } else { 1568.0 }, 1.0, 0.0, 0.0, 0.012),
            ClickSound::Wood => (if accent { 1320.0 } else { 990.0 }, 1.58, 0.55, 0.12, 0.007),
            ClickSound::Tick => (if accent { 3400.0 } else { 2600.0 }, 1.0, 0.0, 0.8, 0.0035),
        };
        let voice = ClickVoice {
            phase: 0.0,
            phase_inc: TAU * freq / sr,
            phase2: 0.0,
            phase_inc2: TAU * freq * ratio2 / sr,
            mix2,
            noise,
            rng: 0x9E37_79B9 ^ (self.frame_clock as u32),
            amp: CLICK_LEVEL * level * if accent { 1.0 } else { 0.72 },
            decay: (-1.0 / (tau * sr)).exp(),
            remaining: (0.06 * sr) as u32,
        };
        if self.clicks.len() >= MAX_CLICK_VOICES {
            self.clicks.remove(0);
        }
        self.clicks.push(voice);
    }

    /// Déclenche les événements planifiés dont l'échéance est atteinte.
    fn fire_due_events(&mut self) {
        let mut due = 0usize;
        while due < self.pending.len() && self.pending[due].at_frame <= self.frame_clock {
            due += 1;
        }
        if due == 0 {
            return;
        }
        // Parcours en place (aucune allocation dans le callback temps réel).
        for k in 0..due {
            let ev = self.pending[k];
            match ev.action {
                TimedAction::NoteOn {
                    channel,
                    key,
                    velocity,
                    duration_frames,
                } => self.note_on_now(channel, key, velocity, Some(duration_frames)),
                TimedAction::Click { accent, level, sound } => self.start_click(accent, level, sound),
                TimedAction::VoiceStart { from_frame, len_frames } => self.voices.start(from_frame, len_frames),
                TimedAction::VoiceStop => self.voices.stop(),
                TimedAction::PitchBend { channel, semitones } => self.pitch_bend(channel, semitones),
            }
        }
        self.pending.drain(..due);
    }

    fn render_clicks(&mut self, frames: usize) {
        if self.clicks.is_empty() {
            return;
        }
        for click in &mut self.clicks {
            let n = frames.min(click.remaining as usize);
            for i in 0..n {
                let tone =
                    (click.phase.sin() + click.mix2 * click.phase2.sin()) / (1.0 + click.mix2);
                // Bruit blanc (générateur xorshift, sans allocation).
                click.rng ^= click.rng << 13;
                click.rng ^= click.rng >> 17;
                click.rng ^= click.rng << 5;
                let white = (click.rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
                let v = (tone * (1.0 - click.noise) + white * click.noise) * click.amp;
                self.left_chunk[i] += v;
                self.right_chunk[i] += v;
                click.phase += click.phase_inc;
                if click.phase > TAU {
                    click.phase -= TAU;
                }
                click.phase2 += click.phase_inc2;
                if click.phase2 > TAU {
                    click.phase2 -= TAU;
                }
                click.amp *= click.decay;
            }
            click.remaining -= n as u32;
        }
        self.clicks.retain(|c| c.remaining > 0 && c.amp > 1e-4);
    }

    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                AudioCommand::LoadSoundFont(path) => {
                    match load_synthesizer(&path, self.sample_rate) {
                        Ok(mut synth) => {
                            // Nouvelle banque : plage du glissé à régler de nouveau, hauteur au repos.
                            self.bend_range_set = [false; 16];
                            self.bent = [false; 16];
                            // Réapplique les volumes CC 7 et programmes GM déjà connus sur le SoundFont.
                            for ch in 0..16 {
                                let vol = (self.fallback.channel_volumes[ch] * 127.0).round() as i32;
                                let prog = self.fallback.channel_programs[ch] as i32;
                                synth.process_midi_message(ch as i32, MIDI_PROGRAM_CHANGE, prog, 0);
                                synth.process_midi_message(
                                    ch as i32,
                                    MIDI_CC_COMMAND,
                                    MIDI_CC_VOLUME,
                                    vol,
                                );
                            }
                            self.synthesizer = Some(synth);
                            self.fallback.note_off_all(true);
                            self.scheduled_note_offs.clear();
                            log::info!("SoundFont chargé : {}", path.display());
                        }
                        Err(err) => {
                            log::error!(
                                "Impossible de charger le SoundFont {}: {err}",
                                path.display()
                            );
                        }
                    }
                }
                AudioCommand::NoteOn {
                    channel,
                    key,
                    velocity,
                    duration_ms,
                } => {
                    let frames = duration_ms
                        .map(|ms| (ms as u64).saturating_mul(self.sample_rate as u64) / 1000);
                    self.note_on_now(channel, key, velocity, frames);
                }
                AudioCommand::UnloadSoundFont => {
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.note_off_all(true);
                    }
                    self.synthesizer = None;
                    self.scheduled_note_offs.clear();
                }
                AudioCommand::Schedule(events) => {
                    self.pending.extend(events);
                    self.pending.sort_unstable_by_key(|e| e.at_frame);
                }
                AudioCommand::ClearScheduled => {
                    self.pending.clear();
                }
                AudioCommand::LoadVoices(set) => {
                    self.voices.active = false;
                    self.voices.current.clear();
                    self.voices.set = Some(set);
                }
                AudioCommand::UnloadVoices => {
                    self.voices.active = false;
                    self.voices.set = None;
                }
                AudioCommand::SetVoiceGains(g) => {
                    self.voices.gains = g;
                }
                AudioCommand::NoteOff { channel, key } => {
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.note_off(channel, key);
                    } else {
                        self.fallback.note_off(channel, key);
                    }
                    self.scheduled_note_offs
                        .retain(|entry| !(entry.channel == channel && entry.key == key));
                }
                AudioCommand::NoteOffAll { immediate } => {
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.note_off_all(immediate);
                    } else {
                        self.fallback.note_off_all(immediate);
                    }
                    self.scheduled_note_offs.clear();
                    self.pending.clear();
                    self.voices.stop();
                    if immediate {
                        self.clicks.clear();
                    }
                }
                AudioCommand::MidiMessage {
                    channel,
                    command,
                    data1,
                    data2,
                } => {
                    self.fallback
                        .process_midi_message(channel, command, data1, data2);
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.process_midi_message(channel, command, data1, data2);
                    }
                }
            }
        }
    }

    fn advance_scheduled_note_offs(&mut self, frames: usize) {
        let elapsed = frames as u64;
        let mut idx = 0;
        while idx < self.scheduled_note_offs.len() {
            let entry = &mut self.scheduled_note_offs[idx];
            if entry.remaining_samples <= elapsed {
                let expired = self.scheduled_note_offs.swap_remove(idx);
                if let Some(synth) = self.synthesizer.as_mut() {
                    synth.note_off(expired.channel, expired.key);
                } else {
                    self.fallback.note_off(expired.channel, expired.key);
                }
            } else {
                entry.remaining_samples -= elapsed;
                idx += 1;
            }
        }
    }

    fn render_buffer<T>(&mut self, output: &mut [T])
    where
        T: SizedSample + FromSample<f32>,
    {
        if let Some(clock) = self.clock.as_ref() {
            clock.nanos.store(clock.now_nanos(), Ordering::Release);
            clock.frames.store(self.frame_clock, Ordering::Release);
        }
        self.drain_commands();

        let total_frames = output.len() / self.channels;
        let mut frame_offset = 0;

        while frame_offset < total_frames {
            self.fire_due_events();
            let mut chunk_frames = (total_frames - frame_offset).min(RENDER_CHUNK_FRAMES);
            // Découpe le rendu à l'échantillon exact du prochain événement planifié.
            if let Some(next) = self.pending.first() {
                let until_next = next.at_frame.saturating_sub(self.frame_clock) as usize;
                if until_next > 0 {
                    chunk_frames = chunk_frames.min(until_next);
                }
            }

            if let Some(synth) = self.synthesizer.as_mut() {
                synth.render(
                    &mut self.left_chunk[..chunk_frames],
                    &mut self.right_chunk[..chunk_frames],
                );
            } else {
                self.fallback.render(
                    &mut self.left_chunk[..chunk_frames],
                    &mut self.right_chunk[..chunk_frames],
                );
            }
            self.render_clicks(chunk_frames);
            let sr = self.sample_rate;
            self.voices.render(&mut self.left_chunk[..chunk_frames], &mut self.right_chunk[..chunk_frames], sr);

            for frame_idx in 0..chunk_frames {
                let left = self.left_chunk[frame_idx].clamp(-1.0, 1.0);
                let right = self.right_chunk[frame_idx].clamp(-1.0, 1.0);
                let base = (frame_offset + frame_idx) * self.channels;

                if self.channels == 1 {
                    let mono = (left + right) * 0.5;
                    output[base] = T::from_sample(mono);
                } else {
                    output[base] = T::from_sample(left);
                    output[base + 1] = T::from_sample(right);
                    for extra_ch in 2..self.channels {
                        output[base + extra_ch] = T::from_sample(0.0);
                    }
                }
            }

            self.advance_scheduled_note_offs(chunk_frames);
            self.frame_clock += chunk_frames as u64;
            frame_offset += chunk_frames;
        }
    }
}

fn load_synthesizer(path: &PathBuf, sample_rate: u32) -> Result<Synthesizer, String> {
    let mut file = File::open(path).map_err(|err| format!("Ouverture SoundFont : {err}"))?;
    let sound_font =
        Arc::new(SoundFont::new(&mut file).map_err(|err| format!("Lecture SoundFont : {err}"))?);
    let settings = SynthesizerSettings::new(sample_rate as i32);
    Synthesizer::new(&sound_font, &settings)
        .map_err(|err| format!("Initialisation rustysynth : {err}"))
}

fn run_audio_thread(rx: Receiver<AudioCommand>, clock: Arc<AudioClock>) {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        log::warn!("Aucun périphérique de sortie audio disponible ; moteur en mode silencieux.");
        while rx.recv().is_ok() {}
        return;
    };

    let supported_config = match device.default_output_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            log::warn!("Configuration audio par défaut indisponible ({err}) ; mode silencieux.");
            while rx.recv().is_ok() {}
            return;
        }
    };

    let sample_format = supported_config.sample_format();
    let config: StreamConfig = supported_config.into();
    let sample_rate = config.sample_rate.0;
    let channels = config.channels as usize;

    let err_fn = |err| {
        log::error!("Erreur du flux audio cpal : {err}");
    };

    let mut state = AudioCallbackState::new(rx, sample_rate, channels);
    clock.nanos.store(clock.now_nanos(), Ordering::Release);
    clock.sample_rate.store(sample_rate, Ordering::Release);
    state.clock = Some(clock);

    let stream = match sample_format {
        SampleFormat::F32 => build_typed_stream::<f32>(&device, &config, state, err_fn),
        SampleFormat::I16 => build_typed_stream::<i16>(&device, &config, state, err_fn),
        SampleFormat::U16 => build_typed_stream::<u16>(&device, &config, state, err_fn),
        other => {
            log::error!("Format d'échantillon cpal non supporté : {other:?}");
            return;
        }
    };

    match stream {
        Ok(stream) => {
            if let Err(err) = stream.play() {
                log::error!("Impossible de démarrer le flux audio : {err}");
                return;
            }
            loop {
                thread::park();
            }
        }
        Err(err) => {
            log::error!("Impossible de créer le flux audio cpal : {err}");
        }
    }
}

fn build_typed_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut state: AudioCallbackState,
    err_fn: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            state.render_buffer(data);
        },
        err_fn,
        None,
    )
}

#[cfg(test)]
mod doubled_note_tests {
    use super::*;

    #[test]
    fn doubled_notes_are_softer() {
        assert_eq!(note_velocity(None), VELOCITY_DEFAULT);
        assert_eq!(note_velocity(Some(1.0)), VELOCITY_DEFAULT);
        // Deux notes à 1/√2 : chacune à ~84, pour la même puissance qu'une note seule.
        assert_eq!(note_velocity(Some(std::f32::consts::FRAC_1_SQRT_2)), 84);
        assert!(note_velocity(Some(0.5)) < note_velocity(Some(0.7)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_tracks_play_from_offset_with_mixer_gains_and_fade() {
        let mut vp = VoicePlayer::default();
        vp.set = Some(Box::new(VoiceSet {
            sample_rate: 48_000,
            tracks: vec![vec![16384; 48_000], vec![0; 48_000]],
            pans: vec![(1.0, 0.0), (0.0, 1.0)],
        }));
        vp.gains = vec![1.0, 1.0];
        let (mut l, mut r) = (vec![0.0f32; 2048], vec![0.0f32; 2048]);
        // Rien tant que la lecture n'est pas lancée.
        vp.render(&mut l, &mut r, 48_000);
        assert!(l.iter().all(|v| *v == 0.0));
        vp.start(1000, 40_000);
        // Les gains sont lissés d'un bloc à l'autre (pas de saut audible).
        for _ in 0..15 {
            l.iter_mut().for_each(|v| *v = 0.0);
            vp.render(&mut l, &mut r, 48_000);
        }
        // Piste 1 à gauche, après le fondu d'entrée : 0,5 × gain lissé × VOICE_MASTER.
        assert!((l[2047] - 0.5 * VOICE_MASTER).abs() < 0.02, "{}", l[2047]);
        assert!(r.iter().all(|v| v.abs() < 1e-6));
        // Gain du mixeur à 0 : la piste se tait progressivement.
        vp.gains = vec![0.0, 0.0];
        for _ in 0..20 {
            l.iter_mut().for_each(|v| *v = 0.0);
            vp.render(&mut l, &mut r, 48_000);
        }
        assert!(l[2047].abs() < 1e-3);
        // Arrêt : fondu puis inactif.
        vp.gains = vec![1.0, 1.0];
        vp.stop();
        vp.render(&mut l, &mut r, 48_000);
        assert!(!vp.active);
    }

    #[test]
    fn voice_gains_follow_section_mix_modes() {
        let part = |id: &str, mode: MixMode, vol: f32| PartConfig {
            part_id: id.into(),
            label: id.into(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: mode,
            volume: vol,
        };
        let ids = vec!["S".to_string(), "A".to_string()];
        let g = voice_gains(&ids, &[part("S", MixMode::Solo, 1.0), part("A", MixMode::Normal, 1.0)]);
        assert!(g[0] > 0.99 && g[1] == 0.0);
        let g = voice_gains(&ids, &[part("S", MixMode::Normal, 0.5), part("A", MixMode::Mute, 1.0)]);
        assert!((g[0] - 0.5 * 100.0 / 127.0).abs() < 1e-4 && g[1] == 0.0);
    }

    fn render_mono(state: &mut AudioCallbackState, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * 2];
        state.render_buffer(&mut out);
        out.chunks(2).map(|c| c[0]).collect()
    }

    #[test]
    fn scheduled_events_fire_at_the_exact_sample_across_buffers() {
        let (tx, rx) = mpsc::channel();
        let mut state = AudioCallbackState::new(rx, 48_000, 2);
        // Clic à l'échantillon 1000, note à l'échantillon 1700 (au milieu du 4e tampon de 512).
        tx.send(AudioCommand::Schedule(vec![
            TimedEvent { at_frame: 1700, action: TimedAction::NoteOn { channel: 0, key: 69, velocity: 100, duration_frames: 4800 } },
            TimedEvent { at_frame: 1000, action: TimedAction::Click { accent: true, level: 1.0, sound: ClickSound::Beep } },
        ]))
        .unwrap();
        let mut signal = Vec::new();
        for _ in 0..6 {
            signal.extend(render_mono(&mut state, 512));
        }
        assert!(signal[..1000].iter().all(|v| v.abs() < 1e-6), "silence avant le clic");
        // Le clic démarre exactement à l'échantillon 1000 (sin(0) = 0, puis non nul).
        assert!(signal[1001].abs() > 1e-3, "clic attendu à l'échantillon 1000");
        assert_eq!(state.pending.len(), 0);
        assert_eq!(state.frame_clock, 6 * 512);

        // Annulation : un événement planifié loin dans le futur ne sonne jamais.
        let (tx2, rx2) = mpsc::channel();
        let mut quiet = AudioCallbackState::new(rx2, 48_000, 2);
        tx2.send(AudioCommand::Schedule(vec![TimedEvent {
            at_frame: 2000,
            action: TimedAction::Click { accent: false, level: 1.0, sound: ClickSound::Beep },
        }]))
        .unwrap();
        render_mono(&mut quiet, 512);
        tx2.send(AudioCommand::ClearScheduled).unwrap();
        let rest: Vec<f32> = (0..6).flat_map(|_| render_mono(&mut quiet, 512)).collect();
        assert!(rest.iter().all(|v| v.abs() < 1e-6));
    }

    #[test]
    fn glided_note_changes_pitch_without_new_attack() {
        // Fréquence estimée par passages à zéro sur un extrait.
        fn zero_crossing_hz(sig: &[f32], sr: f32) -> f32 {
            let n = sig.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            n as f32 * sr / sig.len() as f32
        }
        let (tx, rx) = mpsc::channel();
        let mut state = AudioCallbackState::new(rx, 48_000, 2);
        state.fallback.channel_programs[0] = 52; // timbre tenu (chœur)
        let mut events = vec![TimedEvent {
            at_frame: 0,
            action: TimedAction::NoteOn { channel: 0, key: 57, velocity: 100, duration_frames: 48_000 },
        }];
        for k in 1..=GLIDE_STEPS {
            events.push(TimedEvent {
                at_frame: 24_000 + 2_880 * k / GLIDE_STEPS,
                action: TimedAction::PitchBend { channel: 0, semitones: 12.0 * k as f32 / GLIDE_STEPS as f32 },
            });
        }
        tx.send(AudioCommand::Schedule(events)).unwrap();
        let sig: Vec<f32> = (0..90).flat_map(|_| render_mono(&mut state, 512)).collect();
        let before = zero_crossing_hz(&sig[12_000..22_000], 48_000.0);
        let after = zero_crossing_hz(&sig[32_000..42_000], 48_000.0);
        assert!((after / before - 2.0).abs() < 0.15, "octave attendue : {before} Hz -> {after} Hz");
        // Aucune nouvelle attaque : le niveau ne retombe pas pendant le glissé.
        let rms = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
        assert!(rms(&sig[24_000..27_000]) > 0.5 * rms(&sig[20_000..23_000]));
        // La note suivante attaquée sur le canal repart à la hauteur écrite.
        assert!(state.bent[0]);
        state.note_on_now(0, 57, 100, Some(1000));
        assert!(!state.bent[0]);
    }

    #[test]
    fn metronome_sounds_are_distinct_and_respect_level() {
        let render_click = |sound: ClickSound, level: f32| -> Vec<f32> {
            let (tx, rx) = mpsc::channel();
            let mut state = AudioCallbackState::new(rx, 48_000, 2);
            tx.send(AudioCommand::Schedule(vec![TimedEvent {
                at_frame: 0,
                action: TimedAction::Click { accent: true, level, sound },
            }]))
            .unwrap();
            render_mono(&mut state, 2048)
        };
        let energy = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>();
        // Passages par zéro : très nombreux pour le tic (souffle), modérés pour le bois.
        let crossings = |v: &[f32]| v.windows(2).filter(|w| (w[0] > 0.0) != (w[1] > 0.0)).count();
        let beep = render_click(ClickSound::Beep, 1.0);
        let wood = render_click(ClickSound::Wood, 1.0);
        let tick = render_click(ClickSound::Tick, 1.0);
        assert!(energy(&beep) > 0.0 && energy(&wood) > 0.0 && energy(&tick) > 0.0);
        // Le bois et le tic sont nettement plus brefs que le bip.
        assert!(energy(&wood[600..]) < energy(&beep[600..]) * 0.5);
        assert!(energy(&tick[400..]) < energy(&beep[400..]) * 0.2);
        assert!(crossings(&tick[..300]) > crossings(&beep[..300]));
        // Le niveau sonore module l'amplitude ; 0 = muet.
        let quiet = render_click(ClickSound::Wood, 0.25);
        assert!((energy(&quiet) / energy(&wood) - 0.0625).abs() < 0.01);
        assert!(energy(&render_click(ClickSound::Tick, 0.0)) == 0.0);
    }

    /// Banc manuel : `SOUND_BANK=/chemin/banque.sf2 cargo test --lib probe_sound_bank -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn probe_sound_bank() {
        let Ok(path) = std::env::var("SOUND_BANK") else { return };
        let started = std::time::Instant::now();
        let mut file = File::open(&path).unwrap();
        let sf = Arc::new(SoundFont::new(&mut file).unwrap());
        println!("chargée en {:?}", started.elapsed());
        for p in sf.get_presets() {
            let n = p.get_name().to_lowercase();
            if p.get_bank_number() == 0 && (n.contains("choir") || n.contains("voice") || n.contains("aah") || n.contains("ooh")) {
                println!("preset {:3} {}", p.get_patch_number(), p.get_name());
            }
        }
        let mut synth = Synthesizer::new(&sf, &SynthesizerSettings::new(48_000)).unwrap();
        synth.process_midi_message(0, MIDI_PROGRAM_CHANGE, 52, 0);
        synth.note_on(0, 60, 100);
        let (mut l, mut r) = (vec![0.0f32; 24_000], vec![0.0f32; 24_000]);
        synth.render(&mut l, &mut r);
        let rms = (l.iter().map(|x| x * x).sum::<f32>() / l.len() as f32).sqrt();
        println!("Choir Aahs C4 : RMS {rms:.4}");
        assert!(rms > 1e-4);
    }

    #[test]
    fn audio_clock_converts_delays_to_future_frames() {
        let clock = AudioClock::new();
        assert!(clock.estimated_frame_now().is_none(), "mode silencieux sans flux");
        clock.sample_rate.store(48_000, Ordering::Release);
        clock.frames.store(96_000, Ordering::Release);
        clock.nanos.store(clock.now_nanos(), Ordering::Release);
        let (frame, sr) = clock.estimated_frame_now().unwrap();
        assert_eq!(sr, 48_000);
        assert!((96_000..96_000 + 480).contains(&frame), "{frame}");
    }

    #[test]
    fn fallback_synth_generates_audio_and_respects_cc7_mute() {
        let (tx, rx) = mpsc::channel();
        let mut cb = AudioCallbackState::new(rx, 44100, 2);

        tx.send(AudioCommand::NoteOn {
            channel: 0,
            key: 69,
            velocity: 100,
            duration_ms: Some(100),
        })
        .unwrap();

        let mut buf = vec![0.0_f32; 2048];
        cb.render_buffer(&mut buf);
        let peak = buf.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(peak > 0.05, "Le synthétiseur intégré doit produire du son (peak={peak})");

        tx.send(AudioCommand::MidiMessage {
            channel: 0,
            command: MIDI_CC_COMMAND,
            data1: MIDI_CC_VOLUME,
            data2: 0,
        })
        .unwrap();
        // Attend que le lissage de volume (~8 ms, ~90 ms pour atteindre -80 dB) coupe proprement sans clic.
        let mut mute_buf = vec![0.0_f32; 8192];
        cb.render_buffer(&mut mute_buf);
        cb.render_buffer(&mut buf);
        let muted_peak = buf.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(muted_peak < 1e-4, "CC 7 = 0 doit couper le canal (peak={muted_peak})");
    }

    #[test]
    fn fallback_synth_repeated_note_transitions_are_click_free() {
        for &prog in &[0i32, 19, 52, 53, 48] {
            let (tx, rx) = mpsc::channel();
            let mut cb = AudioCallbackState::new(rx, 44100, 1);
            tx.send(AudioCommand::MidiMessage {
                channel: 0,
                command: MIDI_PROGRAM_CHANGE,
                data1: prog,
                data2: 0,
            })
            .unwrap();

            let mut all_samples: Vec<f32> = Vec::with_capacity(44100);
            // Déclenche 3 fois de suite la même note (La 4) à 180 ms d'intervalle alors qu'elle résonne encore.
            for rep in 0..3 {
                tx.send(AudioCommand::NoteOn {
                    channel: 0,
                    key: 69,
                    velocity: 100,
                    duration_ms: Some(170),
                })
                .unwrap();
                let mut chunk = vec![0.0_f32; if rep < 2 { 7938 } else { 12000 }];
                cb.render_buffer(&mut chunk);
                all_samples.extend_from_slice(&chunk);
            }

            let max_step = all_samples
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0_f32, f32::max);
            assert!(
                max_step < 0.09,
                "Discontinuité (clic) détectée sur le programme GM {prog} (max_step={max_step:.4})"
            );
        }
    }

    #[test]
    fn fallback_synth_timbres_are_acoustically_distinct() {
        let programs = [0i32, 19, 52, 53, 48];
        let mut rendered: Vec<Vec<f32>> = Vec::new();

        for &prog in &programs {
            let (tx, rx) = mpsc::channel();
            let mut cb = AudioCallbackState::new(rx, 44100, 1);
            tx.send(AudioCommand::MidiMessage {
                channel: 0,
                command: MIDI_PROGRAM_CHANGE,
                data1: prog,
                data2: 0,
            })
            .unwrap();
            tx.send(AudioCommand::NoteOn {
                channel: 0,
                key: 69,
                velocity: 100,
                duration_ms: Some(400),
            })
            .unwrap();
            let mut buf = vec![0.0_f32; 8192];
            cb.render_buffer(&mut buf);
            let peak = buf.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
            assert!(peak > 0.05, "Le programme GM {prog} doit produire du son (peak={peak})");
            rendered.push(buf);
        }

        for i in 0..programs.len() {
            for j in (i + 1)..programs.len() {
                let diff_rms = (rendered[i]
                    .iter()
                    .zip(rendered[j].iter())
                    .map(|(a, b)| (a - b) * (a - b))
                    .sum::<f32>()
                    / (rendered[i].len() as f32))
                    .sqrt();
                assert!(
                    diff_rms > 0.025,
                    "Les programmes GM {} et {} doivent avoir un timbre distinct (diff_rms={diff_rms:.4})",
                    programs[i],
                    programs[j]
                );
            }
        }
    }
}
