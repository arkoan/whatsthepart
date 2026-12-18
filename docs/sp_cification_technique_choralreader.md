# Spécification Technique — ChoralReader (`SPEC_TECHNIQUE.md`)

## 1. Objectif et périmètre
Concevoir **ChoralReader**, une application multiplateforme (**macOS, Windows, Android** + **Web PWA statique**), fonctionnant **hors ligne et sans abonnement**, destinée à un usage en **chorale** (partitions majoritairement en système ouvert : une portée par voix).

L'application permet de :
1. Convertir une partition **PDF** en partition interactive **`MusicXML`** en local (sur desktop et Android).
2. Afficher la partition en **SVG interactif** (Verovio WASM).
3. Mixer les pupitres (**Solo**, **En avant**, **Égal**, **Muet**) avec correction d'octave (`-1 / 0 / +1`) et choix du timbre.
4. Jouer une note au toucher (**Mode Oreille**) et un **accord de départ** des voix actives.
5. Suivre le tempo en direct avec **recalage tactile et déduction automatique du BPM** par double tap.
6. Organiser les partitions dans des **Books** (`book.json` / `.choralbook`) accessibles depuis un panneau latéral en répétition.
7. Se connecter à **Google Drive** (API v3, OAuth 2.0 PKCE) pour importer des partitions et partager des Books.

---

## 2. Architecture globale & double cible (Tauri v2 + Web PWA)

* **Framework applicatif natif** : **Tauri v2** (cœur natif **Rust** + interface **React/TypeScript** en WebView) pour **macOS, Windows et Android**.
* **Cible Web PWA statique** : même code frontend React/TypeScript + Verovio WASM, compilé via `vite build --mode web` dans `dist-web/` avec Service Worker (`vite-plugin-pwa`).
* **Abstraction plateforme (`PlatformAdapter`)** : tous les appels natifs (audio, stockage des Books, import PDF, Google Drive) passent par une interface TypeScript unique :
  * `TauriAdapter` : délègue aux commandes Rust via `invoke(...)`.
  * `WebAdapter` : utilise la Web Audio API (extensible vers `AudioWorklet` + SoundFont WASM), `localStorage` / `IndexedDB`, et `fetch()` pour Google Drive. La conversion PDF → MusicXML (OMR) est désactivée sur la version Web statique (import de `.choral` / `.choralbook` uniquement).

---

## 3. Arborescence du projet

```text
choral-reader/
├── docs/
│   ├── SPEC_TECHNIQUE.md
│   ├── SPEC_FONCTIONNELLE.md
│   └── ANTIGRAVITY_PROMPT.md
├── index.html
├── package.json
├── tsconfig.json
├── vite.config.ts
├── src/
│   ├── main.tsx
│   ├── App.tsx
│   ├── types/
│   │   └── choral.ts                # Types partagés (.choral, Book, MixMode, NoteEntry)
│   ├── platform/
│   │   ├── PlatformAdapter.ts       # Interface commune + détection Tauri / Web
│   │   ├── tauriAdapter.ts          # Appels natifs Rust (invoke)
│   │   └── webAdapter.ts            # Version navigateur (Web Audio + localStorage/IndexedDB)
│   ├── hooks/
│   │   └── useTempoTap.ts           # Logique de recalage et calcul auto du BPM
│   └── components/
│       ├── ScoreViewer.tsx          # Intégration Verovio SVG + détection au toucher
│       ├── MixerPanel.tsx           # Solo / En avant / Égal / Muet + octave (-1/0/+1)
│       ├── BookSidebar.tsx          # Panneau latéral de répétition (accès rapide aux Books)
│       └── TransportBar.tsx         # Lecture/Pause, BPM, accord de départ, mode Oreille/Suivi
└── src-tauri/
    ├── Cargo.toml
    ├── build.rs
    ├── tauri.conf.json
    ├── capabilities/
    │   └── default.json             # Permissions Tauri v2 (desktop + mobile)
    ├── resources/
    │   └── soundfont/               # SoundFont .sf2 libre (ex. GeneralUser GS)
    └── src/
        ├── main.rs                  # Point d'entrée desktop (appelle choral_reader_lib::run())
        ├── lib.rs                   # Point d'entrée commun desktop + Android & commandes IPC
        ├── models.rs                # Structs serde (.choral, Book, MixMode, StartingChordNote)
        ├── audio.rs                 # Thread audio dédié cpal + rustysynth (CC 7, note_off, accord)
        ├── books.rs                 # Lecture/écriture book.json et export/import .choralbook
        ├── gdrive.rs                # Client REST Google Drive v3 + OAuth 2.0 PKCE
        └── omr.rs                   # Pipeline PDF → MusicXML (ONNX Runtime / Audiveris)
```

---

## 4. Pipeline de conversion (PDF → MusicXML)
1. **Rastérisation PDF → Images** : **PDFium** (binding Rust) ou Poppler sur desktop. Cible : **300 DPI**, niveaux de gris / binarisation adaptative, redressement léger optionnel.
2. **Reconnaissance OMR (Image → MusicXML)** :
   * **Moteur embarqué multiplateforme** : modèle open-source (`homr` ou `oemer`) exécuté en local via **ONNX Runtime** (`ort` en Rust) sur macOS, Windows et Android.
   * **Moteur alternatif desktop (optionnel)** : invocation en ligne de commande d'**Audiveris** si installé sur macOS/Windows.
3. **Post-traitement & Normalisation** :
   * Vérification que chaque portée correspond à un `<part>` distinct (système ouvert chorale).
   * Extraction des métadonnées : titre, compositeur, armure, chiffrage de mesure, tempo initial (90 BPM par défaut si absent).
   * Indexation des mesures et calcul de la position musicale absolue (`beatPosition` en noires) de chaque note.

---

## 5. Formats de fichiers internes

### 5.1 Partition `.choral` (archive ZIP)
Contient :
* `score.musicxml` : partition reconnue et éventuellement corrigée.
* `meta.json` :
```json
{
  "schema_version": 1,
  "title": "Cantique de démonstration",
  "bpm": 96,
  "transposition_semitones": 0,
  "parts": [
    {
      "part_id": "P1",
      "label": "Soprano",
      "midi_channel": 0,
      "gm_program": 0,
      "octave_offset": 0,
      "mix_mode": "normal"
    },
    {
      "part_id": "P3",
      "label": "Ténor",
      "midi_channel": 2,
      "gm_program": 0,
      "octave_offset": -1,
      "mix_mode": "solo"
    }
  ]
}
```
* `source.pdf` *(optionnel)* : conservé uniquement pour comparaison avec l'original.

### 5.2 Book (`book.json` et archive `.choralbook`)
Un Book référence les fichiers `.choral` sans les dupliquer en local :
```json
{
  "schema_version": 1,
  "book_id": "book-concert-printemps-2027",
  "title": "Concert de printemps 2027",
  "updated_at": "2026-12-18T09:00:00Z",
  "items": [
    {
      "score_id": "cantique-demo",
      "file_path": "scores/cantique-demo.choral",
      "order": 0,
      "custom_label": "1. Cantique de démonstration",
      "note": "Départ doux, reprise mesure 16",
      "override_bpm": null,
      "override_transposition": 0
    }
  ]
}
```
* **Export `.choralbook`** : archive ZIP regroupant `book.json` et les `.choral` référencés pour transfert vers Android / Google Drive / Web PWA.

---

## 6. Moteur audio temps réel (`cpal` + `rustysynth`)
* **Thread audio dédié (`mpsc`)** : le callback temps réel `cpal` ne prend aucun `Mutex`. Il possède le `Synthesizer` et draine les commandes non bloquantes (`try_recv`) : `LoadSoundFont`, `NoteOn`, `NoteOff`, `NoteOffAll`, `MidiMessage`.
* **Arrêt propre (`note_off`)** : chaque note jouée avec `duration_ms` est décomptée en **nombre d'échantillons restants** dans le callback audio pour conserver l'enveloppe *release* naturelle du SoundFont.
* **Affectation MIDI** : 1 `<part>` = 1 canal MIDI dédié (0 à 15, en évitant le canal 9).
* **Contrôle des volumes (`CC 7`)** :
  * `solo` : canal actif à `127`, autres à `0`.
  * `focus` (*En avant*) : canal actif à `127`, autres à `36` (~28 %).
  * `normal` (*Égal*) : tous à `100`.
  * `mute` (*Muet*) : canal à `0`.
* **Correction d'octave & transposition** : `shifted = midi_pitch + (octave_offset * 12) + transposition`, appliqué à la volée sans altérer le `MusicXML`.
* **Accord de départ (`play_starting_chord`)** : reçoit la première note de chaque portée sur la mesure voulue, filtre les voix actives (si `Solo` présent → uniquement `Solo`, sinon tout sauf `Mute`), applique un léger retrait de vélocité sur les voix `Normal` si une voix est en `Focus`, et déclenche tous les `NoteOn` simultanément.

---

## 7. Rendu interactif (Verovio WASM) & correspondance SVG ↔ MIDI
* **CSP Tauri requise** : `script-src 'self' 'wasm-unsafe-eval'` pour autoriser l'exécution de Verovio WASM.
* **Index des notes (`NoteIndex`)** :
```ts
export interface NoteEntry {
  id: string;
  partId: string;
  measureNumber: number;
  beatPosition: number;   // Position absolue en noires depuis le début
  durationBeats: number;
  midiPitch: number;      // Avant octave_offset et transposition
}
```
* Un écouteur `pointerdown` sur le SVG remonte au parent `<g class="note">` le plus proche, lit son `id` et interroge `NoteIndex`.

---

## 8. Algorithme du pointeur au tempo et recalage tactile
Lorsque le mode **Suivi de tempo** est actif, un curseur se déplace à 60 fps (`requestAnimationFrame`) :
$$b(t) = b_{\text{anchor}} + (t - t_{\text{anchor}}) \times \frac{\text{BPM}}{60}$$

À chaque tap sur une note $N_k$ (position $b_k$) à l'instant $t_k$ :
1. **Premier tap** (ou si $t_k - t_{k-1} > 12\text{ s}$, ou si $b_k \le b_{k-1}$) : recalage simple ($b_{\text{anchor}} \leftarrow b_k$, $t_{\text{anchor}} \leftarrow t_k$), BPM inchangé.
2. **Tap suivant valide** ($b_k > b_{k-1}$ et $0 < \Delta t \le 12\text{ s}$) :
   $$\text{BPM}_{\text{raw}} = \frac{b_k - b_{k-1}}{t_k - t_{k-1}} \times 60$$
   * **Garde-fou** : si $\text{BPM}_{\text{raw}} \notin [30, 220]$, traiter comme un simple recalage.
   * **Lissage** : moyenne mobile pondérée :
     $$\text{BPM}_{\text{new}} = 0.65 \cdot \text{BPM}_{\text{raw}} + 0.35 \cdot \text{BPM}_{\text{current}}$$
   * Mise à jour de l'ancre : $b_{\text{anchor}} \leftarrow b_k$, $t_{\text{anchor}} \leftarrow t_k$.

---

## 9. Connexion Google Drive (API REST v3 + OAuth 2.0 PKCE)
* **Flux OAuth 2.0 PKCE** (sans secret embarqué) :
  * **macOS / Windows** : navigateur système + serveur HTTP de callback temporaire sur `127.0.0.1:<port>`.
  * **Android** : schéma d'URI personnalisé `fr.choralreader.app:/oauth2redirect`.
  * **Web PWA** : Google Identity Services côté client.
* **Scopes** : `https://www.googleapis.com/auth/drive.file` (par défaut) + `drive.readonly` en option pour parcourir un dossier partagé de chorale.
* **Stockage des jetons** : trousseau natif de l'OS via `keyring` (Keychain, Credential Manager, Android Keystore).
* **Organisation Drive** : dossier `ChoralReader/` contenant `scores/` et `books/`.
* **Endpoints utilisés** : `GET /drive/v3/files`, `GET /drive/v3/files/{id}?alt=media`, `POST/PATCH /upload/drive/v3/files?uploadType=multipart`, `POST /drive/v3/files/{id}/permissions`.

---

## 10. Commandes IPC Tauri (`src-tauri/src/lib.rs`)
* `import_pdf(path: String) -> ScoreSummary`
* `load_project(path: String) -> ProjectPayload`
* `save_project(path: String, meta: ProjectMeta, musicxml?: String)`
* `play_single_note(part_id: String, midi_pitch: u8, duration_ms?: u32)`
* `play_starting_chord(notes: Vec<StartingChordNote>, duration_ms?: u32)`
* `stop_note(part_id: String, midi_pitch: u8)`
* `stop_all_notes(immediate?: bool)`
* `transport_control(action: Play | Pause | Stop | SeekBeat | SetLoop)`
* `set_mix(part_id: String, mode: MixMode, octave_offset: i8, gm_program?: u8)`
* `set_bpm(bpm: f32)`
* `list_books() -> Vec<BookPayload>`
* `save_book(book: BookPayload)`
* `export_choralbook(book_id: String, dest_path: String)`
* `import_choralbook(src_path: String) -> BookSummary`
* `gdrive_connect() / gdrive_disconnect()`
* `gdrive_list_folder(folder_id?: String) -> Vec<DriveFileItem>`
* `gdrive_download_file(file_id: String, dest_name: String) -> String`
* `gdrive_push_book(book_id: String, folder_id?: String) -> DriveFileItem`
* `gdrive_share_book(file_id: String, role: "reader" | "writer", email?: String) -> String`

---

## 11. Contraintes et points de vigilance
* **Poids estimé de l'app native** : 150 à 300 Mo (modèle ONNX + SoundFont `.sf2`).
* **Performances mobile** : l'OMR local sur Android prend ~10–30 s/page ; la préparation sur Mac/PC puis transfert `.choralbook` (local ou Drive) contourne cette attente.
* **Dépendances Cargo principales** : `tauri = "2"`, `tauri-plugin-dialog = "2"`, `tauri-plugin-fs = "2"`, `serde`, `serde_json`, `rustysynth = "1.3.8"`, `cpal = "0.15"`, `zip = "2"`, `reqwest = "0.12"` (features `json`, `multipart`), `tokio = "1"`.
* **Build Web PWA** : `vite-plugin-pwa` activé uniquement en `--mode web` (`outDir: "dist-web"`, `maximumFileSizeToCacheInBytes: 15 * 1024 * 1024` pour Verovio WASM).