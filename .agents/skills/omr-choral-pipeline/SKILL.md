---
name: omr-choral-pipeline
description: >-
  Use this skill when modifying, debugging, or benchmarking the local PDF-to-MusicXML
  optical music recognition pipeline in src-tauri/src/omr.rs, src-tauri/src/homr_onnx.rs,
  or src-tauri/src/omr_eval.rs (rasterization, curved scan unwarping, staff/system detection,
  voice label and time signature extraction, ONNX inference, barline consensus, or pitch grounding).
---

# Pipeline OMR choral local (`What's The Part!`)

Tout le pipeline PDF → MusicXML s'exécute **100 % en local et hors ligne** en Rust pur (`hayro 0.10` + `ort 2.0` ONNX Runtime avec les poids `homr` `encoder.onnx` / `decoder.onnx`).

## Étapes du pipeline (`src-tauri/src/omr.rs`)

1. **Rastérisation & prétraitement par page (`rasterize_single_pdf_page`)**
   - Rendu multi-thread via `hayro` (`220` / `300` / `360` DPI selon le profil matériel `compact` / `balanced` / `high_precision`).
   - **Garde-fou pages numériques propres (`is_uniform_clean_white_page`)** : si `>= 82 %` des pixels sont `>= 248`, saute `normalize_scan_illumination` et le plancher de seuil `185` même si `curved_scan_mode` est coché.
   - **Redressement parabolique (`unwarp_parabolic_scan_page`)** :
     - Actif uniquement quand `curved_scan_mode == true` (photos de livrets / scans gondolés, ex. *In This Heart*).
     - Filtre médian vertical strict sur les courbes `(a, b)` pour éviter qu'une portée chargée en doubles-croches n'introduise une fausse courbure.
     - **Garde-fou anti-régression** : exécute les 2 passes sur une copie et n'accepte le résultat que si le nombre de portées 5 lignes détectées augmente ou que `staff_detection_quality_score` progresse nettement (`+0.12`).

2. **Détection des portées, systèmes et métadonnées vectorielles PDF**
   - `detect_five_line_staves` (3 passes adaptatives) + `group_staves_into_systems` (barre verticale gauche + fusion anti-coupure sur scan) + `straighten_systems_in_page` (redressement par système).
   - **Étiquettes de pupitres de marge gauche (`extract_staff_labels_from_pdf_page`)** : extrait le texte vectoriel à gauche de `staff.x_min` (ex. `Soli`, `Soprano`/`S.`, `Alto 1`/`A1`, `Alto 2`/`A2`, `Ténor`/`T.`, `Basse`/`B.`) pour nommer automatiquement les voix (`build_choral_parts_from_pages`) et verrouiller l'affectation des systèmes partiels.
   - **Chiffrages de mesure explicites (`extract_staff_time_sigs_from_pdf_page`)** : détecte les paires empilées `(numérateur, dénominateur)` (ASCII ou SMuFL `U+E080..=U+E08B`) dans l'en-tête de chaque portée (`7/4`, `5/4`, `12/8`, `6/8`, `4/4`, `2/2`…), puisque le vocabulaire `homr` n'émet que le dénominateur (`timeSignature/4`).
   - **Tempo initial (`detect_tempo_from_pdf_bytes`)** : lit les indications métronomiques (`♩ = 86`, `Moderate speed (q = 60)`, fourchettes `116-124`) dans les premières pages du PDF.

3. **Inférence ONNX parallèle & réconciliation inter-voix**
   - Pool de workers `LocalOnnxOmrBackend` calibré automatiquement sur CPU/RAM (`eco` / `auto` / `performance`).
   - `reconcile_score_clefs_and_keys_with_labels` + `assign_system_staves_to_voices` :
     - Priorité 1 : correspondance d'étiquette PDF complète/abrégée (`Soli` ≠ `S.`, `A1` ↔ `Alto 1`, `A2` ↔ `Alto 2`).
     - Priorité 2 : correspondance de clef (`G2`, `G2_8vb`, `F4`).
     - Priorité 3 : continuité des voix qui **chantaient réellement** (avec notes) au système précédent (évite qu'une voix muette masquée comme `Soli` ne décale les autres voix même sur un scan sans texte).
     - Harmonise les armures par système en préservant les vraies modulations (suivi `system_trailing_keys` et super-majorité `>= 60 %`).
     - Injecte/enrichit `timeSignature/{beats}/{denom}` depuis `staff_time_sigs`.

4. **Barres internes, alignement pixel & carte `omr_map.json`**
   - `detect_internal_barlines_on_staff` : rejette les hampes de notes pleines et blanches creuses (`evaluate_hollow_notehead_at`), accepte les barres de reprise épaisses `:||:` en milieu de portée (`bar_w <= 0.75 * unit`), mais ignore les barres d'ouverture `||:` en tout début de système (`bar_w >= 5 && x < x_min + 10.5 * unit`).
   - `compute_system_consensus_barlines_with_ticks` : combine votes `homr`, barres pixel et durée totale attendue par mesure (`expected_measure_ticks`) afin qu'une sous-barre en pointillés (ex. découpe `4+3` en `7/4`) ne coupe pas une mesure en deux.
   - `verify_and_correct_note_pitches_from_pixels` : recale les hauteurs et rondes sur les pixels réels de la portée.
   - Chaque mesure de chaque voix est indexée dans `omr_map.json` (avec fallback ancré `resolve_measure_location_in_map` pour les archives plus anciennes).

5. **Paroles depuis la couche texte des PDF numériques (`src-tauri/src/lyrics.rs`)**
   - `extract_page_text_tokens` : mots positionnés via la chasse réelle des glyphes (`/Widths`, `/W` CID, sinon estimation), `Tc`/`Tw`/`Tz`, crénages `TJ` et avance de la matrice de texte après chaque `Tj`.
   - `collect_staff_lyric_lines` : texte sous chaque portée (bande bornée par la portée suivante, resserrée à `8u` sous la dernière portée de la page). **Une seule ligne de paroles par portée** : la plus haute dont la majorité des syllabes tombe sous des notes (les bas de page, copyright et consignes sont ignorés). Les indications en italique (`cresc.`, `rit.`…) sont écartées.
   - **Aucun dictionnaire** : le texte est conservé tel qu'imprimé ; seuls les tirets de coupe en bord de mot (`glo-`, `-`) et les prolongations (`a___`) deviennent `<syllabic>` / `<extend/>`. Les tirets et prolongations **dessinés en traits** (MuseScore) sont détectés sur le raster (`detect_drawn_hyphens_and_extenders`).
   - `build_staff_slots` : abscisse des notes = têtes détectées (`detect_filled/hollow/whole_noteheads_in_span`), sinon estimation rythmique ; `monotone_align_by` associe les syllabes aux notes (ordre préservé, notes de mélisme laissées libres).
   - **Piège du décalage d'une note** : la détection voit de fausses têtes (altérations de l'armure juste après la clef, silences) et en rate (notes liées). Apparier têtes et notes par position estimée seule décale toutes les paroles d'une note vers la droite. `fit_printed_to_heads` cherche la transformation `x ≈ a + b·estimation` (décalage + étirement) et apparie dans l'ordre en pesant surtout la **hauteur** : position de la tête sur la portée vs note écrite (`clef_bottom_line_diatonic`) ; têtes de la zone d'armure de la 1re mesure pénalisées.
   - Sur scan, une syllabe collée à la suivante par son tiret (« may-be ») est séparée (`tokens_to_syllables`, `from_scan` seulement) ; la hauteur de texte admise monte à `5u`.
   - Banc de diagnostic sur une partition importée (`.choral` dézippé) : `LYRICS_CHORAL_DIR=… LYRICS_DATA_DIR=<données appli> [LYRICS_DEBUG=1] [LYRICS_PAGE=3] cargo test --release --lib placement_debug -- --ignored --nocapture` → `debug.musicxml`. Indicateur utile : mesures dont la 1re note chantée n'a pas de parole alors que les suivantes en ont.
   - **Scans (`src-tauri/src/lyrics_ocr.rs`)** : si le PDF ne contient aucun texte, `find_lyric_line_candidates` repère jusqu'à 4 bandes de texte candidates sous chaque portée (profil d'encre, longs traits ignorés, bandes prises de la plus encrée à la moins encrée ; une bande ne remonte pas sur celle retenue au-dessus) — les têtes de notes graves sous la portée d'une voix aiguë forment souvent la 1re bande — ; `LyricsOcr::read_page_tokens` lit chacune et garde la plus lisible (confiance × lettres, ≥ 0,5 et ≥ 2 lettres) ; `LyricsOcr` lit avec PP-OCRv5 latin (ONNX `[N,3,48,W]` → CTC `[N,T,504]`, révision Hugging Face figée + SHA-256) sur 3 variantes d'image (brute, contrastée, Otsu) et garde la plus sûre ; la position de chaque caractère vient du pas CTC. Bruit filtré (`is_lyric_char`), tirets dessinés non détectés sur scan (seuls les tirets lus comptent). Module optionnel `models/lyrics/` (~8 Mo) installé depuis la fenêtre d'import.
   - **Édition dans l'éditeur de mesure** : `EditableMeasureEvent.lyric` porte la syllabe du couplet 1 sous forme imprimée (`Glo-`, `a_`, `men.`), lue par `lyric_display_from_note_xml` et réécrite par `write_event_lyrics_into_measure` ; la syllabique est recalculée d'après les tirets et la mesure précédente (`in_word_before_measure`), puis la mesure suivante est recalée (`resync_following_syllabic`). Les couplets 2+ sont conservés (`carry_over_measure_lyrics`). Logique miroir dans `webAdapter.ts`.

## Validation

```bash
cd src-tauri
cargo test --lib omr::tests
cargo test --lib lyrics::tests lyrics_ocr::tests
# Scans : ajouter LYRICS_OCR_DIR=<dossier contenant latin_rec.onnx + latin_dict.txt> au banc real_pdf_lyrics
# Banc paroles sur vrais PDF (lent, modèles requis) :
LYRICS_PDF_DIR=… LYRICS_MODELS_DIR=… cargo test --release --lib real_pdf_lyrics -- --ignored --nocapture
# Banc synthétique de précision MusicXML -> PDF -> OMR (optionnel, lent) :
cargo test --lib benchmark_choral_stress_suite_clean_and_scanned -- --ignored --nocapture
```

## Règles de vigilance

- **Toujours tester en non-régression** les cas réels critiques lors d'un changement OMR :
  - Scans gondolés (`curved_scan_mode: true`) vs PDF vectoriels propres (même avec `curved_scan_mode: true` resté coché).
  - Systèmes partiels / portées masquées (`Soli` absent sur systèmes intermédiaires, entrées progressives `[S] -> [S,T] -> [S,A,T]`).
  - Mesures asymétriques (`7/4`, `5/4`) avec voix supérieures en silence entier et sous-barres pointillées.
