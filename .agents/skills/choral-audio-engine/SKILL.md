---
name: choral-audio-engine
description: >-
  Use this skill when modifying real-time audio synthesis, MIDI mixing, click-free
  note transitions, per-voice volume sliders, octave shifts, GM timbres, starting
  chords, or tempo tracking in src-tauri/src/audio.rs, src/platform/webAdapter.ts,
  or src/hooks/useTempoTap.ts.
---

# Moteur audio choral & suivi de tempo (`What's The Part!`)

L'audio fonctionne avec la même API logique sur natif (**Rust `cpal 0.15` + `rustysynth 1.3.8`**) et navigateur (**Web Audio API** dans `src/platform/webAdapter.ts`).

## Architecture audio native (`src-tauri/src/audio.rs`)

1. **Thread audio dédié sans blocage**
   - Le callback `cpal` ne prend **jamais de `Mutex`** : il possède directement le `Synthesizer` (ou le synthétiseur de secours polyphonique si aucun SoundFont `.sf2` n'est présent) et draine un canal `mpsc` non bloquant (`try_recv`).
   - Les fins de notes (`note_off`) sont planifiées en **nombre d'échantillons restants** dans le callback afin de conserver l'enveloppe *release* naturelle.

2. **Transitions sans clic (anti-pop)**
   - Sur le synthétiseur de secours (et les changements de hauteur répétés), chaque voix applique une rampe douce d'attaque et de relâchement (fade-in / fade-out linéaire sur plusieurs millisecondes) et un voleur de voix progressif — jamais de coupure brusque d'amplitude à zéro.
   - Vérifié par le test unitaire `fallback_synth_repeated_note_transitions_are_click_free`.

3. **Mixage par pupitre (`set_mix`)**
   - 1 pupitre = 1 canal MIDI dédié (`0..15`, en sautant le canal `9` réservé aux percussions).
   - **Modes d'écoute (`MixMode`)** :
     - `solo` (**S**) : voix active à `127`, autres à `0`.
     - `focus` (**A** — *En avant*) : voix active à `127`, autres atténuées (~`36`, ~28 %).
     - `normal` (**E** — *Égal*) : toutes à `100`.
     - `mute` (**M** — *Muet*) : `0`.
   - **Curseur de volume individuel (`volume: 0.0..=1.0`)** : multiplie dynamiquement le `CC 7` (et la vélocité de l'accord de départ) de chaque pupitre, côté Rust **et** côté `webAdapter.ts`.
   - **Octaveur (`octave_offset: -1 | 0 | +1`) & transposition globale** : appliqués à la volée sur la hauteur MIDI sans altérer le `MusicXML`.
   - **Timbres GM (`gm_program`)** : appliqués via `ProgramChange` MIDI (et profils d'harmoniques acoustiquement distincts sur le synthé de secours et Web Audio).

4. **Accord de départ (`play_starting_chord`)**
   - Joue simultanément la première note de chaque pupitre actif sur la mesure courante, en respectant `Solo` / `Focus` / `Mute`, `volume`, `octave_offset` et transposition.

5. **Séquenceur de lecture (`src/services/playbackScheduler.ts`)**
   - **Jamais de note déclenchée depuis le rendu React.** Toutes les `25 ms`, `PlaybackScheduler` envoie les notes et clics des `150 ms` suivantes via `PlatformAdapter.schedulePlaybackEvents` (délais relatifs) ; `clearScheduledPlayback` annule le futur lors d'un changement de tempo, d'un déplacement ou d'une boucle.
   - Natif : `AudioCommand::Schedule` → file `pending` triée par échantillon absolu, rendu découpé à l'échantillon exact (`fire_due_events`), horloge partagée `AudioClock` (atomiques, sans verrou ni allocation dans le callback), marge `SCHEDULE_SAFETY_MS = 12`.
   - Web : voix planifiées sur `AudioContext.currentTime` (`scheduleVoiceAt`, `scheduleClickAt`).
   - **Métronome / décompte** : clics synthétisés indépendants du SoundFont, 3 sons (`ClickSound` : *Bip* sinusoïde Do7/Sol6, *Bois* 2 partiels inharmoniques, *Tic* souffle bref), niveau `PlaybackEvent.level` ; battue composée en `6/8`, `9/8`, `12/8` ; levées alignées sur la fin de mesure.
   - **Frise d'exécution (`src/services/performance.ts`)** : reprises, voltas, D.C./D.S./Coda/Fine dépliés ; *temps partition* (curseur) ≠ *temps d'exécution*. Verovio déplie déjà les reprises dans `renderToTimemap` : la durée d'une mesure vient de sa 1re occurrence (`measureDurationById`), jamais du début de la mesure suivante.
   - **Boucle A–B** (`buildLoopTimeline`) avec tempo progressif, **vitesse en %** (`tempoFactor`, sans toucher au tempo enregistré).

6. **Banques de sons `.sf2` (vraies voix enregistrées, `src-tauri/src/sound_banks.rs`)**
   - Rangées dans `<app_data_dir>/soundfont/`, choix mémorisé dans `audio_settings.json` (`""` = synthétiseur intégré, absent = 1re banque trouvée) et réappliqué au lancement.
   - Commandes `list_sound_banks`, `select_sound_bank` (changement immédiat, `UnloadSoundFont` pour revenir au synthé), `import_sound_bank` (refuse `.sf3` et fichiers illisibles).
   - Banques testées : GeneralUser GS (52 *Concert Choir*, 53 *Voice Oohs*) et FluidR3 GM (MIT, 52 *Ahh Choir*, 53 *Ohh Voices*). Banc : `SOUND_BANK=… cargo test --lib probe_sound_bank -- --ignored --nocapture`.
   - La PWA garde le synthétiseur Web Audio (`listSoundBanks()` renvoie `null`).

7. **Suivi de tempo par double tap (`src/hooks/useTempoTap.ts`)**
   - 1er tap (ou retour en arrière, ou `Δt > 12 s`, ou BPM hors `[30, 220]`) : recalage de position seul.
   - 2e tap valide : calcul du BPM brut (en temps d'exécution, reprises comprises) puis lissage `0.65 * bpm_raw + 0.35 * bpm_current` ; le tempo de référence est déduit du tempo % courant.

## Validation

```bash
cd src-tauri
cargo test --lib audio::tests
cd .. && npm test   # déroulé des reprises + séquenceur (horloge simulée)
```
