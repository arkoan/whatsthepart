---
name: choral-audio-engine
description: >-
  Use this skill when modifying real-time audio synthesis, MIDI mixing, click-free
  note transitions, per-voice volume sliders, octave shifts, GM timbres, starting
  chords, tempo tracking or the singing voice (DiffSinger tracks) in src-tauri/src/audio.rs,
  src-tauri/src/singing*.rs, src/platform/webAdapter.ts, src/components/SingingModal.tsx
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

7. **Chant de synthèse (pistes chantées, `src-tauri/src/singing.rs` + `singing_app.rs`)**
   - Moteur DiffSinger maison (ONNX via `ort`, **CPU forcé** : `AutoDevicePolicy::PreferCPU`, CoreML refuse des tenseurs vides) piloté par les `dsconfig.yaml` des voix OpenUtau : chaque modèle (durées, hauteur, souffle optionnel, timbre) a **son propre jeu de sons** (`PhonemeSpace`), entrées filtrées selon ce que le modèle déclare (`run_named`), vocodeur de secours `0_CORE/dsvocoder/tgm` pour le pack UTAU France.
   - Voix : **CHiAKi** (sopranos, altos), **TIGER** `tiger_fresh` (ténors), **Canary** `canary_arc` (barytons, basses) par défaut — `voice_for_part`. Choix par pupitre dans la fenêtre de génération (menu « Voix de femme / Voix d'homme » avec tessiture), mémorisé par nom de pupitre (`singingVoices`) : catalogue `VOICES` (Rust) = `SINGING_VOICES` (`src/services/singingVoices.ts`), à garder identiques ; timbres TIGER (Fresh, Disco, Electric, Vinyl, Mystic, Glam, Royal ; Rap exclu) et Canary (Arc, Spark, Voltage) ; `voice_for_request` retombe sur la voix par défaut si l'identifiant est inconnu. Chaque voix déclare ses ressources (`resources`) et ses langues (`languages`) : le menu ne montre que les voix qui chantent la langue choisie (« Automatique » : français et anglais), marque « ⬇ » celles à télécharger, et « Télécharger et générer » appelle `singing_download(resources)` pour les seules ressources manquantes des voix choisies (+ `dict-en`) avant de chanter ; `generate` vérifie que chaque voix demandée est installée. Prononciation : règles françaises maison (`g2p_fr_word`, voyelles vérifiées par sons partagés : `eh`=é, `ae`=è, `oh`=o fermé, `oo`=o ouvert) ; anglais par CMUdict + règles de secours ; mots coupés par la lecture des paroles recollés (`repair_split_words`).
   - **Justesse et interprétation** : recentrage par note (`recenter_pitch`) puis `steady_pitch` (0,5). L'expressivité de hauteur (`expr`, équivalent `pexp` d'OpenUtau) suit le niveau d'*Interprétation* choisi par pupitre (`SingingPartRequest.expression` 0–4 → `expressiveness_for_level` = niveau × 0,25 ; défaut 2). `expr = 0` donne une ligne parfaitement droite (100 % du temps à ±20 cents) et sonne robotique. Mesuré sur *Somewhere Only We Know* (altos CHiAKi, basses Canary) : écart médian à la note écrite ≤ 3 cents à `expr = 1`, 91–94 % du temps à ±20 cents (le reste : vibrato et transitions). Sans `steady_pitch`, 73–83 % : le garder. Banc : `render_part_to_wav` avec `SINGING_EXPR` / `SINGING_STEADY`.
   - Génération (`generate`) : **pupitres en parallèle** (`thread::scope`, fils qui prennent les pupitres du plus lourd au plus léger, une copie de la voix par fil gardée si le pupitre suivant a la même voix, avancement relayé par canal vers le fil appelant). **Vitesse** choisie dans la fenêtre (`speed` : `fast` / `balanced` / `eco`, mémorisée en session) → `plan_generation` : cœurs = tous / moitié / quart (2..4) ; pupitres simultanés = min(pupitres, cœurs ÷ 2, (mémoire libre − 0,5 Go) ÷ 2 Go), 1 en Économe, 2 si mémoire inconnue (`available_memory_bytes` : mach sur macOS, `GlobalMemoryStatusEx` sur Windows, `/proc/meminfo` sur Linux/Android). Tous ensemble dès que la mémoire le permet (même en Équilibrée), cœurs répartis selon la charge estimée (`phrase_load` : 150 + trames + trames²/8000, bornes 1..10), sinon parts égales. ~2× plus rapide qu'en séquentiel (359 → 182 s sur 4 pupitres, ~11 Go au pic), phrase par phrase (annulable ; la première erreur arrête les autres pupitres), **réverbération de salle légère** (`add_room_reverb`, 0,18) puis mise à niveau (−20 dBFS) ; pistes WAV + `manifest.json` dans `<app_data_dir>/singing/renders/<empreinte MusicXML>/` (tempo et transposition de génération).
   - Ressources (`download_missing`) : CHiAKi (HF, SHA-256), moteur commun UFR (Google Drive, SHA-256), pack TIGER/Canary (formulaire UTAU France, contrôle du contenu), CMUdict (GitHub, SHA-256) ; ~1,1 Go, usage privé.
   - **Notes liées** : `SungNote.tied` (arrivée d'un `<tie type="stop">`) ; dans `build_phrases`, une note sans syllabe jointive et de même hauteur que la précédente prolonge celle-ci au lieu d'ajouter une note au mélisme (une seule attaque, même par-dessus la barre). Il faut régénérer les pistes pour en profiter.
   - **Lecture** : `AudioCommand::LoadVoices` (pistes i16 mono) + `TimedAction::VoiceStart { from_frame, len_frames }` / `VoiceStop` déclenchés à l'échantillon près ; `VoicePlayer` rééchantillonne vers la fréquence du périphérique, fondus de 384 échantillons, panoramique fixe S→B, **gains en temps réel** = même règle S/A/E/M × volume que le `CC 7` (`voice_gains`, appliqués par `set_mix`).
   - Séquenceur : `setVoiceTrack({ bpm, partIds })` ; si `|tempo effectif − tempo de génération| ≤ 0,5`, les notes des pupitres chantés ne sont plus envoyées et un événement `voice` (offset = temps partition × 60 000 / bpm) part au début, à chaque saut de reprise et à chaque passage de boucle ; sinon arrêt (`duration_ms = 0`) et retour aux instruments. PWA : non disponible (`supportsSinging = false`).

8. **Suivi de tempo par double tap (`src/hooks/useTempoTap.ts`)**
   - 1er tap (ou retour en arrière, ou `Δt > 12 s`, ou BPM hors `[30, 220]`) : recalage de position seul.
   - 2e tap valide : calcul du BPM brut (en temps d'exécution, reprises comprises) puis lissage `0.65 * bpm_raw + 0.35 * bpm_current` ; le tempo de référence est déduit du tempo % courant.

## Validation

```bash
cd src-tauri
cargo test --lib audio::tests
cargo test --lib singing          # moteur de chant, ressources, réverbération
# Bancs (lents, --ignored) : generate_like_the_app (SINGING_DATA_DIR, SINGING_XML, SINGING_BPM),
# render_part_to_wav, measure_wav_pitch, download_missing_resources
cd .. && npm test   # déroulé des reprises + séquenceur (horloge simulée)
```

## Notes doublées sur une portée
- `doubledNoteLevels` (`src/services/playbackScheduler.ts`) : chaque note d'un pupitre qui sonne avec d'autres notes du même pupitre (accord, divisi, deux voix, note tenue) reçoit `level = 1/√n` (n = notes du pupitre qui sonnent à son attaque) dans l'événement `note`.
- Natif : `note_velocity(level)` = 100·√level (les banques de sons atténuent ≈ au carré de la vélocité → amplitude ∝ level). Web : `level` = facteur de gain linéaire de `scheduleVoiceAt`.
- Chant : une portée en divisi (accords ou 2e voix) est chantée sur deux lignes par `extract_part_lines` (`singing.rs`) : ligne du haut (voix 1, note haute des accords) et ligne du bas (voix 2, sinon note basse des accords) ; pendant le silence d'une ligne, elle chante la note de l'autre (une seule note → les deux la chantent) ; une note du bas sans parole reprend celle du haut attaquée au même instant. Les deux lignes sont chantées (phrases étiquetées par ligne, même voix), puis `mix_lines` les additionne à ½ volume chacune avant la réverbération et la normalisation. Portée à une note à la fois : une seule ligne (`extract_part_notes`, inchangé).

## Liaisons de phrasé à la lecture

Les notes couvertes par un `<slur>` du MEI (de la note de départ à l'avant-dernière, même pupitre) sont marquées `legato` par `markLegato` (verovioEngine.ts) : le séquenceur leur donne leur durée entière (pas le raccourcissement `ARTICULATION` de 92 %), elles s'enchaînent sans silence. Les liaisons de prolongation (`<tie>`) restent fusionnées en une seule note (`soundDurationBeats`).

- **Même hauteur** : une liaison de phrasé entre deux notes voisines identiques est jouée comme une prolongation (`slursOnSamePitchAsTies` ajoute la paire à `tieNextById`, la 2e note devient `isTiedContinuation`). Côté chant, une note sans syllabe à la même hauteur que la précédente prolonge celle-ci (pas de nouvelle attaque).
- **Notes coulées (glissé)** : `glideChains` (playbackScheduler.ts) enchaîne une note `legato` à la suivante du même pupitre si elles se touchent, sont seules à leur instant et à ≤ 12 demi-tons. Une seule attaque est planifiée, avec `glides: [{offset_ms, semitones}]` ; les notes suivantes ne sont pas rejouées (`glideScheduled` mémorise la tête planifiée, effacé à chaque `clearScheduled`). Rust : `TimedAction::PitchBend` (8 paliers sur 60 ms, plage RPN réglée à ±12 demi-tons par canal, remise à zéro avant la prochaine attaque du canal ; synthé de secours : `channel_bend`). Web : rampe de `detune` sur les oscillateurs de hauteur (`GLIDE_SEC`).
