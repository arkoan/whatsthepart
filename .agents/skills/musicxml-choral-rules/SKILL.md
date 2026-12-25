---
name: musicxml-choral-rules
description: >-
  Use this skill when modifying MusicXML 3.1 generation, rhythmic integrity checks,
  odd time signatures, triplets, ties/slurs, accidentals, or targeted single-measure
  replacement in src-tauri/src/homr_musicxml.rs or src/services/musicxml.ts.
---

# Règles MusicXML chorales (`What's The Part!`)

Le fichier `src-tauri/src/homr_musicxml.rs` transforme les flux de symboles décodés en un document **MusicXML 3.1 (`score-partwise`)** en système ouvert (un `<part>` par pupitre) et assure l'édition chirurgicale d'une mesure isolée.

## Invariants musicaux

1. **Résolution rythmique (`divisions = 48`)**
   - `DIVISIONS_PER_QUARTER = 48`, `WHOLE_NOTE_TICKS = 192`.
   - Divisible exactement par `2, 3, 4, 6, 8, 12, 16, 24, 48` (notes pointées, doubles-pointées et triolets sans erreur d'arrondi).
   - Lors de l'édition manuelle d'une mesure contenant des triolets sur un XML importé ayant un `divisions` non divisible par 3, `replace_measure_in_musicxml` met automatiquement à l'échelle `<divisions>` (multiple de 48).

2. **Chiffrages de mesure & mesures asymétriques**
   - Support natif de `timeSignature/<beats>/<beat_type>` (ex. `timeSignature/7/4`) **et** de l'inférence depuis la durée des mesures lorsque seul le dénominateur est présent (`timeSignature/4`).
   - `infer_beats_from_measure` autorise les mesures asymétriques chorales : `5/4`, `7/4`, `5/8`, `7/8` en plus des mesures binaires/ternaires/composées (`2/4`, `3/4`, `4/4`, `6/4`, `3/8`, `6/8`, `9/8`, `12/8`, `2/2`, `3/2`).
   - **Vote inter-voix (`synchronize_time_signatures_across_parts` et `enforce_time_signature_integrity`)** : les voix qui portent des **notes réelles** priment systématiquement sur les voix muettes en silence entier (`rest_1`), qui n'apportent aucune information de numérateur.
   - **Anacrouse (levée)** : en mesure 1, si toutes les voix actives partagent une même durée `<= 75 %` de la mesure, l'anacrouse est préservée intacte.

3. **Liaisons de tenue (`<tie>`), liaisons de phrasé (`<slur>`) et altérations**
   - Deux notes consécutives de même hauteur reliées par un arc sont converties en `<tie type="start"/>` / `<tie type="stop"/>` (`convert_same_pitch_slurs_to_ties`). Les liaisons ne traversent jamais un silence (`sanitize_slurs`).
   - **Liaisons inter-mesures et sauts de ligne (`<print new-system="yes"/>`)** :
     - Les sauts de système sont synchronisés entre toutes les voix pour coller à la mise en page originale.
     - Une note liée à travers une barre de mesure ou un saut de ligne conserve son altération (et réémet un bécarre/altération de rappel après saut de ligne si nécessaire, `recompute_accidentals_for_voice`).
   - Côté lecture audio (`src/services/verovioEngine.ts`), les notes liées marquées `isTiedContinuation` ne sont pas ré-attaquées et leur durée s'additionne dans `soundDurationBeats` de la première note. Une liaison de phrasé entre deux notes voisines de même hauteur (souvent laissée telle quelle après une édition de hauteur) est traitée comme une prolongation (`slursOnSamePitchAsTies`) ; voir `choral-audio-engine` pour les notes coulées.
   - **Une prolongation exige les deux bouts** : `tie_start` sur la note **et** `tie_stop` sur la suivante de même `step`/`octave`. Un départ seul est effacé à l'écriture (`sanitize_ties`) ou ignoré par Verovio (« ties left open ») et la note est rejouée. Côté chant (`singing.rs`), l'arrivée d'une prolongation (`SungNote.tied`) et une note sans syllabe à la même hauteur prolongent la note précédente dans `build_phrases`.

4. **Triolets**
   - `recover_untagged_triplets` détecte et reconstruit les groupes de 3 croches ligaturées non taguées et émet `<time-modification>` + `<notations><tuplet type="start|stop"/></notations>`.

5. **Édition chirurgicale d'une mesure (`extract_editable_measure_from_musicxml` / `replace_measure_in_musicxml`)**
   - Préserve toutes les autres mesures et voix intactes.
   - Synchronise automatiquement la liaison sortante de la dernière note d'une mesure avec la première note de la mesure suivante (et inversement), et propage un éventuel bécarre lié. `replace_measure_in_musicxml_with_options(..., sync_adjacent = false)` (web : `replaceWebMeasureInXml(..., syncAdjacent)`, adapter : `{ syncAdjacent: false }`) désactive cette synchronisation quand l'appelant écrit lui-même les deux bouts (outil Liaison, liaison de phrasé sur plusieurs mesures).
   - Permet d'appliquer un changement d'armure ou de chiffrage à toutes les voix (`apply_key_time_to_all_parts`).
   - **Ligatures recalculées** à chaque réécriture (`auto_beam_by_beat`, web : `src/services/beams.ts`) : croches et plus courtes groupées par temps (noire ; noire pointée en 6/8, 9/8, 12/8 ; toute la mesure en 3/8), coupées par silences et figures longues ; triolets ligaturés par triolet ; seulement `<beam number="1">` (Verovio déduit les ligatures secondaires des doubles croches).

## Validation

```bash
cd src-tauri
cargo test --lib homr_musicxml::tests
cargo test --lib omr::tests::seven_four_time_signature_preserved_via_pdf_header_and_inferred_with_silent_top_voices
```
