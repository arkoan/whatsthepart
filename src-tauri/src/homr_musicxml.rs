use std::collections::HashMap;

use crate::homr_onnx::DecodedSymbol;
use crate::models::PartConfig;

/// 48 divisions par noire : divisible par 2, 3, 4, 6, 8, 12, 16, 24 et 48
/// (couvre notes pointées, doubles-pointées et triolets sans arrondi).
const DIVISIONS_PER_QUARTER: u32 = 48;
const WHOLE_NOTE_TICKS: u32 = DIVISIONS_PER_QUARTER * 4; // 192

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClefInfo {
    sign: char,
    line: u8,
    octave_change: i8,
}

impl Default for ClefInfo {
    fn default() -> Self {
        Self {
            sign: 'G',
            line: 2,
            octave_change: 0,
        }
    }
}

#[derive(Debug, Clone)]
enum MeasureEvent {
    Note {
        step: char,
        alter: i8,
        octave: i8,
        duration_ticks: u32,
        note_type: &'static str,
        dots: u8,
        is_chord: bool,
        is_grace: bool,
        tuplet: Option<(u32, u32)>,
        accidental_display: Option<&'static str>,
        beam: Option<&'static str>,
        slur_start: bool,
        slur_stop: bool,
        tie_start: bool,
        tie_stop: bool,
    },
    Rest {
        duration_ticks: u32,
        note_type: &'static str,
        dots: u8,
        is_measure_rest: bool,
        tuplet: Option<(u32, u32)>,
    },
}

#[derive(Debug, Clone, Default)]
struct ParsedMeasure {
    clef_change: Option<ClefInfo>,
    key_fifths: Option<i8>,
    time_sig: Option<(u8, u8)>,
    events: Vec<MeasureEvent>,
    right_barline: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
struct ParsedDuration {
    ticks: u32,
    note_type: &'static str,
    dots: u8,
    is_grace: bool,
    is_whole_measure: bool,
    tuplet: Option<(u32, u32)>,
}

/// Reconstruit un document MusicXML 3.1 (`score-partwise`) en système ouvert chorale
/// à partir des suites de symboles `homr` reconnues pour chaque voix (`part_symbols[part_idx]`).
pub fn build_musicxml_from_homr_parts(
    title: &str,
    parts: &[PartConfig],
    part_symbols: &[Vec<DecodedSymbol>],
    default_bpm: u32,
) -> (String, usize) {
    let mut parsed_parts: Vec<Vec<ParsedMeasure>> = Vec::with_capacity(parts.len());
    let mut total_notes_recognized = 0usize;

    for (idx, part) in parts.iter().enumerate() {
        let symbols = part_symbols
            .get(idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let default_clef = infer_default_clef(part, idx, parts.len());
        let (measures, note_count) = parse_voice_symbols(symbols, default_clef);
        total_notes_recognized += note_count;
        parsed_parts.push(measures);
    }

    let max_measures = parsed_parts
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .max(1);

    let mut xml = String::with_capacity(8192);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(
        "<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 3.1 Partwise//EN\" \
         \"http://www.musicxml.org/dtds/partwise.dtd\">\n",
    );
    xml.push_str("<score-partwise version=\"3.1\">\n");
    xml.push_str(&format!(
        "  <work><work-title>{}</work-title></work>\n",
        escape_xml(title)
    ));
    xml.push_str("  <part-list>\n");
    xml.push_str(
        "    <part-group type=\"start\" number=\"1\">\
         <group-symbol>bracket</group-symbol><group-barline>yes</group-barline>\
         </part-group>\n",
    );
    for part in parts {
        xml.push_str(&format!(
            "    <score-part id=\"{}\"><part-name>{}</part-name></score-part>\n",
            escape_xml(&part.part_id),
            escape_xml(&part.label)
        ));
    }
    xml.push_str("    <part-group type=\"stop\" number=\"1\"/>\n");
    xml.push_str("  </part-list>\n");

    for (part_idx, part) in parts.iter().enumerate() {
        let default_clef = infer_default_clef(part, part_idx, parts.len());
        let measures = &parsed_parts[part_idx];

        xml.push_str(&format!(
            "  <part id=\"{}\">\n",
            escape_xml(&part.part_id)
        ));

        for m_idx in 0..max_measures {
            let measure_num = m_idx + 1;
            xml.push_str(&format!("    <measure number=\"{measure_num}\">\n"));

            let measure = measures.get(m_idx);
            let need_attributes = m_idx == 0
                || measure
                    .map(|m| m.clef_change.is_some() || m.key_fifths.is_some() || m.time_sig.is_some())
                    .unwrap_or(false);

            if need_attributes {
                xml.push_str("      <attributes>\n");
                if m_idx == 0 {
                    xml.push_str(&format!(
                        "        <divisions>{DIVISIONS_PER_QUARTER}</divisions>\n"
                    ));
                    let fifths = measure.and_then(|m| m.key_fifths).unwrap_or(0);
                    xml.push_str(&format!("        <key><fifths>{fifths}</fifths></key>\n"));
                    let (beats, beat_type) = measure.and_then(|m| m.time_sig).unwrap_or((4, 4));
                    xml.push_str(&format!(
                        "        <time><beats>{beats}</beats><beat-type>{beat_type}</beat-type></time>\n"
                    ));
                    let clef = measure.and_then(|m| m.clef_change).unwrap_or(default_clef);
                    write_clef_xml(&mut xml, clef);
                } else if let Some(m) = measure {
                    if let Some(fifths) = m.key_fifths {
                        xml.push_str(&format!("        <key><fifths>{fifths}</fifths></key>\n"));
                    }
                    if let Some((beats, beat_type)) = m.time_sig {
                        xml.push_str(&format!(
                            "        <time><beats>{beats}</beats><beat-type>{beat_type}</beat-type></time>\n"
                        ));
                    }
                    if let Some(clef) = m.clef_change {
                        write_clef_xml(&mut xml, clef);
                    }
                }
                xml.push_str("      </attributes>\n");
            }

            if m_idx == 0 && part_idx == 0 {
                xml.push_str(&format!(
                    "      <direction placement=\"above\"><direction-type><metronome>\
                     <beat-unit>quarter</beat-unit><per-minute>{default_bpm}</per-minute>\
                     </metronome></direction-type><sound tempo=\"{default_bpm}\"/></direction>\n"
                ));
            }

            let has_events = measure.map(|m| !m.events.is_empty()).unwrap_or(false);
            if let Some(m) = measure {
                for ev in &m.events {
                    write_event_xml(&mut xml, ev);
                }
            }
            if !has_events {
                xml.push_str(&format!(
                    "      <note><rest measure=\"yes\"/><duration>{WHOLE_NOTE_TICKS}</duration><voice>1</voice><type>whole</type></note>\n"
                ));
            }

            if let Some(bar_style) = measure.and_then(|m| m.right_barline) {
                xml.push_str(&format!(
                    "      <barline location=\"right\"><bar-style>{bar_style}</bar-style></barline>\n"
                ));
            } else if m_idx + 1 == max_measures {
                xml.push_str(
                    "      <barline location=\"right\"><bar-style>light-heavy</bar-style></barline>\n",
                );
            }

            xml.push_str("    </measure>\n");
        }

        xml.push_str("  </part>\n");
    }

    xml.push_str("</score-partwise>\n");
    (xml, total_notes_recognized)
}

fn parse_voice_symbols(
    symbols: &[DecodedSymbol],
    default_clef: ClefInfo,
) -> (Vec<ParsedMeasure>, usize) {
    let mut measures: Vec<ParsedMeasure> = Vec::new();
    let mut current = ParsedMeasure::default();
    let mut current_clef = default_clef;
    let mut emitted_clef: Option<ClefInfo> = None;
    let mut current_key_fifths: i8 = 0;
    let mut emitted_key_fifths: Option<i8> = None;
    let mut current_octave_shift: i8 = 0;
    let mut measure_accidentals: HashMap<(char, i8), i8> = HashMap::new();
    let mut pending_chord = false;
    let mut note_count = 0usize;
    let mut current_time_sig: (u8, u8) = (4, 4);
    let mut pending_beat_type: Option<u8> = None;

    for sym in symbols {
        let tok = sym.rhythm.as_str();
        if tok == "PAD" || tok == "BOS" || tok == "EOS" || tok == "." || tok == "_" {
            continue;
        }

        if tok == "chord" {
            pending_chord = true;
            continue;
        }

        if let Some(clef) = parse_clef_token(tok) {
            current_clef = clef;
            if emitted_clef != Some(clef) {
                current.clef_change = Some(clef);
                emitted_clef = Some(clef);
            }
            continue;
        }

        if let Some(rest_key) = tok.strip_prefix("keySignature_") {
            if let Ok(fifths) = rest_key.parse::<i8>() {
                let clamped = fifths.clamp(-7, 7);
                current_key_fifths = clamped;
                if emitted_key_fifths != Some(clamped) {
                    current.key_fifths = Some(clamped);
                    emitted_key_fifths = Some(clamped);
                }
            }
            continue;
        }

        if let Some(denom_str) = tok.strip_prefix("timeSignature/") {
            if let Ok(denom) = denom_str.parse::<u8>() {
                let valid_denom = match denom {
                    1 | 2 | 4 | 8 | 16 => denom,
                    _ => 4,
                };
                pending_beat_type = Some(valid_denom);
                let default_beats = if valid_denom == 8 { 6 } else { 4 };
                current_time_sig = (default_beats, valid_denom);
                current.time_sig = Some(current_time_sig);
            }
            continue;
        }

        if tok == "octaveShift_8va" {
            current_octave_shift = 1;
            continue;
        }
        if tok == "octaveShift_8vb" {
            current_octave_shift = -1;
            continue;
        }
        if tok == "octaveShiftStop" {
            current_octave_shift = 0;
            continue;
        }

        if matches!(
            tok,
            "barline"
                | "doublebarline"
                | "bolddoublebarline"
                | "repeatStart"
                | "repeatEnd"
                | "repeatEndStart"
        ) {
            if !current.events.is_empty() {
                if let Some(denom) = pending_beat_type.take() {
                    if let Some(inferred_beats) = infer_beats_from_measure(&current, denom) {
                        current_time_sig = (inferred_beats, denom);
                        current.time_sig = Some(current_time_sig);
                    }
                }
                if tok == "doublebarline" {
                    current.right_barline = Some("light-light");
                } else if tok == "bolddoublebarline" {
                    current.right_barline = Some("light-heavy");
                }
                measures.push(current);
                current = ParsedMeasure::default();
                measure_accidentals.clear();
                pending_chord = false;
            }
            continue;
        }

        if let Some(kern) = tok.strip_prefix("note_") {
            let Some((step, written_octave)) = parse_pitch_token(&sym.pitch) else {
                pending_chord = false;
                continue;
            };

            let sounding_octave =
                (written_octave + current_clef.octave_change + current_octave_shift).clamp(0, 8);
            let dur = parse_kern_duration(kern, current_time_sig);

            // Dans `homr`, `lift` encode l'altération réelle sonnante (`#` = +1, `b` = -1, `_`/`N` = 0).
            // On n'affiche `<accidental>` que lorsque cette altération diffère de l'état courant
            // de l'armure ou d'une altération précédente dans la même mesure.
            let expected_alter = measure_accidentals
                .get(&(step, sounding_octave))
                .copied()
                .unwrap_or_else(|| key_signature_alter(current_key_fifths, step));

            let actual_alter = match sym.lift.as_str() {
                "#" => 1,
                "##" => 2,
                "b" => -1,
                "bb" => -2,
                "N" => 0,
                _ => 0,
            };

            let accidental_display = if actual_alter != expected_alter {
                measure_accidentals.insert((step, sounding_octave), actual_alter);
                match actual_alter {
                    2 => Some("double-sharp"),
                    1 => Some("sharp"),
                    0 => Some("natural"),
                    -1 => Some("flat"),
                    -2 => Some("flat-flat"),
                    _ => None,
                }
            } else {
                None
            };

            let (slur_start, slur_stop, beam) = parse_slur_and_beam(&sym.slur);

            let is_chord = pending_chord && !current.events.is_empty();
            pending_chord = false;

            current.events.push(MeasureEvent::Note {
                step,
                alter: actual_alter,
                octave: sounding_octave,
                duration_ticks: dur.ticks,
                note_type: dur.note_type,
                dots: dur.dots,
                is_chord,
                is_grace: dur.is_grace,
                tuplet: dur.tuplet,
                accidental_display,
                beam,
                slur_start,
                slur_stop,
                tie_start: false,
                tie_stop: false,
            });
            note_count += 1;
            continue;
        }

        if let Some(kern) = tok.strip_prefix("rest_") {
            pending_chord = false;
            if kern.ends_with('m') {
                let count = kern
                    .trim_end_matches('m')
                    .parse::<usize>()
                    .unwrap_or(2)
                    .clamp(1, 8);
                for _ in 0..count {
                    if !current.events.is_empty() {
                        measures.push(current);
                        current = ParsedMeasure::default();
                        measure_accidentals.clear();
                    }
                    let measure_ticks = measure_duration_ticks(current_time_sig);
                    current.events.push(MeasureEvent::Rest {
                        duration_ticks: measure_ticks,
                        note_type: "whole",
                        dots: 0,
                        is_measure_rest: true,
                        tuplet: None,
                    });
                    measures.push(current);
                    current = ParsedMeasure::default();
                    measure_accidentals.clear();
                }
                continue;
            }

            let dur = parse_kern_duration(kern, current_time_sig);
            current.events.push(MeasureEvent::Rest {
                duration_ticks: dur.ticks,
                note_type: dur.note_type,
                dots: dur.dots,
                is_measure_rest: dur.is_whole_measure,
                tuplet: dur.tuplet,
            });
        }
    }

    if !current.events.is_empty() || measures.is_empty() {
        if let Some(denom) = pending_beat_type.take() {
            if let Some(inferred_beats) = infer_beats_from_measure(&current, denom) {
                current.time_sig = Some((inferred_beats, denom));
            }
        }
        measures.push(current);
    }

    convert_same_pitch_slurs_to_ties(&mut measures);
    sanitize_slurs(&mut measures);
    sanitize_beams(&mut measures);
    (measures, note_count)
}

/// Décode le token combiné `slur` de `homr` (ex. `beamStart_slurStart`, `slurStart_slurStop`).
fn parse_slur_and_beam(token: &str) -> (bool, bool, Option<&'static str>) {
    if token.is_empty() || token == "." || token == "_" {
        return (false, false, None);
    }
    let slur_start = token.contains("slurStart");
    let slur_stop = token.contains("slurStop");
    let beam = if token.contains("beamStart") {
        Some("begin")
    } else if token.contains("beamContinue") {
        Some("continue")
    } else if token.contains("beamStop") {
        Some("end")
    } else {
        None
    };
    (slur_start, slur_stop, beam)
}

/// Passe inspirée de `homr/music_xml/passes.py::convert_ties` :
/// `homr` prédit liaisons de phrasé et liaisons de prolongation avec les mêmes tokens
/// `slurStart`/`slurStop`. Quand deux notes ou accords consécutifs (y compris par-dessus une barre
/// de mesure) partagent la même hauteur (`step`, `alter`, `octave`) :
/// - `slurStart` -> `slurStop` devient un `<tie>` ;
/// - un `slurStop` orphelin (sans liaison de phrasé ouverte) sur la même hauteur que la note
///   immédiatement précédente devient également un `<tie>` (fréquent sur les syncopes).
fn convert_same_pitch_slurs_to_ties(measures: &mut [ParsedMeasure]) {
    // Regroupe les notes simultanées (accords `is_chord`) en groupes chronologiques, séparés par les silences.
    #[derive(Clone)]
    struct ChordNoteRef {
        m_idx: usize,
        e_idx: usize,
        pitch: (char, i8, i8),
        slur_start: bool,
        slur_stop: bool,
    }

    let mut groups: Vec<Option<Vec<ChordNoteRef>>> = Vec::new();
    for (m_idx, measure) in measures.iter().enumerate() {
        for (e_idx, ev) in measure.events.iter().enumerate() {
            match ev {
                MeasureEvent::Rest { .. } => {
                    groups.push(None);
                }
                MeasureEvent::Note {
                    step,
                    alter,
                    octave,
                    is_chord,
                    slur_start,
                    slur_stop,
                    ..
                } => {
                    let item = ChordNoteRef {
                        m_idx,
                        e_idx,
                        pitch: (*step, *alter, *octave),
                        slur_start: *slur_start,
                        slur_stop: *slur_stop,
                    };
                    if *is_chord {
                        if let Some(Some(last_group)) = groups.last_mut() {
                            last_group.push(item);
                            continue;
                        }
                    }
                    groups.push(Some(vec![item]));
                }
            }
        }
    }

    let mut open_phrase_slur = false;
    let mut prev_group: Option<Vec<ChordNoteRef>> = None;

    for group_opt in groups {
        let Some(cur_group) = group_opt else {
            prev_group = None;
            continue;
        };

        let mut tied_any = false;

        if let Some(prev) = &prev_group {
            // 1. Cas nominal : `prev.slur_start` + `cur.slur_stop` sur la même hauteur.
            for p_note in prev {
                if !p_note.slur_start {
                    continue;
                }
                if let Some(c_note) = cur_group
                    .iter()
                    .find(|c| c.slur_stop && c.pitch == p_note.pitch)
                {
                    if let MeasureEvent::Note {
                        slur_start,
                        tie_start,
                        ..
                    } = &mut measures[p_note.m_idx].events[p_note.e_idx]
                    {
                        *slur_start = false;
                        *tie_start = true;
                    }
                    if let MeasureEvent::Note {
                        slur_stop,
                        tie_stop,
                        ..
                    } = &mut measures[c_note.m_idx].events[c_note.e_idx]
                    {
                        *slur_stop = false;
                        *tie_stop = true;
                    }
                    tied_any = true;
                    // Cette liaison de départ venait d'être consommée comme `<tie>` et non comme phrasé.
                    open_phrase_slur = false;
                }
            }

            // 2. Cas syncope : `slurStop` orphelin (sans phrasé ouvert) sur exactement la même hauteur.
            if !tied_any && !open_phrase_slur {
                for c_note in &cur_group {
                    if !c_note.slur_stop {
                        continue;
                    }
                    if let Some(p_note) = prev.iter().find(|p| p.pitch == c_note.pitch) {
                        if let MeasureEvent::Note { tie_start, .. } =
                            &mut measures[p_note.m_idx].events[p_note.e_idx]
                        {
                            *tie_start = true;
                        }
                        if let MeasureEvent::Note {
                            slur_stop,
                            tie_stop,
                            ..
                        } = &mut measures[c_note.m_idx].events[c_note.e_idx]
                        {
                            *slur_stop = false;
                            *tie_stop = true;
                        }
                        tied_any = true;
                    }
                }
            }

            // 3. Accords liés (divisi) : propage le `<tie>` à toutes les notes communes tenues.
            if tied_any && prev.len() > 1 && cur_group.len() > 1 {
                for p_note in prev {
                    if let Some(c_note) = cur_group.iter().find(|c| c.pitch == p_note.pitch) {
                        if let MeasureEvent::Note { tie_start, .. } =
                            &mut measures[p_note.m_idx].events[p_note.e_idx]
                        {
                            *tie_start = true;
                        }
                        if let MeasureEvent::Note { tie_stop, .. } =
                            &mut measures[c_note.m_idx].events[c_note.e_idx]
                        {
                            *tie_stop = true;
                        }
                    }
                }
            }
        }

        // Met à jour l'état de liaison de phrasé ouverte avec les flags restants après conversion des `<tie>`.
        let cur_has_stop = cur_group.iter().any(|n| {
            matches!(
                measures[n.m_idx].events[n.e_idx],
                MeasureEvent::Note { slur_stop: true, .. }
            )
        });
        let cur_has_start = cur_group.iter().any(|n| {
            matches!(
                measures[n.m_idx].events[n.e_idx],
                MeasureEvent::Note { slur_start: true, .. }
            )
        });
        if cur_has_stop {
            open_phrase_slur = false;
        }
        if cur_has_start {
            open_phrase_slur = true;
        }

        prev_group = Some(cur_group);
    }
}

/// Supprime les `<slur>` orphelins (début sans fin ou fin sans début) ou aberrants
/// (> 4 mesures d'écart) afin d'éviter des arcs erronés ou inter-portées dans Verovio.
fn sanitize_slurs(measures: &mut [ParsedMeasure]) {
    const MAX_SLUR_MEASURE_SPAN: usize = 4;
    let mut open_start: Option<(usize, usize)> = None;

    for m_idx in 0..measures.len() {
        for e_idx in 0..measures[m_idx].events.len() {
            let (has_start, has_stop) = match &measures[m_idx].events[e_idx] {
                MeasureEvent::Note {
                    slur_start,
                    slur_stop,
                    ..
                } => (*slur_start, *slur_stop),
                MeasureEvent::Rest {
                    is_measure_rest: true,
                    ..
                } => {
                    // Une mesure entière de silence interrompt tout phrasé ouvert.
                    if let Some((om, oe)) = open_start.take() {
                        if let MeasureEvent::Note { slur_start, .. } =
                            &mut measures[om].events[oe]
                        {
                            *slur_start = false;
                        }
                    }
                    continue;
                }
                MeasureEvent::Rest { .. } => continue,
            };

            if has_stop {
                if let Some((om, oe)) = open_start.take() {
                    if m_idx.saturating_sub(om) > MAX_SLUR_MEASURE_SPAN {
                        // Écart trop grand : probablement deux extrémités orphelines distinctes.
                        if let MeasureEvent::Note { slur_start, .. } =
                            &mut measures[om].events[oe]
                        {
                            *slur_start = false;
                        }
                        if let MeasureEvent::Note { slur_stop, .. } =
                            &mut measures[m_idx].events[e_idx]
                        {
                            *slur_stop = false;
                        }
                    }
                } else if let MeasureEvent::Note { slur_stop, .. } =
                    &mut measures[m_idx].events[e_idx]
                {
                    *slur_stop = false;
                }
            }

            if has_start {
                if let Some((om, oe)) = open_start {
                    // Ferme proprement un ancien début resté orphelin.
                    if let MeasureEvent::Note { slur_start, .. } = &mut measures[om].events[oe] {
                        *slur_start = false;
                    }
                }
                open_start = Some((m_idx, e_idx));
            }
        }
    }

    if let Some((om, oe)) = open_start {
        if let MeasureEvent::Note { slur_start, .. } = &mut measures[om].events[oe] {
            *slur_start = false;
        }
    }
}

/// Garantit des groupes de ligatures `<beam number="1">` valides (`begin -> [continue...] -> end`,
/// >= 2 notes ligaturables dans la même mesure).
fn sanitize_beams(measures: &mut [ParsedMeasure]) {
    let is_beamable = |note_type: &str| {
        matches!(note_type, "eighth" | "16th" | "32nd" | "64th")
    };

    for measure in measures.iter_mut() {
        // 1. Efface tout beam sur une figure non ligaturable ou sur une note d'accord secondaire.
        for ev in &mut measure.events {
            if let MeasureEvent::Note {
                note_type,
                is_chord,
                beam,
                ..
            } = ev
            {
                if *is_chord || !is_beamable(note_type) {
                    *beam = None;
                }
            }
        }

        // 2. Valide les groupes contigus (coupés par les silences ou notes sans beam).
        let mut group: Vec<usize> = Vec::new();
        let finalize_group = |events: &mut [MeasureEvent], grp: &mut Vec<usize>| {
            if grp.len() < 2 {
                for &idx in grp.iter() {
                    if let MeasureEvent::Note { beam, .. } = &mut events[idx] {
                        *beam = None;
                    }
                }
            } else {
                let last = grp.len() - 1;
                for (pos, &idx) in grp.iter().enumerate() {
                    if let MeasureEvent::Note { beam, .. } = &mut events[idx] {
                        *beam = Some(if pos == 0 {
                            "begin"
                        } else if pos == last {
                            "end"
                        } else {
                            "continue"
                        });
                    }
                }
            }
            grp.clear();
        };

        let len = measure.events.len();
        for idx in 0..len {
            match &measure.events[idx] {
                MeasureEvent::Rest { .. } => {
                    finalize_group(&mut measure.events, &mut group);
                }
                MeasureEvent::Note {
                    is_chord: true, ..
                } => {}
                MeasureEvent::Note { beam: None, .. } => {
                    finalize_group(&mut measure.events, &mut group);
                }
                MeasureEvent::Note {
                    beam: Some("begin"),
                    ..
                } => {
                    finalize_group(&mut measure.events, &mut group);
                    group.push(idx);
                }
                MeasureEvent::Note {
                    beam: Some("continue"),
                    ..
                } => {
                    group.push(idx);
                }
                MeasureEvent::Note {
                    beam: Some("end"), ..
                } => {
                    group.push(idx);
                    finalize_group(&mut measure.events, &mut group);
                }
                MeasureEvent::Note { beam: Some(_), .. } => {
                    finalize_group(&mut measure.events, &mut group);
                }
            }
        }
        finalize_group(&mut measure.events, &mut group);
    }
}

fn infer_beats_from_measure(measure: &ParsedMeasure, beat_type: u8) -> Option<u8> {
    let beat_ticks = WHOLE_NOTE_TICKS / (beat_type.max(1) as u32);
    if beat_ticks == 0 {
        return None;
    }
    let total_ticks: u32 = measure
        .events
        .iter()
        .map(|ev| match ev {
            MeasureEvent::Note {
                duration_ticks,
                is_chord,
                is_grace,
                ..
            } => {
                if *is_chord || *is_grace {
                    0
                } else {
                    *duration_ticks
                }
            }
            MeasureEvent::Rest { duration_ticks, .. } => *duration_ticks,
        })
        .sum();

    if total_ticks == 0 {
        return None;
    }
    let beats = ((total_ticks as f32) / (beat_ticks as f32)).round() as u32;
    if (1..=12).contains(&beats) {
        Some(beats as u8)
    } else {
        None
    }
}

fn measure_duration_ticks((beats, beat_type): (u8, u8)) -> u32 {
    let beat_ticks = WHOLE_NOTE_TICKS / (beat_type.max(1) as u32);
    (beats.max(1) as u32) * beat_ticks.max(1)
}

fn parse_kern_duration(kern: &str, time_sig: (u8, u8)) -> ParsedDuration {
    let is_grace = kern.contains('G');
    let dots = kern.chars().filter(|&c| c == '.').count().min(2) as u8;
    let digits: String = kern.chars().take_while(|c| c.is_ascii_digit()).collect();
    let base: u32 = digits.parse().unwrap_or(4);

    if base == 0 {
        return ParsedDuration {
            ticks: measure_duration_ticks(time_sig),
            note_type: "whole",
            dots,
            is_grace,
            is_whole_measure: true,
            tuplet: None,
        };
    }

    let is_pow2 = base.is_power_of_two();
    let (normal_base, tuplet) = if is_pow2 {
        (base, None)
    } else {
        let lower_pow2 = 1u32 << (31 - base.leading_zeros());
        let g = gcd(base, lower_pow2);
        (lower_pow2, Some((base / g, lower_pow2 / g)))
    };

    let note_type = match normal_base {
        1 => "whole",
        2 => "half",
        4 => "quarter",
        8 => "eighth",
        16 => "16th",
        32 => "32nd",
        64 => "64th",
        _ => "quarter",
    };

    let mut ticks = if is_grace {
        0
    } else {
        ((WHOLE_NOTE_TICKS as f64) / (base as f64)).round().max(1.0) as u32
    };

    if !is_grace && dots > 0 {
        let mut add = ticks / 2;
        for _ in 0..dots {
            ticks += add;
            add /= 2;
        }
    }

    ParsedDuration {
        ticks,
        note_type,
        dots,
        is_grace,
        is_whole_measure: false,
        tuplet,
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}

fn parse_pitch_token(token: &str) -> Option<(char, i8)> {
    let mut chars = token.chars();
    let step = chars.next()?;
    if !matches!(step, 'A' | 'B' | 'C' | 'D' | 'E' | 'F' | 'G') {
        return None;
    }
    let oct_str: String = chars.collect();
    let octave = oct_str.parse::<i8>().ok()?;
    Some((step, octave))
}

fn parse_clef_token(token: &str) -> Option<ClefInfo> {
    let rest = token.strip_prefix("clef_")?;
    let (base, octave_change) = if let Some(b) = rest.strip_suffix("_8vb") {
        (b, -1)
    } else if let Some(b) = rest.strip_suffix("_8va") {
        (b, 1)
    } else {
        (rest, 0)
    };

    let mut chars = base.chars();
    let sign = chars.next()?;
    if !matches!(sign, 'G' | 'F' | 'C') {
        return None;
    }
    let line = chars.as_str().parse::<u8>().ok()?;
    Some(ClefInfo {
        sign,
        line,
        octave_change,
    })
}

fn key_signature_alter(fifths: i8, step: char) -> i8 {
    const SHARPS_ORDER: [char; 7] = ['F', 'C', 'G', 'D', 'A', 'E', 'B'];
    const FLATS_ORDER: [char; 7] = ['B', 'E', 'A', 'D', 'G', 'C', 'F'];

    if fifths > 0 {
        let count = (fifths as usize).min(7);
        if SHARPS_ORDER[..count].contains(&step) {
            return 1;
        }
    } else if fifths < 0 {
        let count = ((-fifths) as usize).min(7);
        if FLATS_ORDER[..count].contains(&step) {
            return -1;
        }
    }
    0
}

fn infer_default_clef(part: &PartConfig, idx: usize, total_parts: usize) -> ClefInfo {
    let lower = part.label.to_ascii_lowercase();
    if lower.contains("bass") || (total_parts >= 4 && idx == total_parts - 1) {
        ClefInfo {
            sign: 'F',
            line: 4,
            octave_change: 0,
        }
    } else if lower.contains("ténor") || lower.contains("tenor") {
        ClefInfo {
            sign: 'G',
            line: 2,
            octave_change: -1,
        }
    } else {
        ClefInfo::default()
    }
}

fn write_clef_xml(xml: &mut String, clef: ClefInfo) {
    xml.push_str("        <clef>");
    xml.push_str(&format!("<sign>{}</sign><line>{}</line>", clef.sign, clef.line));
    if clef.octave_change != 0 {
        xml.push_str(&format!(
            "<clef-octave-change>{}</clef-octave-change>",
            clef.octave_change
        ));
    }
    xml.push_str("</clef>\n");
}

fn write_event_xml(xml: &mut String, event: &MeasureEvent) {
    match event {
        MeasureEvent::Note {
            step,
            alter,
            octave,
            duration_ticks,
            note_type,
            dots,
            is_chord,
            is_grace,
            tuplet,
            accidental_display,
            beam,
            slur_start,
            slur_stop,
            tie_start,
            tie_stop,
        } => {
            xml.push_str("      <note>");
            if *is_grace {
                xml.push_str("<grace/>");
            }
            if *is_chord {
                xml.push_str("<chord/>");
            }
            xml.push_str("<pitch>");
            xml.push_str(&format!("<step>{step}</step>"));
            if *alter != 0 {
                xml.push_str(&format!("<alter>{alter}</alter>"));
            }
            xml.push_str(&format!("<octave>{octave}</octave>"));
            xml.push_str("</pitch>");
            if !*is_grace {
                xml.push_str(&format!("<duration>{duration_ticks}</duration>"));
            }
            if *tie_stop {
                xml.push_str("<tie type=\"stop\"/>");
            }
            if *tie_start {
                xml.push_str("<tie type=\"start\"/>");
            }
            xml.push_str("<voice>1</voice>");
            xml.push_str(&format!("<type>{note_type}</type>"));
            for _ in 0..*dots {
                xml.push_str("<dot/>");
            }
            if let Some(acc) = accidental_display {
                xml.push_str(&format!("<accidental>{acc}</accidental>"));
            }
            if let Some((actual, normal)) = tuplet {
                xml.push_str(&format!(
                    "<time-modification><actual-notes>{actual}</actual-notes>\
                     <normal-notes>{normal}</normal-notes></time-modification>"
                ));
            }
            if let Some(beam_state) = beam {
                xml.push_str(&format!("<beam number=\"1\">{beam_state}</beam>"));
            }
            if *tie_stop || *tie_start || *slur_stop || *slur_start {
                xml.push_str("<notations>");
                if *tie_stop {
                    xml.push_str("<tied type=\"stop\"/>");
                }
                if *tie_start {
                    xml.push_str("<tied type=\"start\"/>");
                }
                if *slur_stop {
                    xml.push_str("<slur type=\"stop\" number=\"1\"/>");
                }
                if *slur_start {
                    xml.push_str("<slur type=\"start\" number=\"1\"/>");
                }
                xml.push_str("</notations>");
            }
            xml.push_str("</note>\n");
        }
        MeasureEvent::Rest {
            duration_ticks,
            note_type,
            dots,
            is_measure_rest,
            tuplet,
        } => {
            xml.push_str("      <note>");
            if *is_measure_rest {
                xml.push_str("<rest measure=\"yes\"/>");
            } else {
                xml.push_str("<rest/>");
            }
            xml.push_str(&format!(
                "<duration>{duration_ticks}</duration><voice>1</voice><type>{note_type}</type>"
            ));
            for _ in 0..*dots {
                xml.push_str("<dot/>");
            }
            if let Some((actual, normal)) = tuplet {
                xml.push_str(&format!(
                    "<time-modification><actual-notes>{actual}</actual-notes>\
                     <normal-notes>{normal}</normal-notes></time-modification>"
                ));
            }
            xml.push_str("</note>\n");
        }
    }
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MixMode;

    fn sym(rhythm: &str, pitch: &str, lift: &str) -> DecodedSymbol {
        DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: lift.to_string(),
            position: "upper".to_string(),
            articulation: "_".to_string(),
            slur: "_".to_string(),
            attention: None,
        }
    }

    #[test]
    fn builds_valid_musicxml_with_key_signature_and_octave_clef() {
        let parts = vec![PartConfig {
            part_id: "P1".to_string(),
            label: "Ténor".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
        }];

        let tokens = vec![
            sym("clef_G2_8vb", ".", "."),
            sym("keySignature_1", ".", "."),
            sym("timeSignature/4", ".", "."),
            sym("note_4", "F5", "#"), // F#4 sonnant (conforme à l'armure 1#, pas d'accidental redondant)
            sym("note_4", "G5", "_"), // G4 sonnant
            sym("note_2", "F5", "N"), // F bécarre 4 (affiche <accidental>natural</accidental>)
            sym("barline", ".", "."),
        ];

        let (xml, count) = build_musicxml_from_homr_parts("Test", &parts, &[tokens], 90);
        assert_eq!(count, 3);
        assert!(xml.contains("<fifths>1</fifths>"));
        assert!(xml.contains("<clef-octave-change>-1</clef-octave-change>"));
        assert!(xml.contains("<step>F</step><alter>1</alter><octave>4</octave>"));
        assert!(!xml.contains("<accidental>sharp</accidental>"));
        assert!(xml.contains("<step>G</step><octave>4</octave>"));
        assert!(xml.contains("<step>F</step><octave>4</octave>"));
        assert!(xml.contains("<accidental>natural</accidental>"));
    }

    #[test]
    fn converts_same_pitch_slur_to_tie_and_keeps_phrase_slur() {
        let parts = vec![PartConfig {
            part_id: "P1".to_string(),
            label: "Soprano".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
        }];

        let mut n1 = sym("note_2", "C5", "_");
        n1.slur = "slurStart".to_string();
        let mut n2 = sym("note_2", "C5", "_");
        n2.slur = "slurStop".to_string();
        let mut n3 = sym("note_4", "D5", "_");
        n3.slur = "slurStart".to_string();
        let mut n4 = sym("note_4", "E5", "_");
        n4.slur = "slurStop".to_string();

        let (xml, count) = build_musicxml_from_homr_parts(
            "Liaisons",
            &parts,
            &[vec![sym("clef_G2", ".", "."), n1, sym("barline", ".", "."), n2, n3, n4]],
            90,
        );
        assert_eq!(count, 4);
        assert!(xml.contains("<tie type=\"start\"/>"));
        assert!(xml.contains("<tie type=\"stop\"/>"));
        assert!(xml.contains("<tied type=\"start\"/>"));
        assert!(xml.contains("<tied type=\"stop\"/>"));
        assert!(xml.contains("<slur type=\"start\" number=\"1\"/>"));
        assert!(xml.contains("<slur type=\"stop\" number=\"1\"/>"));
    }

    #[test]
    fn converts_orphan_slur_stop_on_same_pitch_to_tie_and_deduplicates_system_attributes() {
        let parts = vec![PartConfig {
            part_id: "P1".to_string(),
            label: "Soprano".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
        }];

        // Motif réel September Soprano mes. 2-3 : liaison de barre `E4 -> E4` (slurStart + slurStop)
        // immédiatement suivie d'une syncope `F#4 -> F#4` avec `slurStop` orphelin.
        let mut e_bar_end = sym("note_8", "E4", "_");
        e_bar_end.slur = "slurStart".to_string();
        let mut e_bar_start = sym("note_8", "E4", "_");
        e_bar_start.slur = "beamStart_slurStop".to_string();
        let mut e_bar_2 = sym("note_8", "E4", "_");
        e_bar_2.slur = "beamStop".to_string();
        let r8 = sym("rest_8", ".", ".");
        let n1 = sym("note_8", "F4", "#");
        let mut n2 = sym("note_8", "F4", "#");
        n2.slur = "beamStart_slurStop".to_string();
        let mut n3 = sym("note_8", "F4", "#");
        n3.slur = "beamStop".to_string();

        // Deux systèmes consécutifs portant tous deux clef_G2 + keySignature_3
        let tokens = vec![
            sym("clef_G2", ".", "."),
            sym("keySignature_3", ".", "."),
            sym("timeSignature/4", ".", "."),
            e_bar_end,
            sym("barline", ".", "."),
            e_bar_start,
            e_bar_2,
            r8,
            n1,
            n2,
            n3,
            sym("barline", ".", "."),
            sym("clef_G2", ".", "."),
            sym("keySignature_3", ".", "."),
            sym("note_4", "E4", "_"),
            sym("barline", ".", "."),
        ];

        let (xml, count) = build_musicxml_from_homr_parts("Syncope", &parts, &[tokens], 122);
        assert_eq!(count, 7);
        // Les DEUX liaisons (E4->E4 à la barre ET F#4->F#4 syncopé) doivent devenir des `<tie>`.
        assert_eq!(xml.matches("<tie type=\"start\"/>").count(), 2);
        assert_eq!(xml.matches("<tie type=\"stop\"/>").count(), 2);
        // La clef et l'armure identiques au système 2 ne doivent pas être ré-émises.
        assert_eq!(xml.matches("<fifths>3</fifths>").count(), 1);
        assert_eq!(xml.matches("<sign>G</sign>").count(), 1);
        // Aucun slur orphelin ne subsiste.
        assert!(!xml.contains("<slur "));
    }
}
