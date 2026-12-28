# What's The Part! — Guide projet pour agents

**What's The Part!** est un lecteur de partitions chorales (système ouvert : une portée par voix) multiplateforme (**Tauri v2** Rust + React/TypeScript sur macOS/Windows/Android et **Web PWA statique** via `PlatformAdapter`).

## Conventions permanentes

1. **Vocabulaire orienté musicien (zéro jargon technique dans l'UI)** :
   - Ne jamais afficher *Verovio*, *WASM*, *OMR*, *ONNX*, *hayro*, *Raster*, *.choralbook* ou *DPI* dans les textes visibles par l'utilisateur.
   - Utiliser : *Partition*, *Original*, *Pupitres*, *En avant (`A`)*, *Solo (`S`)*, *Égal (`E`)*, *Muet (`M`)*, *Book*, *Qualité de lecture*, *Relecture approfondie automatique*.
2. **Design & ergonomie** :
   - Interface légère, *flat design* aux accents vert émeraude (`#10b981` / `#059669`), espace maximal dédié à la partition.
   - Menus déroulants / popovers rendus via `createPortal(..., document.body)` en `position: fixed; z-index: 9999;` lorsqu'ils proviennent d'un panneau défilant (`MixerPanel`).
3. **Architecture double cible** :
   - Tout appel natif (audio, fichiers, Books, import PDF, réanalyse) passe exclusivement par `PlatformAdapter` (`src/platform/tauriAdapter.ts` et `src/platform/webAdapter.ts`).
   - Assistant Claude : connecteur MCP pour Claude Desktop (exécutable de l'application lancé avec `--mcp`), relayé par un pont local vers la partition ouverte ; outils définis une seule fois dans `src/assistant/tools.json` (voir `docs/assistant-claude.md`).
4. **Tests & validation obligatoires avant commit** :
   - Frontend Tauri + PWA : `npm run build && npm run build:web`
   - Logique frontend (déroulé des reprises, séquenceur de lecture) : `npm test`
   - Cœur Rust : `cargo test --lib` (dans `src-tauri/`)

## Skills métier disponibles (`.agents/skills/`)

- **`omr-choral-pipeline`** : pipeline PDF → MusicXML 100 % local (`hayro`, redressement parabolique, détection de portées/systèmes, étiquettes et chiffrages PDF, `homr` ONNX, barres de reprise/pointillées, banc `omr_eval`).
- **`musicxml-choral-rules`** : génération MusicXML 3.1, intégrité rythmique, mesures asymétriques (`5/4`, `7/4`, `7/8`), triolets, liaisons inter-mesures/sauts de ligne, édition ciblée d'une mesure.
- **`choral-audio-engine`** : moteur audio `cpal` + `rustysynth` sans clic, mixage `S/A/E/M`, slider volume par voix, octaveur, timbres GM, accord de départ, liaisons à la lecture (notes tenues, notes coulées par glissé de hauteur), parité Web Audio et **chant de synthèse** (voix DiffSinger, pistes chantées mixées en temps réel).
- **`score-viewer-ux`** : rendu SVG interactif, curseur rouge invariant au zoom, synchronisation côte à côte, éditeur visuel sur portée par glisser-déposer et préférences applicatives.
- **`tauri-pwa-release`** : builds Tauri v2 + PWA, menu natif macOS, icônes multiplateformes + Dock macOS, persistance des tempos/Books et checklist de release.
