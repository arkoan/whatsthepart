# Spécification Technique — What's The Part! (`v1.5.0`)

## 1. Objectif et périmètre
**What's The Part!** (identifiant technique `fr.choralreader.app`, crate `choral-reader`) est une application multiplateforme (**macOS, Windows, Android** + **Web PWA statique**), fonctionnant **100 % hors ligne et sans abonnement**, dédiée à la lecture et la répétition de partitions chorales en système ouvert (une portée par voix).

---

## 2. Architecture globale & double cible (Tauri v2 + Web PWA)

* **Application native** : **Tauri v2** (cœur natif **Rust** + interface **React 18 / TypeScript / Vite 6**).
* **Web PWA statique** : même code frontend + Verovio WASM, compilé via `npm run build:web` (`vite build --mode web` → `dist-web/`) avec `vite-plugin-pwa`.
* **Abstraction plateforme (`PlatformAdapter`)** : tous les appels système passent par une interface unique :
  * `TauriAdapter` (`src/platform/tauriAdapter.ts`) : délègue aux commandes IPC Rust (`invoke` / `listen`).
  * `WebAdapter` (`src/platform/webAdapter.ts`) : Web Audio API polyphonique (timbres distincts, volume individuel, transitions douces), `localStorage`, `JSZip` pour `.choral` / `.choralbook` et éditeur manuel MusicXML côté navigateur.

---

## 3. Arborescence du projet (`v1.5.0`)

```text
whatsthepart/
├── AGENTS.md
├── README.md
├── .agents/skills/
│   ├── omr-choral-pipeline/SKILL.md
│   ├── musicxml-choral-rules/SKILL.md
│   ├── choral-audio-engine/SKILL.md
│   ├── score-viewer-ux/SKILL.md
│   └── tauri-pwa-release/SKILL.md
├── docs/
│   ├── sp_cification_fonctionnelle_choralreader.md
│   └── sp_cification_technique_choralreader.md
├── package.json
├── vite.config.ts
├── tsconfig.json
├── src/
│   ├── App.tsx                          # Orchestration état, Books, persistance BPM, raccourcis
│   ├── styles.css                       # Thème flat émeraude, curseur, portée SVG, portail
│   ├── assets/whatsthepart-logo.png     # Logo source (W vert + clefs de sol/fa)
│   ├── types/choral.ts                  # Types partagés (.choral, Book, MixMode, OMR, Menu)
│   ├── platform/
│   │   ├── PlatformAdapter.ts
│   │   ├── tauriAdapter.ts
│   │   └── webAdapter.ts
│   ├── hooks/
│   │   ├── useTempoTap.ts               # Recalage + lissage pondéré 0.65 / 0.35
│   │   └── usePinchZoom.ts              # Pinch-to-zoom trackpad indépendant par volet
│   ├── services/
│   │   ├── performance.ts               # Déroulé reprises/voltas/D.C./D.S., frise d'exécution, clics de métronome
│   │   ├── playbackScheduler.ts         # Séquenceur audio (lookahead 150 ms), boucle A–B, décompte
│   │   ├── session.ts                   # Reprise de session (Book, morceau, mesure, affichage)
│   │   ├── musicxml.ts                  # Parse/import fichiers .musicxml/.mxl/.choral
│   │   └── verovioEngine.ts             # Rendu Verovio WASM + index notes/liaisons/mesures
│   └── components/
│       ├── ScoreViewer.tsx              # SVG interactif, curseur invariant, côte à côte synchro
│       ├── MixerPanel.tsx               # S/A/E/M, slider volume, octaveur, menu portail
│       ├── BookSidebar.tsx              # Panneau latéral Mixeur + Répertoire/Books
│       ├── TransportBar.tsx             # Navigation Book, transport, BPM scrubbable, modes
│       ├── MeasureRepairModal.tsx       # Éditeur portée SVG drag-drop + relecture IA optionnelle
│       ├── PdfImportModal.tsx           # Import PDF compact avec info-bulles
│       ├── BookPropertiesModal.tsx      # Création et édition des propriétés de Book
│       ├── AppPreferencesModal.tsx      # Pupitre par défaut au niveau application
│       └── WhatsThePartLogo.tsx         # Marque & logo
└── src-tauri/
    ├── Cargo.toml
    ├── tauri.conf.json
    ├── capabilities/default.json
    ├── icons/                           # Jeu complet généré via `tauri icon` (.icns/.ico/PNG/mobile)
    └── src/
        ├── main.rs                      # Point d'entrée desktop
        ├── lib.rs                       # IPC Tauri, menu natif, icône Dock macOS (`objc2-app-kit`)
        ├── models.rs                    # Structs serde (`PartConfig.volume`, `OmrReanalyzeOptions.skip_ai`…)
        ├── audio.rs                     # Thread dédié `cpal` 0.15 + `rustysynth` 1.3 + synthé sans clic
        ├── books.rs                     # Lecture/écriture `.choral`, `book.json`, `.choralbook`, `omr_map.json`
        ├── omr.rs                       # Pipeline complet `hayro` + prétraitement + ONNX + réanalyse
        ├── homr_onnx.rs                 # Session `ort` 2.0 encodeur/décodeur `homr` + vocabulaire
        ├── homr_musicxml.rs             # Génération MusicXML 3.1, intégrité 48 div, édition ciblée
        ├── lyrics.rs                    # Paroles PDF vectoriel → `<lyric>` (placement géométrique, sans dictionnaire)
        ├── sound_banks.rs               # Banques de sons .sf2 : liste, choix mémorisé, import vérifié
        ├── lyrics_ocr.rs                # Paroles des scans : PP-OCRv5 latin (ONNX), téléchargement vérifié SHA-256
        ├── omr_eval.rs                  # Banc de test synthétique MusicXML → PDF → OMR
        └── gdrive.rs                    # Socle Google Drive API v3 + OAuth 2.0 PKCE
```

---

## 4. Pipeline de conversion locale (PDF → MusicXML)

1. **Rastérisation 100 % Rust (`hayro 0.10`)** :
   - Parallélisée sur plusieurs workers selon le profil matériel (`eco` / `auto` / `performance`) à `220` / `300` / `360` DPI (`compact` / `balanced` / `high_precision`).
   - **Mode scan photo / page gondolée** (`curved_scan_mode`) : normalisation locale d'éclairage (`normalize_scan_illumination`) + redressement parabolique 2 passes (`unwarp_parabolic_scan_page`), protégés par détection des pages numériques blanches (`is_uniform_clean_white_page`) et garde-fou anti-régression (`staff_detection_quality_score`).
2. **Détection géométrique & couche texte vectorielle PDF** :
   - Détection 3 passes des portées 5 lignes (`detect_five_line_staves`), regroupement en systèmes (`group_staves_into_systems`) et redressement par système (`straighten_systems_in_page`).
   - Extraction des **étiquettes de pupitres de marge gauche** (`extract_staff_labels_from_pdf_page`) pour nommer les voix et aligner les systèmes partiels (`Soli` masqué, entrées progressives).
   - Extraction des **chiffrages explicites empilés** (`extract_staff_time_sigs_from_pdf_page`, ASCII & SMuFL `U+E080..=U+E08B`) pour supporter `7/4`, `5/4`, `7/8`, `12/8`, etc.
   - Extraction du **tempo initial** (`detect_tempo_from_pdf_bytes`).
3. **Reconnaissance ONNX `homr` (`ort 2.0`) & réconciliation** :
   - Pool de sessions ONNX parallèles (`LocalOnnxOmrBackend`), avec trait `OmrBackend` prêt pour un futur `RemoteServerOmrBackend`.
   - Réconciliation inter-voix (`reconcile_score_clefs_and_keys_with_labels`) : affectation des portées par étiquettes → clefs → continuité des voix chantées, harmonisation des armures respectant les modulations, propagation des chiffrages explicites.
   - Détection de barres internes (`detect_internal_barlines_on_staff`) gérant les barres de reprise `:||:` tout en ignorant les barres d'ouverture `||:` et les hampes de blanches creuses ; consensus de mesures pondéré par la durée attendue (`compute_system_consensus_barlines_with_ticks`) résistant aux sous-barres en pointillés.
   - **Paroles** (`lyrics.rs`) : mots positionnés de la couche texte PDF (chasse `/Widths`, crénages `TJ`), lignes par couplet sous chaque portée, tirets/prolongations textuels ou dessinés → `<syllabic>`/`<extend/>`, alignement monotone sur les têtes de notes détectées.
   - Recalage pixel des hauteurs (`verify_and_correct_note_pitches_from_pixels`) et construction MusicXML 3.1 (`homr_musicxml.rs`, 48 divisions/noire, triolets, liaisons inter-mesures, sauts de ligne synchronisés, contrôle strict d'intégrité rythmique).

---

## 5. Formats de fichiers internes

### 5.1 Partition `.choral` (archive ZIP)
* `score.musicxml` : partition MusicXML 3.1.
* `meta.json` : métadonnées (`schema_version`, `title`, `bpm`, `transposition_semitones`, `parts[]` avec `part_id`, `label`, `midi_channel`, `gm_program`, `octave_offset`, `mix_mode`, `volume`).
* `source.pdf` *(optionnel)* : PDF d'origine conservé pour la vue *Côte à côte* et la réanalyse localisée.
* `omr_map.json` *(optionnel)* : index géométrique normalisé `(page, système, portée, mesure, x0..x1, y_top..y_bottom, clef, armure, chiffrage)`.

### 5.2 Book (`book.json` et archive `.choralbook`)
* Métadonnées enrichies (`book_id`, `title`, `choir_name`, `season`, `description`, `updated_at`, `items[]` avec `override_bpm`, `override_transposition`, `custom_label`, `note`).
* Export `.choralbook` : archive ZIP autonome embarquant `book.json` et l'ensemble des `.choral` référencés.

---

## 6. Moteur audio temps réel (`cpal` + `rustysynth`)
* **Séquenceur** : le frontend planifie notes et clics 150 ms à l'avance (`PlaybackScheduler`) ; le moteur natif les déclenche à l'échantillon près (file horodatée + horloge `AudioClock` sans verrou), le Web sur `AudioContext.currentTime`. Le curseur n'est qu'un affichage de la position du séquenceur.
* **Thread dédié sans `Mutex`** : commandes non bloquantes via `mpsc`, fin de note en nombre d'échantillons restants.
* **Synthétiseur de secours polyphonique sans clic** : enveloppes douces d'attaque/relâchement, timbres acoustiquement distincts par programme GM si aucun SoundFont `.sf2` n'est chargé.
* **Pistes chantées** : `LoadVoices` (i16 mono 44,1 kHz) + `VoiceStart`/`VoiceStop` horodatés ; rééchantillonnage linéaire, fondus, panoramique fixe, gains temps réel = règle S/A/E/M × volume (`voice_gains`). Génération : `singing.rs` (moteur DiffSinger ONNX générique, CPU) et `singing_app.rs` (ressources, génération, réverbération, manifeste dans `<app_data_dir>/singing/`). Vitesse de génération *Rapide* / *Équilibrée* / *Économe* (`plan_generation`) : pupitres simultanés bornés par les cœurs (≥ 2 par pupitre) et la mémoire libre (~2 Go par pupitre), tous ensemble dès que possible, du plus lourd au plus léger.
* **Mixage `CC 7` + volume individuel** : `cc7 = (base_mode_level * part.volume.clamp(0.0, 1.0)).round()` avec `solo` (`127/0`), `focus` (`127/36`), `normal` (`100`), `mute` (`0`), plus `octave_offset` et transposition à la volée.

---

## 7. Rendu SVG (Verovio WASM) & édition interactive
* **CSP Tauri** : `script-src 'self' 'wasm-unsafe-eval'`.
* Index `NoteEntry` enrichi de `isTiedContinuation` et `soundDurationBeats` (liaisons de prolongation du MEI `<tie>`, plus les liaisons de phrasé entre deux notes voisines de même hauteur : `slursOnSamePitchAsTies`) et de `legato` (notes sous un `<slur>`, sauf la dernière : `markLegato`).
* Notes coulées : le séquenceur (`glideChains`) envoie une seule note avec `glides: [{ offset_ms, semitones }]` pour une suite de notes `legato` jointives d'un même pupitre (seules à leur instant, ≤ 12 demi-tons) ; natif : paliers `TimedAction::PitchBend` (plage RPN ±12 demi-tons, remise à zéro avant la prochaine attaque du canal), web : rampe de `detune` des oscillateurs.
* Éditeur de mesure instantané (`skip_ai: true`) avec portée SVG interactive (glisser-déposer vertical des notes, ajout au clic dans la zone `+`) et réanalyse 500 DPI optionnelle.

---

## 8. Commandes IPC Tauri (`src-tauri/src/lib.rs`)
* **OMR & Réanalyse** : `omr_get_status`, `omr_set_settings`, `omr_download_models`, `import_pdf`, `get_project_source_pdf_pages`, `get_project_measure_map`, `omr_reanalyze_measure` (`skip_ai`), `replace_measure_in_project` (`sync_adjacent` : faux pour écrire soi-même les deux bouts d'une liaison sans retoucher les mesures voisines).
* **Projets & Books** : `load_project`, `save_project`, `save_project_as`, `list_books`, `save_book`, `export_choralbook`, `import_choralbook`.
* **Banques de sons** : `list_sound_banks`, `select_sound_bank`, `import_sound_bank`.
* **Chant** : `singing_status`, `singing_download` (événements `singing-download`), `singing_generate` (événements `singing-progress`), `singing_load`, `singing_unload`, `singing_cancel`.
* **Audio & Transport** : `schedule_playback_events` (séquenceur, notes et clics horodatés), `clear_scheduled_playback`, `sync_parts`, `play_single_note`, `play_starting_chord`, `stop_note`, `stop_all_notes`, `transport_control`, `set_mix` (avec `volume`), `set_bpm`, `set_transposition`.
* **Google Drive (socle)** : `gdrive_status`, `gdrive_connect`, `gdrive_disconnect`, `gdrive_list_folder`, `gdrive_download_file`, `gdrive_push_book`, `gdrive_share_book`.
* **Événements temps réel** : `omr-progress`, `omr-model-download`, `app-menu-action` (incluant `"preferences"`).

---

## 9. Validation & tests
* **Tests Rust** (`cd src-tauri && cargo test --lib`) : **93 tests unitaires** couvrant le pipeline OMR (`hayro`, redressement parabolique, portées masquées, `7/4`, barres `:||:` écrites et conservées, blanches creuses, localisation finale), MusicXML 3.1 (triolets, liaisons de prolongation et de phrasé, ligatures recalculées par temps, altérations, modulations, édition ciblée), les paroles (texte PDF positionné, tirets et prolongations, placement, édition, lecture des scans) l'audio (sans clic, planification à l'échantillon près, glissé des notes coulées, sons de métronome, pistes chantées, notes doublées adoucies) et le chant (prononciation française/anglaise, recollage des mots, justesse, réverbération, langue, voix par pupitre, divisi chantés sur deux lignes, vitesse de génération selon cœurs et mémoire libre).
* **Tests frontend** (`npm test`, Vitest) : **54 tests** sur le déroulé des reprises (voltas, D.C., D.S., Coda, Fine), la frise d'exécution, le métronome et le séquenceur de lecture (horloge simulée : tempo, boucle progressive, décompte, déplacement, pause, pistes chantées calées sur les reprises et retour aux instruments) les ligatures automatiques des mesures éditées et le choix des voix de chant (voix par défaut, filtre par langue) la baisse des notes doublées sur une portée, les opérations du mode édition (dont l'outil Liaison) et la lecture des liaisons (notes tenues, coulées).
* **Bancs manuels** (lents, `--ignored`) : `benchmark_choral_stress_suite_clean_and_scanned` et `real_pdf_lyrics_report` (paroles sur de vrais PDF ; variables `LYRICS_PDF_DIR`, `LYRICS_MODELS_DIR`, `LYRICS_OCR_DIR`).
* **Builds frontend** : `npm run build` (cible Tauri) et `npm run build:web` (cible PWA `dist-web/`).
