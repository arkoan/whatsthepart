use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use crate::models::{MixMode, PartConfig, StartingChordNote};

const MIDI_CC_COMMAND: i32 = 0xB0;
const MIDI_CC_VOLUME: i32 = 7;
const MIDI_PROGRAM_CHANGE: i32 = 0xC0;

const VOLUME_SOLO_OR_FOCUS: i32 = 127;
const VOLUME_NORMAL: i32 = 100;
const VOLUME_BACKGROUND_ON_FOCUS: i32 = 36; // ~28%
const VOLUME_MUTE: i32 = 0;

const VELOCITY_DEFAULT: i32 = 100;
const VELOCITY_CHORD_PRIMARY: i32 = 104;
const VELOCITY_CHORD_BACKGROUND: i32 = 74;

const DEFAULT_CHORD_DURATION_MS: u32 = 1800;
const RENDER_CHUNK_FRAMES: usize = 256;

/// Commandes envoyées vers le thread audio temps réel sans aucun verrou dans le callback.
#[derive(Debug)]
pub enum AudioCommand {
    LoadSoundFont(PathBuf),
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

/// Moteur audio ChoralReader basé sur un thread dédié `cpal` + `rustysynth`.
pub struct AudioEngine {
    tx: Sender<AudioCommand>,
    mixer_state: Mutex<MixerState>,
}

impl AudioEngine {
    /// Démarre le thread audio dédié. Si aucun périphérique audio n'est détecté
    /// (ex. environnement CI sans carte son), le moteur reste opérationnel en mode silencieux.
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<AudioCommand>();

        let _ = thread::Builder::new()
            .name("choral-audio-thread".to_string())
            .spawn(move || {
                run_audio_thread(rx);
            });

        Self {
            tx,
            mixer_state: Mutex::new(MixerState::default()),
        }
    }

    pub fn load_soundfont(&self, path: PathBuf) -> Result<(), String> {
        self.send(AudioCommand::LoadSoundFont(path))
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

    /// Met à jour le mode de mixage, l'octave et optionnellement le timbre GM d'une portée,
    /// puis recalcule et envoie le CC 7 de toutes les portées.
    pub fn set_mix(
        &self,
        part_id: &str,
        mode: MixMode,
        octave_offset: i8,
        gm_program: Option<u8>,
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

                    if !is_active {
                        continue;
                    }

                    let velocity = if !has_solo && has_focus && part.mix_mode == MixMode::Normal {
                        VELOCITY_CHORD_BACKGROUND
                    } else {
                        VELOCITY_CHORD_PRIMARY
                    };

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
                    // Fallback si la portée n'est pas encore enregistrée dans le mixer.
                    let shifted = shift_midi_pitch(note.midi_pitch, 0, state.transposition_semitones);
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
            let volume = compute_cc7_volume(part.mix_mode, has_solo, has_focus);
            self.send(AudioCommand::MidiMessage {
                channel: part.midi_channel as i32,
                command: MIDI_CC_COMMAND,
                data1: MIDI_CC_VOLUME,
                data2: volume,
            })?;
        }
        Ok(())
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

/// État possédé exclusivement par le callback temps réel `cpal` (zéro Mutex).
struct AudioCallbackState {
    rx: Receiver<AudioCommand>,
    sample_rate: u32,
    channels: usize,
    synthesizer: Option<Synthesizer>,
    scheduled_note_offs: Vec<ScheduledNoteOff>,
    left_chunk: [f32; RENDER_CHUNK_FRAMES],
    right_chunk: [f32; RENDER_CHUNK_FRAMES],
}

impl AudioCallbackState {
    fn new(rx: Receiver<AudioCommand>, sample_rate: u32, channels: usize) -> Self {
        Self {
            rx,
            sample_rate,
            channels: channels.max(1),
            synthesizer: None,
            scheduled_note_offs: Vec::with_capacity(64),
            left_chunk: [0.0; RENDER_CHUNK_FRAMES],
            right_chunk: [0.0; RENDER_CHUNK_FRAMES],
        }
    }

    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                AudioCommand::LoadSoundFont(path) => {
                    match load_synthesizer(&path, self.sample_rate) {
                        Ok(synth) => {
                            self.synthesizer = Some(synth);
                            self.scheduled_note_offs.clear();
                            log::info!("SoundFont chargé : {}", path.display());
                        }
                        Err(err) => {
                            log::error!("Impossible de charger le SoundFont {}: {err}", path.display());
                        }
                    }
                }
                AudioCommand::NoteOn {
                    channel,
                    key,
                    velocity,
                    duration_ms,
                } => {
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.note_on(channel, key, velocity);
                    }
                    // Remplace une éventuelle expiration précédente pour la même note sur ce canal.
                    self.scheduled_note_offs
                        .retain(|entry| !(entry.channel == channel && entry.key == key));

                    if let Some(ms) = duration_ms {
                        let remaining_samples =
                            ((ms as u64).saturating_mul(self.sample_rate as u64) / 1000).max(1);
                        self.scheduled_note_offs.push(ScheduledNoteOff {
                            channel,
                            key,
                            remaining_samples,
                        });
                    }
                }
                AudioCommand::NoteOff { channel, key } => {
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.note_off(channel, key);
                    }
                    self.scheduled_note_offs
                        .retain(|entry| !(entry.channel == channel && entry.key == key));
                }
                AudioCommand::NoteOffAll { immediate } => {
                    if let Some(synth) = self.synthesizer.as_mut() {
                        synth.note_off_all(immediate);
                    }
                    self.scheduled_note_offs.clear();
                }
                AudioCommand::MidiMessage {
                    channel,
                    command,
                    data1,
                    data2,
                } => {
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
        self.drain_commands();

        let total_frames = output.len() / self.channels;
        let mut frame_offset = 0;

        while frame_offset < total_frames {
            let chunk_frames = (total_frames - frame_offset).min(RENDER_CHUNK_FRAMES);

            if let Some(synth) = self.synthesizer.as_mut() {
                synth.render(
                    &mut self.left_chunk[..chunk_frames],
                    &mut self.right_chunk[..chunk_frames],
                );
            } else {
                self.left_chunk[..chunk_frames].fill(0.0);
                self.right_chunk[..chunk_frames].fill(0.0);
            }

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

fn run_audio_thread(rx: Receiver<AudioCommand>) {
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

    let state = AudioCallbackState::new(rx, sample_rate, channels);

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
            // Maintient le `cpal::Stream` vivant sur ce thread dédié tant que l'application tourne.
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
