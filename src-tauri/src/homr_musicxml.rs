use std::collections::HashMap;

use crate::homr_onnx::DecodedSymbol;
use crate::models::{EditableMeasureEvent, MeasureAttributeOverride, PartConfig};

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
        accidental_cautionary: bool,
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
    new_system: bool,
    events: Vec<MeasureEvent>,
    right_barline: Option<&'static str>,
    /// Barre de reprise ouvrante `||:` au début de la mesure.
    repeat_forward: bool,
    /// Barre de reprise fermante `:||` à la fin de la mesure.
    repeat_backward: bool,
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

    // Synchronise les sauts de système PDF (`new_system`) entre toutes les voix pour que
    // les sauts de ligne Verovio correspondent à la partition originale.
    for m_idx in 1..max_measures {
        let any_break = parsed_parts
            .iter()
            .any(|v| v.get(m_idx).map(|m| m.new_system).unwrap_or(false));
        if any_break {
            for voice in parsed_parts.iter_mut() {
                if let Some(m) = voice.get_mut(m_idx) {
                    m.new_system = true;
                }
            }
        }
    }

    synchronize_repeats_across_parts(&mut parsed_parts, max_measures);

    // Synchronise les changements d'armure et de signature rythmique entre toutes les voix
    // (toutes les voix d'une même mesure partagent toujours la même armure et le même chiffrage).
    synchronize_key_signatures_across_parts(&mut parsed_parts, max_measures);
    synchronize_time_signatures_across_parts(&mut parsed_parts, max_measures);

    // Contrôle strict d'intégrité rythmique : garantit qu'aucune mesure ne dépasse ni n'est
    // trop courte par rapport à sa signature rythmique (empêche tout décalage entre les voix).
    enforce_time_signature_integrity(&mut parsed_parts, max_measures);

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
            if m_idx > 0 && measure.map(|m| m.new_system).unwrap_or(false) {
                xml.push_str("      <print new-system=\"yes\"/>\n");
            }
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

            if measure.map(|m| m.repeat_forward).unwrap_or(false) {
                xml.push_str(
                    "      <barline location=\"left\"><bar-style>heavy-light</bar-style><repeat direction=\"forward\"/></barline>\n",
                );
            }

            let has_events = measure.map(|m| !m.events.is_empty()).unwrap_or(false);
            if let Some(m) = measure {
                let tuplet_flags = compute_tuplet_boundaries(&m.events);
                for (ev, (t_start, t_stop, t_bracket)) in m.events.iter().zip(tuplet_flags) {
                    write_event_xml(&mut xml, ev, t_start, t_stop, t_bracket);
                }
            }
            if !has_events {
                xml.push_str(&format!(
                    "      <note><rest measure=\"yes\"/><duration>{WHOLE_NOTE_TICKS}</duration><voice>1</voice><type>whole</type></note>\n"
                ));
            }

            if measure.map(|m| m.repeat_backward).unwrap_or(false) {
                xml.push_str(
                    "      <barline location=\"right\"><bar-style>light-heavy</bar-style><repeat direction=\"backward\"/></barline>\n",
                );
            } else if let Some(bar_style) = measure.and_then(|m| m.right_barline) {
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
    let mut time_sig_sections: Vec<(usize, u8)> = Vec::new();

    for sym in symbols {
        let tok = sym.rhythm.as_str();
        if tok == "PAD" || tok == "BOS" || tok == "EOS" || tok == "." || tok == "_" {
            continue;
        }

        if tok == "systemBreak" {
            current.new_system = true;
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

        if let Some(ts_rest) = tok.strip_prefix("timeSignature/") {
            if let Some((explicit_beats, valid_denom)) = parse_time_signature_parts(ts_rest) {
                if let Some(beats) = explicit_beats {
                    pending_beat_type = None;
                    current_time_sig = (beats, valid_denom);
                    current.time_sig = Some(current_time_sig);
                } else {
                    pending_beat_type = Some(valid_denom);
                    time_sig_sections.push((measures.len(), valid_denom));
                    let default_beats = if valid_denom == 8 { 6 } else { 4 };
                    current_time_sig = (default_beats, valid_denom);
                    current.time_sig = Some(current_time_sig);
                }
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
            let closes_repeat = matches!(tok, "repeatEnd" | "repeatEndStart");
            let opens_repeat = matches!(tok, "repeatStart" | "repeatEndStart");
            if current.events.is_empty() {
                // Barre de reprise en début de portée (`||:` après la clef) ou juste après un saut
                // de système : la reprise fermante appartient à la mesure précédente.
                if closes_repeat {
                    if let Some(prev) = measures.last_mut() {
                        prev.repeat_backward = true;
                    }
                }
                if opens_repeat {
                    current.repeat_forward = true;
                }
            }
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
                current.repeat_backward |= closes_repeat;
                measures.push(current);
                current = ParsedMeasure {
                    repeat_forward: opens_repeat,
                    ..ParsedMeasure::default()
                };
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
                accidental_cautionary: false,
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

    // Affinage robuste du numérateur de signature rythmique sur les mesures complètes de la section
    // (évite qu'une anacrouse / levée en mesure 1 — ex. 2 noires avant une pièce en 3/4 comme
    // *In This Heart* — ne fasse inférer à tort du 2/4 pour tout le morceau).
    for (sec_idx, &(start_m, denom)) in time_sig_sections.iter().enumerate() {
        let end_m = time_sig_sections
            .get(sec_idx + 1)
            .map(|&(nm, _)| nm)
            .unwrap_or(measures.len())
            .min(measures.len());
        if start_m >= end_m {
            continue;
        }
        let sample_end = (start_m + 10).min(end_m);
        let mut full_votes: HashMap<u8, usize> = HashMap::new();
        for m_i in (start_m + 1)..sample_end {
            if let Some(b) = infer_beats_from_measure(&measures[m_i], denom) {
                // Ignore les mesures de silence entier pur (`is_measure_rest`) qui valent par défaut 4/4.
                let is_pure_whole_rest = measures[m_i].events.len() == 1
                    && matches!(
                        measures[m_i].events[0],
                        MeasureEvent::Rest {
                            is_measure_rest: true,
                            ..
                        }
                    );
                if !is_pure_whole_rest {
                    *full_votes.entry(b).or_insert(0) += 1;
                }
            }
        }
        if let Some((maj_beats, maj_cnt)) = full_votes
            .into_iter()
            .max_by(|(ba, wa), (bb, wb)| wa.cmp(wb).then_with(|| ba.cmp(bb)))
        {
            let first_beats = infer_beats_from_measure(&measures[start_m], denom);
            if maj_cnt >= 2 && first_beats != Some(maj_beats) {
                measures[start_m].time_sig = Some((maj_beats, denom));
            }
        }
    }

    (measures, note_count)
}

/// Contrôle d'intégrité rythmique multi-voix :
/// Garantit pour chaque mesure de chaque pupitre que la somme des durées correspond exactement
/// à la signature rythmique en cours (tout en préservant une anacrouse partagée en mesure 1).
fn enforce_time_signature_integrity(
    parsed_parts: &mut [Vec<ParsedMeasure>],
    max_measures: usize,
) {
    let mut active_time_sig: (u8, u8) = (4, 4);

    for m_idx in 0..max_measures {
        // Met à jour la signature rythmique par vote inter-voix (privilégiant nettement les voix
        // qui chantent par rapport aux voix muettes en silence entier qui retombent sur 4/4).
        let mut sig_votes: HashMap<(u8, u8), usize> = HashMap::new();
        for voice in parsed_parts.iter() {
            let Some(m) = voice.get(m_idx) else { continue };
            let Some(sig) = m.time_sig else { continue };
            let has_notes = m
                .events
                .iter()
                .any(|e| matches!(e, MeasureEvent::Note { .. }));
            let weight = if has_notes { 4 } else { 1 };
            *sig_votes.entry(sig).or_insert(0) += weight;
        }
        if let Some((winning_sig, _)) = sig_votes
            .into_iter()
            .max_by(|(sa, wa), (sb, wb)| wa.cmp(wb).then_with(|| sa.0.cmp(&sb.0)))
        {
            active_time_sig = winning_sig;
            for voice in parsed_parts.iter_mut() {
                if let Some(m) = voice.get_mut(m_idx) {
                    if m.time_sig.is_some() {
                        m.time_sig = Some(winning_sig);
                    }
                }
            }
        }
        let sig_ticks = measure_duration_ticks(active_time_sig);

        // Préserve une éventuelle anacrouse (mesure 1 incomplète <= 75% de la mesure) si toutes les voix actives partagent la même durée.
        let target_ticks = if m_idx == 0 {
            let mut pickup: Option<u32> = None;
            let mut consistent = true;
            for voice in parsed_parts.iter() {
                let Some(m) = voice.get(0) else { continue };
                let has_note = m.events.iter().any(|e| matches!(e, MeasureEvent::Note { .. }));
                if !has_note {
                    continue;
                }
                let t = measure_events_ticks(&m.events);
                if t == 0 || t * 4 > sig_ticks * 3 {
                    consistent = false;
                    break;
                }
                match pickup {
                    None => pickup = Some(t),
                    Some(prev) if prev == t => {}
                    Some(_) => {
                        consistent = false;
                        break;
                    }
                }
            }
            if consistent {
                pickup.unwrap_or(sig_ticks)
            } else {
                sig_ticks
            }
        } else {
            sig_ticks
        };

        for voice in parsed_parts.iter_mut() {
            if let Some(measure) = voice.get_mut(m_idx) {
                repair_measure_duration(measure, target_ticks, active_time_sig);
            }
        }
    }

    // Ré-exécute la normalisation des liaisons/ligatures et recalcule rigoureusement les
    // altérations accidentelles (y compris bécares reportés sur liaison / saut de ligne).
    for voice in parsed_parts.iter_mut() {
        convert_same_pitch_slurs_to_ties(voice);
        sanitize_ties(voice);
        sanitize_slurs(voice);
        sanitize_beams(voice);
        recompute_accidentals_for_voice(voice);
    }
}

/// Harmonise les changements d'armure entre toutes les voix : dans une partition chorale,
/// toutes les voix modulent ensemble à la même mesure. Supprime les modulations parasites
/// isolées sur 1 seule voix (>= 3 voix) et propage toute vraie modulation consensuelle.
/// Les barres de reprise sont imprimées sur toutes les portées d'un système : une reprise est
/// retenue si au moins la moitié des voix qui chantent dans la mesure (ou la signalent) la voient,
/// puis appliquée à toutes les voix (évite qu'une barre hallucinée sur une seule portée ne
/// fasse rejouer un passage).
fn synchronize_repeats_across_parts(parsed_parts: &mut [Vec<ParsedMeasure>], max_measures: usize) {
    for m_idx in 0..max_measures {
        let mut eligible = 0usize;
        let mut votes_fwd = 0usize;
        let mut votes_bwd = 0usize;
        for voice in parsed_parts.iter() {
            let Some(m) = voice.get(m_idx) else { continue };
            let sings = m
                .events
                .iter()
                .any(|e| matches!(e, MeasureEvent::Note { .. }));
            if sings || m.repeat_forward || m.repeat_backward {
                eligible += 1;
            }
            votes_fwd += m.repeat_forward as usize;
            votes_bwd += m.repeat_backward as usize;
        }
        let keep_fwd = votes_fwd > 0 && votes_fwd * 2 >= eligible;
        let keep_bwd = votes_bwd > 0 && votes_bwd * 2 >= eligible;
        for voice in parsed_parts.iter_mut() {
            if let Some(m) = voice.get_mut(m_idx) {
                m.repeat_forward = keep_fwd;
                m.repeat_backward = keep_bwd;
            }
        }
    }
}

fn synchronize_key_signatures_across_parts(
    parsed_parts: &mut [Vec<ParsedMeasure>],
    max_measures: usize,
) {
    let voice_count = parsed_parts.len();
    if voice_count <= 1 || max_measures == 0 {
        return;
    }

    let mut active_key: i8 = 0;

    for m_idx in 0..max_measures {
        let mut votes: HashMap<i8, usize> = HashMap::new();
        let mut explicit_count = 0usize;

        for voice in parsed_parts.iter() {
            if let Some(m) = voice.get(m_idx) {
                if let Some(k) = m.key_fifths {
                    explicit_count += 1;
                    *votes.entry(k).or_insert(0) += 1;
                }
            }
        }

        if m_idx == 0 {
            if let Some((best_k, _)) = votes
                .into_iter()
                .max_by(|(ka, wa), (kb, wb)| wa.cmp(wb).then_with(|| ka.abs().cmp(&kb.abs())))
            {
                active_key = best_k;
            }
            for voice in parsed_parts.iter_mut() {
                if let Some(m) = voice.get_mut(0) {
                    m.key_fifths = Some(active_key);
                }
            }
            continue;
        }

        let min_votes_needed = if voice_count >= 3 { 2 } else { 1 };
        if explicit_count >= min_votes_needed {
            if let Some((best_k, best_w)) = votes
                .into_iter()
                .max_by(|(ka, wa), (kb, wb)| wa.cmp(wb).then_with(|| ka.abs().cmp(&kb.abs())))
            {
                if best_k != active_key && best_w >= min_votes_needed {
                    active_key = best_k;
                    for voice in parsed_parts.iter_mut() {
                        if let Some(m) = voice.get_mut(m_idx) {
                            m.key_fifths = Some(active_key);
                        }
                    }
                    continue;
                }
            }
        }

        for voice in parsed_parts.iter_mut() {
            if let Some(m) = voice.get_mut(m_idx) {
                m.key_fifths = None;
            }
        }
    }

    // Recalcule `<accidental>` par mesure pour rester 100 % cohérent avec l'armure harmonisée.
    for voice in parsed_parts.iter_mut() {
        let mut cur_key: i8 = 0;
        for m in voice.iter_mut() {
            if let Some(k) = m.key_fifths {
                cur_key = k;
            }
            let mut m_acc: HashMap<(char, i8), i8> = HashMap::new();
            for ev in &mut m.events {
                if let MeasureEvent::Note {
                    step,
                    alter,
                    octave,
                    accidental_display,
                    ..
                } = ev
                {
                    let expected = m_acc
                        .get(&(*step, *octave))
                        .copied()
                        .unwrap_or_else(|| key_signature_alter(cur_key, *step));
                    if *alter != expected {
                        m_acc.insert((*step, *octave), *alter);
                        *accidental_display = match *alter {
                            2 => Some("double-sharp"),
                            1 => Some("sharp"),
                            0 => Some("natural"),
                            -1 => Some("flat"),
                            -2 => Some("flat-flat"),
                            _ => None,
                        };
                    } else {
                        *accidental_display = None;
                    }
                }
            }
        }
    }
}

/// Harmonise les signatures rythmiques entre toutes les voix : dans une partition chorale,
/// toutes les voix d'une même mesure partagent toujours le même chiffrage (`4/4`, `3/4`, `6/8`…).
fn synchronize_time_signatures_across_parts(
    parsed_parts: &mut [Vec<ParsedMeasure>],
    max_measures: usize,
) {
    let voice_count = parsed_parts.len();
    if voice_count <= 1 || max_measures == 0 {
        return;
    }

    let mut active_sig: (u8, u8) = (4, 4);

    for m_idx in 0..max_measures {
        let mut all_votes: std::collections::HashMap<(u8, u8), usize> =
            std::collections::HashMap::new();
        let mut singing_votes: std::collections::HashMap<(u8, u8), usize> =
            std::collections::HashMap::new();
        let mut explicit_count = 0usize;

        for voice in parsed_parts.iter() {
            if let Some(m) = voice.get(m_idx) {
                if let Some(ts) = m.time_sig {
                    explicit_count += 1;
                    *all_votes.entry(ts).or_insert(0) += 1;
                    let has_notes = m
                        .events
                        .iter()
                        .any(|e| matches!(e, MeasureEvent::Note { .. }));
                    if has_notes {
                        *singing_votes.entry(ts).or_insert(0) += 1;
                    }
                }
            }
        }

        let votes = if !singing_votes.is_empty() {
            singing_votes
        } else {
            all_votes
        };

        if m_idx == 0 {
            if let Some((best_ts, _)) = votes.into_iter().max_by(|(ta, wa), (tb, wb)| {
                wa.cmp(wb)
                    .then_with(|| (*ta == (4, 4)).cmp(&(*tb == (4, 4))))
                    .then_with(|| ta.0.cmp(&tb.0))
            }) {
                active_sig = best_ts;
            }
            for voice in parsed_parts.iter_mut() {
                if let Some(m) = voice.get_mut(0) {
                    m.time_sig = Some(active_sig);
                }
            }
            continue;
        }

        // En cours de morceau : accepte un changement de signature seulement si >= 2 voix (ou >= 50 %)
        // l'annoncent, afin qu'un chiffrage isolé halluciné sur une seule voix ne casse pas la partition.
        let min_votes_needed = if voice_count >= 3 { 2 } else { 1 };
        if explicit_count >= min_votes_needed {
            if let Some((best_ts, _)) = votes
                .into_iter()
                .max_by(|(ta, wa), (tb, wb)| wa.cmp(wb).then_with(|| ta.0.cmp(&tb.0)))
            {
                if best_ts != active_sig {
                    active_sig = best_ts;
                    for voice in parsed_parts.iter_mut() {
                        if let Some(m) = voice.get_mut(m_idx) {
                            m.time_sig = Some(active_sig);
                        }
                    }
                    continue;
                }
            }
        }

        // Nettoie tout changement parasite non consensuel ou redondant sur cette mesure.
        for voice in parsed_parts.iter_mut() {
            if let Some(m) = voice.get_mut(m_idx) {
                m.time_sig = None;
            }
        }
    }
}

fn measure_events_ticks(events: &[MeasureEvent]) -> u32 {
    events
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
        .sum()
}

fn ticks_to_note_type_and_dots(ticks: u32) -> Option<(&'static str, u8)> {
    match ticks {
        192 => Some(("whole", 0)),
        144 => Some(("half", 1)),
        96 => Some(("half", 0)),
        72 => Some(("quarter", 1)),
        48 => Some(("quarter", 0)),
        36 => Some(("eighth", 1)),
        24 => Some(("eighth", 0)),
        18 => Some(("16th", 1)),
        12 => Some(("16th", 0)),
        6 => Some(("32nd", 0)),
        3 => Some(("64th", 0)),
        _ => None,
    }
}

fn decompose_rest_ticks(mut remaining: u32) -> Vec<(u32, &'static str, u8)> {
    const TABLE: [(u32, &str, u8); 11] = [
        (192, "whole", 0),
        (144, "half", 1),
        (96, "half", 0),
        (72, "quarter", 1),
        (48, "quarter", 0),
        (36, "eighth", 1),
        (24, "eighth", 0),
        (18, "16th", 1),
        (12, "16th", 0),
        (6, "32nd", 0),
        (3, "64th", 0),
    ];
    let mut out = Vec::new();
    for &(ticks, note_type, dots) in &TABLE {
        while remaining >= ticks {
            out.push((ticks, note_type, dots));
            remaining -= ticks;
        }
    }
    if remaining > 0 {
        out.push((remaining, "64th", 0));
    }
    out
}

/// Retourne les plages `[start..end)` des groupes chronologiques d'une mesure
/// (chaque événement racine + ses éventuelles notes d'accord `is_chord: true` qui suivent).
fn event_group_ranges(events: &[MeasureEvent]) -> Vec<(usize, usize)> {
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < events.len() {
        let start = i;
        i += 1;
        while i < events.len() {
            if matches!(events[i], MeasureEvent::Note { is_chord: true, .. }) {
                i += 1;
            } else {
                break;
            }
        }
        groups.push((start, i));
    }
    groups
}

fn group_duration_ticks(events: &[MeasureEvent], range: (usize, usize)) -> u32 {
    match &events[range.0] {
        MeasureEvent::Note {
            duration_ticks,
            is_grace,
            ..
        } => {
            if *is_grace {
                0
            } else {
                *duration_ticks
            }
        }
        MeasureEvent::Rest { duration_ticks, .. } => *duration_ticks,
    }
}

fn set_group_duration(
    events: &mut [MeasureEvent],
    range: (usize, usize),
    new_ticks: u32,
    new_type: &'static str,
    new_dots: u8,
) {
    for ev in &mut events[range.0..range.1] {
        match ev {
            MeasureEvent::Note {
                duration_ticks,
                note_type,
                dots,
                tuplet,
                ..
            } => {
                *duration_ticks = new_ticks;
                *note_type = new_type;
                *dots = new_dots;
                *tuplet = None;
            }
            MeasureEvent::Rest {
                duration_ticks,
                note_type,
                dots,
                is_measure_rest,
                tuplet,
            } => {
                *duration_ticks = new_ticks;
                *note_type = new_type;
                *dots = new_dots;
                *is_measure_rest = false;
                *tuplet = None;
            }
        }
    }
}

fn set_group_triplet(
    events: &mut [MeasureEvent],
    range: (usize, usize),
    new_ticks: u32,
    new_type: &'static str,
    beam_state: Option<&'static str>,
) {
    for (offset, ev) in events[range.0..range.1].iter_mut().enumerate() {
        match ev {
            MeasureEvent::Note {
                duration_ticks,
                note_type,
                dots,
                tuplet,
                beam,
                ..
            } => {
                *duration_ticks = new_ticks;
                *note_type = new_type;
                *dots = 0;
                *tuplet = Some((3, 2));
                if offset == 0 && beam_state.is_some() {
                    *beam = beam_state;
                }
            }
            MeasureEvent::Rest {
                duration_ticks,
                note_type,
                dots,
                is_measure_rest,
                tuplet,
            } => {
                *duration_ticks = new_ticks;
                *note_type = new_type;
                *dots = 0;
                *is_measure_rest = false;
                *tuplet = Some((3, 2));
            }
        }
    }
}

/// Durée (ticks à 48 par noire) d'un groupe de ligature : le temps de la mesure. Mesures composées
/// (6/8, 9/8, 12/8…) : noire pointée ; 3/8 : toute la mesure ; autres : noire.
fn beam_group_ticks(beats: u32, beat_type: u32) -> u32 {
    let q = DIVISIONS_PER_QUARTER;
    match beat_type {
        8 if beats == 3 => q * 3 / 2,
        8 if beats % 3 == 0 => q * 3 / 2,
        16 if beats % 3 == 0 => q * 3 / 4,
        16 => q / 2,
        _ => q,
    }
}

/// Ligature automatiquement les croches, doubles et triples croches qui n'en ont pas (hors
/// triolets, déjà traités) : une ligature par temps, coupée par les silences et les figures plus
/// longues. Les notes d'accord suivent la note principale. Durées en ticks à 48 par noire.
fn auto_beam_by_beat(events: &mut [MeasureEvent], beats: u32, beat_type: u32) {
    let group = beam_group_ticks(beats, beat_type).max(1);
    let mut run: Vec<usize> = Vec::new();
    let mut run_group: Option<u32> = None;
    let flush = |evs: &mut [MeasureEvent], run: &mut Vec<usize>| {
        if run.len() >= 2 {
            let last = run.len() - 1;
            for (pos, &idx) in run.iter().enumerate() {
                if let MeasureEvent::Note { beam, .. } = &mut evs[idx] {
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
        run.clear();
    };
    let mut onset: u32 = 0;
    for idx in 0..events.len() {
        let (is_chord, duration, plain_beamable) = match &events[idx] {
            MeasureEvent::Note { is_chord, duration_ticks, note_type, tuplet, beam, is_grace, .. } => (
                *is_chord,
                *duration_ticks,
                !*is_grace && tuplet.is_none() && beam.is_none() && matches!(*note_type, "eighth" | "16th" | "32nd" | "64th"),
            ),
            MeasureEvent::Rest { duration_ticks, .. } => (false, *duration_ticks, false),
        };
        if is_chord {
            continue;
        }
        let g = onset / group;
        let end_g = (onset + duration).saturating_sub(1) / group;
        if plain_beamable && g == end_g {
            if run_group != Some(g) {
                flush(events, &mut run);
                run_group = Some(g);
            }
            run.push(idx);
        } else {
            flush(events, &mut run);
            run_group = None;
        }
        onset += duration;
    }
    flush(events, &mut run);
}

fn group_tuplet(events: &[MeasureEvent], range: (usize, usize)) -> Option<(u32, u32)> {
    match &events[range.0] {
        MeasureEvent::Note { tuplet, .. } => *tuplet,
        MeasureEvent::Rest { tuplet, .. } => *tuplet,
    }
}

fn group_note_type_and_dots(events: &[MeasureEvent], range: (usize, usize)) -> (&'static str, u8) {
    match &events[range.0] {
        MeasureEvent::Note {
            note_type, dots, ..
        } => (*note_type, *dots),
        MeasureEvent::Rest {
            note_type, dots, ..
        } => (*note_type, *dots),
    }
}

fn group_beam(events: &[MeasureEvent], range: (usize, usize)) -> Option<&'static str> {
    match &events[range.0] {
        MeasureEvent::Note { beam, .. } => *beam,
        MeasureEvent::Rest { .. } => None,
    }
}

/// Passe 0A : répare les triolets partiellement annotés par `homr` (ex. `note_12, note_8, note_8`
/// où le modèle a vu le triolet sur 1 ou 2 notes seulement, ou un unique `note_12` isolé créant
/// un déficit de 8 ticks).
fn recover_partial_tuplets(measure: &mut ParsedMeasure, target_ticks: u32) -> bool {
    let actual = measure_events_ticks(&measure.events);
    if actual == target_ticks {
        return false;
    }

    let groups = event_group_ranges(&measure.events);
    let has_any_triplet = groups
        .iter()
        .any(|&r| group_tuplet(&measure.events, r) == Some((3, 2)));
    if !has_any_triplet {
        return false;
    }

    // Cas 1 : dépassement — une ou deux notes normales adjacentes à un(e) note/silence en triolet
    // devraient elles aussi appartenir au triolet (ex. 16+24+24 -> excédent 16 ; 16+16+24 -> excédent 8).
    if actual > target_ticks {
        let excess = actual - target_ticks;
        // (normal_ticks, triplet_ticks, saving_per_note, note_type)
        let specs: [(u32, u32, u32, &'static str); 3] = [
            (48, 32, 16, "quarter"),
            (24, 16, 8, "eighth"),
            (12, 8, 4, "16th"),
        ];

        for &(norm_t, trip_t, saving, ntype) in &specs {
            if excess == 0 || excess % saving != 0 {
                continue;
            }
            let needed = (excess / saving) as usize;
            if needed == 0 || needed > 2 {
                continue;
            }
            for win_start in 0..groups.len().saturating_sub(2) {
                let mut trip_count = 0usize;
                let mut norm_positions: Vec<usize> = Vec::new();
                let mut valid = true;
                for offset in 0..3 {
                    let r = groups[win_start + offset];
                    let (nt, dots) = group_note_type_and_dots(&measure.events, r);
                    let gt = group_duration_ticks(&measure.events, r);
                    let tup = group_tuplet(&measure.events, r);
                    if nt == ntype && dots == 0 && tup == Some((3, 2)) && gt == trip_t {
                        trip_count += 1;
                    } else if nt == ntype && dots == 0 && tup.is_none() && gt == norm_t {
                        norm_positions.push(win_start + offset);
                    } else {
                        valid = false;
                        break;
                    }
                }
                if valid && trip_count >= 1 && norm_positions.len() == needed {
                    let beam_this = matches!(ntype, "eighth" | "16th")
                        && (0..3).all(|o| {
                            matches!(measure.events[groups[win_start + o].0], MeasureEvent::Note { .. })
                        });
                    for offset in 0..3 {
                        let r = groups[win_start + offset];
                        let b = if beam_this {
                            Some(match offset {
                                0 => "begin",
                                2 => "end",
                                _ => "continue",
                            })
                        } else {
                            None
                        };
                        set_group_triplet(&mut measure.events, r, trip_t, ntype, b);
                    }
                    return true;
                }
            }
        }
    }

    // Cas 2 : déficit — un unique événement marqué `tuplet=(3,2)` isolé qui, remis en durée normale,
    // complète exactement la mesure (ex. 16 -> 24 comble un déficit de 8 ticks).
    if actual < target_ticks {
        let shortfall = target_ticks - actual;
        let trip_indices: Vec<usize> = groups
            .iter()
            .enumerate()
            .filter_map(|(gi, &r)| {
                if group_tuplet(&measure.events, r) == Some((3, 2)) {
                    Some(gi)
                } else {
                    None
                }
            })
            .collect();
        if trip_indices.len() == 1 {
            let gi = trip_indices[0];
            let r = groups[gi];
            let (nt, dots) = group_note_type_and_dots(&measure.events, r);
            let gt = group_duration_ticks(&measure.events, r);
            let restored = match (nt, dots, gt) {
                ("eighth", 0, 16) => Some((24u32, "eighth")),
                ("quarter", 0, 32) => Some((48u32, "quarter")),
                ("16th", 0, 8) => Some((12u32, "16th")),
                _ => None,
            };
            if let Some((norm_t, norm_type)) = restored {
                if norm_t - gt == shortfall {
                    set_group_duration(&mut measure.events, r, norm_t, norm_type, 0);
                    return true;
                }
            }
        }
    }

    false
}

/// Passe 0B : lorsqu'une mesure en signature simple déborde et contient un groupe de 3 figures
/// égales (en priorité 3 croches/doubles ligaturées ensemble `begin -> continue -> end`),
/// reconvertit ce groupe en triolet `3:2` au lieu de supprimer ou tronquer des notes.
fn recover_untagged_triplets_on_overflow(
    measure: &mut ParsedMeasure,
    target_ticks: u32,
    time_sig: (u8, u8),
    beamed_only: bool,
) -> bool {
    let mut changed = false;
    let is_compound = time_sig.1 == 8 && matches!(time_sig.0, 6 | 9 | 12);

    loop {
        let actual = measure_events_ticks(&measure.events);
        if actual <= target_ticks {
            break;
        }
        let excess = actual - target_ticks;
        let groups = event_group_ranges(&measure.events);
        if groups.len() < 3 {
            break;
        }

        // Calcule la position cumulée en ticks de chaque groupe (pour vérifier l'alignement sur les temps).
        let mut offsets = Vec::with_capacity(groups.len());
        let mut cursor = 0u32;
        for &r in &groups {
            offsets.push(cursor);
            cursor += group_duration_ticks(&measure.events, r);
        }

        // (normal_ticks, triplet_ticks, saving_for_3, note_type, beam_eligible, allow_in_compound)
        let specs: [(u32, u32, u32, &'static str, bool, bool); 3] = [
            (24, 16, 24, "eighth", true, false),
            (12, 8, 12, "16th", true, true),
            (48, 32, 48, "quarter", false, false),
        ];

        let mut best_window: Option<(usize, u32, &'static str, bool, i32)> = None;

        for &(norm_t, trip_t, saving, ntype, beam_eligible, allow_in_compound) in &specs {
            if is_compound && !allow_in_compound {
                continue;
            }
            if beamed_only && !beam_eligible {
                continue;
            }
            if excess < saving {
                continue;
            }
            // Ne propose ce calibre de triolet que si l'excédent restant est exact ou multiple de ce triolet
            // (ex. 1 triolet = 24t, 2 triolets = 48t).
            if excess % saving != 0 {
                continue;
            }

            let beat_unit = norm_t * 2; // 1 triolet de croches occupe 1 noire (48t), 1 triolet de noires occupe 1 blanche (96t).

            for i in 0..=groups.len() - 3 {
                let r0 = groups[i];
                let r1 = groups[i + 1];
                let r2 = groups[i + 2];

                let ok_triple = [r0, r1, r2].iter().all(|&r| {
                    let (nt, dots) = group_note_type_and_dots(&measure.events, r);
                    nt == ntype
                        && dots == 0
                        && group_tuplet(&measure.events, r).is_none()
                        && group_duration_ticks(&measure.events, r) == norm_t
                });
                if !ok_triple {
                    continue;
                }

                let is_exact_3_beam = beam_eligible
                    && group_beam(&measure.events, r0) == Some("begin")
                    && group_beam(&measure.events, r1) == Some("continue")
                    && group_beam(&measure.events, r2) == Some("end");

                if beamed_only && !is_exact_3_beam {
                    continue;
                }

                // Sans ligature explicite de 3, exige que le triolet commence sur un temps propre
                // (et que ses 3 événements soient des notes, ou au moins 2 notes).
                let note_count = [r0, r1, r2]
                    .iter()
                    .filter(|&&r| matches!(measure.events[r.0], MeasureEvent::Note { .. }))
                    .count();
                if note_count < 2 {
                    continue;
                }
                let on_beat = offsets[i] % beat_unit == 0;
                if !is_exact_3_beam && !on_beat {
                    continue;
                }

                // Priorité aux triolets de 3 notes ligaturées ensemble sur le temps.
                let mut score = 0i32;
                if is_exact_3_beam {
                    score += 50;
                }
                if on_beat {
                    score += 20;
                }
                if note_count == 3 {
                    score += 10;
                }
                if ntype == "eighth" {
                    score += 8;
                } else if ntype == "16th" {
                    score += 5;
                }
                if best_window.map(|b| score > b.4).unwrap_or(true) {
                    best_window = Some((i, trip_t, ntype, beam_eligible && note_count == 3, score));
                }
            }
        }

        let Some((win_start, trip_t, ntype, should_beam, _)) = best_window else {
            break;
        };

        for offset in 0..3 {
            let r = groups[win_start + offset];
            let b = if should_beam {
                Some(match offset {
                    0 => "begin",
                    2 => "end",
                    _ => "continue",
                })
            } else {
                None
            };
            set_group_triplet(&mut measure.events, r, trip_t, ntype, b);
        }
        changed = true;
    }

    changed
}

fn repair_measure_duration(measure: &mut ParsedMeasure, target_ticks: u32, time_sig: (u8, u8)) {
    if target_ticks == 0 {
        return;
    }

    // Passe 0A : complète un triolet partiellement étiqueté (ou nettoie un triolet orphelin isolé).
    let _ = recover_partial_tuplets(measure, target_ticks);

    // Passe 0B (priorité haute) : 3 croches/doubles explicitement ligaturées en groupe de 3 sur mesure en dépassement.
    let _ = recover_untagged_triplets_on_overflow(measure, target_ticks, time_sig, true);

    // 1. Traitement des mesures en dépassement (ex. 4.5 temps dans un 4/4).
    let actual = measure_events_ticks(&measure.events);
    if actual > target_ticks {
        let excess = actual - target_ticks;
        let groups = event_group_ranges(&measure.events);

        // Passe 1A : supprime un silence parasite dont la durée vaut exactement l'excédent.
        let mut repaired = false;
        if let Some(&range) = groups.iter().rev().find(|&&(s, e)| {
            matches!(measure.events[s], MeasureEvent::Rest { .. })
                && group_duration_ticks(&measure.events, (s, e)) == excess
        }) {
            measure.events.drain(range.0..range.1);
            repaired = true;
        }

        // Passe 1B : supprime une note dupliquée (même hauteur qu'une voisine, non liée) valant l'excédent.
        if !repaired {
            let group_pitch = |g_idx: usize| -> Option<(char, i8, i8)> {
                let s = groups[g_idx].0;
                match measure.events[s] {
                    MeasureEvent::Note {
                        step,
                        alter,
                        octave,
                        is_grace: false,
                        ..
                    } => Some((step, alter, octave)),
                    _ => None,
                }
            };
            let mut drop_group: Option<usize> = None;
            for g_idx in (0..groups.len()).rev() {
                let range = groups[g_idx];
                if group_duration_ticks(&measure.events, range) != excess {
                    continue;
                }
                let Some(pitch) = group_pitch(g_idx) else {
                    continue;
                };
                let is_tied_or_slurred = match measure.events[range.0] {
                    MeasureEvent::Note {
                        slur_start,
                        slur_stop,
                        tie_start,
                        tie_stop,
                        ..
                    } => slur_start || slur_stop || tie_start || tie_stop,
                    _ => false,
                };
                let dup_prev = g_idx > 0 && group_pitch(g_idx - 1) == Some(pitch);
                let dup_next = g_idx + 1 < groups.len() && group_pitch(g_idx + 1) == Some(pitch);
                if (dup_prev || dup_next) && !is_tied_or_slurred {
                    drop_group = Some(g_idx);
                    break;
                }
            }
            if let Some(g_idx) = drop_group {
                let range = groups[g_idx];
                measure.events.drain(range.0..range.1);
                repaired = true;
            }
        }

        // Passe 1B-bis : détecte un triolet non ligaturé (ex. 3 noires en triolet ou 3 croches détachées
        // sur un temps propre) avant de raccourcir/rogner des notes.
        if !repaired {
            if recover_untagged_triplets_on_overflow(measure, target_ticks, time_sig, false)
                && measure_events_ticks(&measure.events) == target_ticks
            {
                repaired = true;
            }
        }

        // Passe 1C : raccourcit proprement une seule figure sur-estimée (ex. noire -> croche, noire pointée -> noire).
        if !repaired {
            for &range in groups.iter().rev() {
                let g_ticks = group_duration_ticks(&measure.events, range);
                if g_ticks > excess {
                    let new_ticks = g_ticks - excess;
                    if let Some((nt, dots)) = ticks_to_note_type_and_dots(new_ticks) {
                        set_group_duration(&mut measure.events, range, new_ticks, nt, dots);
                        repaired = true;
                        break;
                    }
                }
            }
        }

        // Passe 1D (garde-fou absolu) : rogne en fin de mesure jusqu'à <= target_ticks.
        if !repaired {
            while measure_events_ticks(&measure.events) > target_ticks && !measure.events.is_empty()
            {
                let cur_groups = event_group_ranges(&measure.events);
                let Some(&last_range) = cur_groups.last() else {
                    break;
                };
                let g_ticks = group_duration_ticks(&measure.events, last_range);
                let cur_total = measure_events_ticks(&measure.events);
                let cur_excess = cur_total - target_ticks;

                if g_ticks == 0 || g_ticks <= cur_excess {
                    measure.events.drain(last_range.0..last_range.1);
                } else {
                    let desired = g_ticks - cur_excess;
                    if let Some((nt, dots)) = ticks_to_note_type_and_dots(desired) {
                        set_group_duration(&mut measure.events, last_range, desired, nt, dots);
                    } else {
                        // Réduit à la plus grande durée standard < desired (le complément en silence sera ajouté juste après).
                        let parts = decompose_rest_ticks(desired);
                        if let Some(&(first_t, first_nt, first_dots)) = parts.first() {
                            set_group_duration(
                                &mut measure.events,
                                last_range,
                                first_t,
                                first_nt,
                                first_dots,
                            );
                        } else {
                            measure.events.drain(last_range.0..last_range.1);
                        }
                    }
                    break;
                }
            }
        }
    }

    // 2. Traitement des mesures trop courtes : complète avec un silence exact pour verrouiller l'alignement.
    let final_ticks = measure_events_ticks(&measure.events);
    if final_ticks < target_ticks {
        if final_ticks == 0 {
            measure.events.clear();
            measure.events.push(MeasureEvent::Rest {
                duration_ticks: target_ticks,
                note_type: "whole",
                dots: 0,
                is_measure_rest: true,
                tuplet: None,
            });
        } else {
            let shortfall = target_ticks - final_ticks;
            for (r_ticks, r_type, r_dots) in decompose_rest_ticks(shortfall) {
                measure.events.push(MeasureEvent::Rest {
                    duration_ticks: r_ticks,
                    note_type: r_type,
                    dots: r_dots,
                    is_measure_rest: false,
                    tuplet: None,
                });
            }
        }
    }
}

fn alter_to_accidental_name(alter: i8) -> Option<&'static str> {
    match alter {
        2 => Some("double-sharp"),
        1 => Some("sharp"),
        0 => Some("natural"),
        -1 => Some("flat"),
        -2 => Some("flat-flat"),
        _ => None,
    }
}

/// Recalcule rigoureusement `<accidental>` pour chaque mesure d'une voix :
/// - Une note liée depuis la mesure précédente (`tie_stop`) conserve son `<alter>` sonnant sans
///   réafficher d'altération sur la même ligne, MAIS affiche un bécarre/altération de précaution
///   (`cautionary="yes"`) s'il y a un saut de ligne (`new_system`) et que l'altération diffère de l'armure.
/// - Une altération portée uniquement par une liaison de mesure précédente n'annule PAS l'affichage
///   de l'altération sur une note ultérieure NON liée de la même mesure (règle de gravure standard).
fn recompute_accidentals_for_voice(measures: &mut [ParsedMeasure]) {
    let mut cur_key: i8 = 0;

    for m in measures.iter_mut() {
        if let Some(k) = m.key_fifths {
            cur_key = k;
        }
        let mut m_acc: HashMap<(char, i8), i8> = HashMap::new();
        let groups = event_group_ranges(&m.events);

        for (g_idx, range) in groups.into_iter().enumerate() {
            for e_idx in range.0..range.1 {
                if let MeasureEvent::Note {
                    step,
                    alter,
                    octave,
                    tie_stop,
                    accidental_display,
                    accidental_cautionary,
                    ..
                } = &mut m.events[e_idx]
                {
                    let key_alt = key_signature_alter(cur_key, *step);
                    if *tie_stop {
                        if g_idx == 0 && m.new_system && *alter != key_alt {
                            *accidental_display = alter_to_accidental_name(*alter);
                            *accidental_cautionary = true;
                        } else {
                            *accidental_display = None;
                            *accidental_cautionary = false;
                        }
                        continue;
                    }

                    let expected = m_acc
                        .get(&(*step, *octave))
                        .copied()
                        .unwrap_or(key_alt);
                    if *alter != expected {
                        m_acc.insert((*step, *octave), *alter);
                        *accidental_display = alter_to_accidental_name(*alter);
                        *accidental_cautionary = false;
                    } else {
                        *accidental_display = None;
                        *accidental_cautionary = false;
                    }
                }
            }
        }
    }
}

/// Supprime toute liaison `<tie>` devenue orpheline (ex. si une note a été corrigée ou retirée)
/// et propage l'altération (`alter`) le long des liaisons traversant une barre de mesure ou un
/// saut de ligne lorsque la note cible n'a pas d'altération explicite contradictoire.
fn sanitize_ties(measures: &mut [ParsedMeasure]) {
    let mut prev_starts: Vec<(usize, usize, (char, i8, i8), bool)> = Vec::new();

    for m_idx in 0..measures.len() {
        let groups = event_group_ranges(&measures[m_idx].events);
        for range in groups {
            if matches!(measures[m_idx].events[range.0], MeasureEvent::Rest { .. }) {
                for (pm, pe, _, _) in prev_starts.drain(..) {
                    if let MeasureEvent::Note { tie_start, .. } = &mut measures[pm].events[pe] {
                        *tie_start = false;
                    }
                }
                continue;
            }

            let mut matched_prev = vec![false; prev_starts.len()];
            let mut next_starts: Vec<(usize, usize, (char, i8, i8), bool)> = Vec::new();

            for e_idx in range.0..range.1 {
                if let MeasureEvent::Note {
                    step,
                    alter,
                    octave,
                    tie_start,
                    tie_stop,
                    ..
                } = &mut measures[m_idx].events[e_idx]
                {
                    let mut pitch = (*step, *alter, *octave);
                    let mut carried = false;
                    if *tie_stop {
                        if let Some(pos) = prev_starts
                            .iter()
                            .enumerate()
                            .position(|(k, (_, _, p, _))| !matched_prev[k] && *p == pitch)
                        {
                            carried = prev_starts[pos].3;
                            matched_prev[pos] = true;
                        } else if let Some(pos) = prev_starts.iter().enumerate().position(
                            |(k, (pm, _, (ps, _, po), prev_carried))| {
                                !matched_prev[k]
                                    && (*pm < m_idx || *prev_carried)
                                    && *ps == *step
                                    && *po == *octave
                            },
                        ) {
                            // Liaison par-dessus barre / saut de ligne ou prolongation d'une chaîne
                            // liée : la note cible hérite obligatoirement de l'altération d'origine !
                            let carried_alter = prev_starts[pos].2 .1;
                            *alter = carried_alter;
                            pitch = (*step, carried_alter, *octave);
                            carried = true;
                            matched_prev[pos] = true;
                        } else {
                            *tie_stop = false;
                        }
                    }
                    if *tie_start {
                        next_starts.push((m_idx, e_idx, pitch, carried));
                    }
                }
            }

            for (k, (pm, pe, _, _)) in prev_starts.into_iter().enumerate() {
                if !matched_prev[k] {
                    if let MeasureEvent::Note { tie_start, .. } = &mut measures[pm].events[pe] {
                        *tie_start = false;
                    }
                }
            }
            prev_starts = next_starts;
        }
    }

    for (pm, pe, _, _) in prev_starts {
        if let MeasureEvent::Note { tie_start, .. } = &mut measures[pm].events[pe] {
            *tie_start = false;
        }
    }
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
        has_explicit_accidental: bool,
        carried_accidental: bool,
        slur_start: bool,
        slur_stop: bool,
    }

    let same_tie_pitch = |p: &ChordNoteRef, c: &ChordNoteRef| -> bool {
        if p.pitch == c.pitch {
            return true;
        }
        // Par-dessus une barre de mesure, un saut de ligne ou le long d'une chaîne de liaisons
        // prolongeant une altération reportée (`p.carried_accidental`), une note liée sans
        // altération explicite imprimée conserve la hauteur `(step, octave)` et hérite de `alter`.
        (c.m_idx > p.m_idx || p.carried_accidental)
            && p.pitch.0 == c.pitch.0
            && p.pitch.2 == c.pitch.2
            && !c.has_explicit_accidental
    };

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
                    accidental_display,
                    slur_start,
                    slur_stop,
                    ..
                } => {
                    let item = ChordNoteRef {
                        m_idx,
                        e_idx,
                        pitch: (*step, *alter, *octave),
                        has_explicit_accidental: accidental_display.is_some(),
                        carried_accidental: false,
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

    for g_pos in 0..groups.len() {
        let Some(mut cur_group) = groups[g_pos].clone() else {
            // Un silence (même un demi-soupir) interrompt toute liaison de phrasé ouverte :
            // permet ainsi à un `slurStop` syncopé après le silence d'être reconnu comme `<tie>`.
            prev_group = None;
            open_phrase_slur = false;
            continue;
        };

        let mut tied_any = false;

        if let Some(prev) = &prev_group {
            // 1. Cas nominal : `prev.slur_start` + `cur.slur_stop` sur la même hauteur (y compris altération reportée).
            for p_note in prev {
                if !p_note.slur_start {
                    continue;
                }
                if let Some(c_note) = cur_group
                    .iter_mut()
                    .find(|c| c.slur_stop && same_tie_pitch(p_note, c))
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
                        alter,
                        slur_stop,
                        tie_stop,
                        ..
                    } = &mut measures[c_note.m_idx].events[c_note.e_idx]
                    {
                        *alter = p_note.pitch.1;
                        *slur_stop = false;
                        *tie_stop = true;
                    }
                    if c_note.pitch.1 != p_note.pitch.1 || p_note.carried_accidental {
                        c_note.carried_accidental = true;
                    }
                    c_note.pitch.1 = p_note.pitch.1;
                    tied_any = true;
                    open_phrase_slur = false;
                }
            }

            // 2. Cas syncope : `slurStop` orphelin (sans phrasé ouvert) sur la même hauteur.
            if !tied_any && !open_phrase_slur {
                for c_note in &mut cur_group {
                    if !c_note.slur_stop {
                        continue;
                    }
                    if let Some(p_note) = prev.iter().find(|p| same_tie_pitch(p, c_note)) {
                        if let MeasureEvent::Note { tie_start, .. } =
                            &mut measures[p_note.m_idx].events[p_note.e_idx]
                        {
                            *tie_start = true;
                        }
                        if let MeasureEvent::Note {
                            alter,
                            slur_stop,
                            tie_stop,
                            ..
                        } = &mut measures[c_note.m_idx].events[c_note.e_idx]
                        {
                            *alter = p_note.pitch.1;
                            *slur_stop = false;
                            *tie_stop = true;
                        }
                        if c_note.pitch.1 != p_note.pitch.1 || p_note.carried_accidental {
                            c_note.carried_accidental = true;
                        }
                        c_note.pitch.1 = p_note.pitch.1;
                        tied_any = true;
                    }
                }
            }

            // 2B. Cas saut de ligne / barre de mesure : amorce `slurStart` coupée en fin de portée
            //     suivie immédiatement par la même note au début de la mesure suivante sans `slurStop`
            //     de phrasé immédiatement après.
            if !tied_any {
                let cur_opens_slur = cur_group.iter().any(|n| n.slur_start);
                let next_closes_phrase = !cur_opens_slur
                    && groups
                        .get(g_pos + 1)
                        .and_then(|opt| opt.as_ref())
                        .map(|ng| {
                            ng.iter()
                                .any(|n| n.slur_stop && !prev.iter().any(|p| same_tie_pitch(p, n)))
                        })
                        .unwrap_or(false);
                if !next_closes_phrase {
                    for p_note in prev {
                        if !p_note.slur_start {
                            continue;
                        }
                        if let Some(c_note) = cur_group
                            .iter_mut()
                            .find(|c| c.m_idx > p_note.m_idx && same_tie_pitch(p_note, c))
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
                                alter,
                                tie_stop,
                                ..
                            } = &mut measures[c_note.m_idx].events[c_note.e_idx]
                            {
                                *alter = p_note.pitch.1;
                                *tie_stop = true;
                            }
                            if c_note.pitch.1 != p_note.pitch.1 || p_note.carried_accidental {
                                c_note.carried_accidental = true;
                            }
                            c_note.pitch.1 = p_note.pitch.1;
                            tied_any = true;
                            open_phrase_slur = false;
                        }
                    }
                }
            }

            // 3. Accords liés (divisi) : propage le `<tie>` à toutes les notes communes tenues.
            if tied_any && prev.len() > 1 && cur_group.len() > 1 {
                for p_note in prev {
                    if let Some(c_note) = cur_group.iter_mut().find(|c| same_tie_pitch(p_note, c)) {
                        if let MeasureEvent::Note { tie_start, .. } =
                            &mut measures[p_note.m_idx].events[p_note.e_idx]
                        {
                            *tie_start = true;
                        }
                        if let MeasureEvent::Note {
                            alter,
                            tie_stop,
                            ..
                        } = &mut measures[c_note.m_idx].events[c_note.e_idx]
                        {
                            *alter = p_note.pitch.1;
                            *tie_stop = true;
                        }
                        if c_note.pitch.1 != p_note.pitch.1 || p_note.carried_accidental {
                            c_note.carried_accidental = true;
                        }
                        c_note.pitch.1 = p_note.pitch.1;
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

/// Supprime les `<slur>` orphelins (début sans fin ou fin sans début), ceux traversant un
/// silence, ou les arcs aberrants (> 1 barre de mesure ou > 6 notes) afin d'éviter des arcs
/// parasites multi-mesures dans Verovio.
fn sanitize_slurs(measures: &mut [ParsedMeasure]) {
    const MAX_SLUR_MEASURE_SPAN: usize = 1;
    const MAX_SLUR_NOTE_SPAN: usize = 6;
    let mut open_start: Option<(usize, usize, usize)> = None; // (m_idx, e_idx, notes_seen)

    for m_idx in 0..measures.len() {
        for e_idx in 0..measures[m_idx].events.len() {
            let (has_start, has_stop, is_chord) = match &measures[m_idx].events[e_idx] {
                MeasureEvent::Note {
                    slur_start,
                    slur_stop,
                    is_chord,
                    ..
                } => (*slur_start, *slur_stop, *is_chord),
                MeasureEvent::Rest { .. } => {
                    // Tout silence (même court) interrompt une liaison vocale ouverte : évite les arcs fantômes.
                    if let Some((om, oe, _)) = open_start.take() {
                        if let MeasureEvent::Note { slur_start, .. } =
                            &mut measures[om].events[oe]
                        {
                            *slur_start = false;
                        }
                    }
                    continue;
                }
            };

            if !is_chord {
                if let Some((_, _, ref mut note_span)) = open_start {
                    *note_span += 1;
                }
            }

            if has_stop {
                if let Some((om, oe, note_span)) = open_start.take() {
                    if m_idx.saturating_sub(om) > MAX_SLUR_MEASURE_SPAN
                        || note_span > MAX_SLUR_NOTE_SPAN
                    {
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
                if let Some((om, oe, _)) = open_start {
                    // Ferme proprement un ancien début resté orphelin.
                    if let MeasureEvent::Note { slur_start, .. } = &mut measures[om].events[oe] {
                        *slur_start = false;
                    }
                }
                open_start = Some((m_idx, e_idx, 0));
            }
        }
    }

    if let Some((om, oe, _)) = open_start {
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

fn parse_time_signature_parts(ts_rest: &str) -> Option<(Option<u8>, u8)> {
    let valid_denom = |d: u8| match d {
        1 | 2 | 4 | 8 | 16 => Some(d),
        _ => None,
    };
    if let Some((b_str, d_str)) = ts_rest.split_once('/') {
        let beats = b_str.parse::<u8>().ok()?;
        let denom = valid_denom(d_str.parse::<u8>().ok()?)?;
        if (1..=16).contains(&beats) {
            return Some((Some(beats), denom));
        }
        return None;
    }
    let denom = ts_rest.parse::<u8>().ok()?;
    let d = match denom {
        1 | 2 | 4 | 8 | 16 => denom,
        _ => 4,
    };
    Some((None, d))
}

fn infer_beats_from_measure(measure: &ParsedMeasure, beat_type: u8) -> Option<u8> {
    let beat_ticks = WHOLE_NOTE_TICKS / (beat_type.max(1) as u32);
    if beat_ticks == 0 {
        return None;
    }
    let total_ticks = measure_events_ticks(&measure.events);
    // N'infère le numérateur que si la mesure tombe exactement sur un multiple de temps
    // correspondant à une mesure chorale usuelle (y compris les mesures asymétriques 5/4, 7/4, 5/8, 7/8).
    if total_ticks == 0 || total_ticks % beat_ticks != 0 {
        return None;
    }
    let beats = total_ticks / beat_ticks;
    let is_standard = match beat_type {
        8 => matches!(beats, 3 | 5 | 6 | 7 | 9 | 12),
        2 => matches!(beats, 2 | 3 | 4),
        _ => matches!(beats, 2 | 3 | 4 | 5 | 6 | 7),
    };
    if is_standard {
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

/// Calcule les bornes `<tuplet type="start|stop" bracket="yes|no"/>` pour chaque événement d'une
/// mesure afin que Verovio grave systématiquement le chiffre `3` (et le crochet si nécessaire)
/// et sépare proprement les triolets consécutifs (ex. 2 triolets de croches à la suite).
fn compute_tuplet_boundaries(events: &[MeasureEvent]) -> Vec<(bool, bool, bool)> {
    let mut flags = vec![(false, false, false); events.len()];
    let groups = event_group_ranges(events);
    let mut g_idx = 0usize;

    while g_idx < groups.len() {
        let Some((actual, normal)) = group_tuplet(events, groups[g_idx]) else {
            g_idx += 1;
            continue;
        };

        // Rassemble la séquence contiguë partageant le même ratio de n-olet.
        let run_start = g_idx;
        let mut run_end = g_idx + 1;
        while run_end < groups.len() && group_tuplet(events, groups[run_end]) == Some((actual, normal))
        {
            run_end += 1;
        }

        // Découpe la séquence en groupes complets (ex. 48 ticks pour un triolet de croches, 96 pour un triolet de noires).
        let mut cur = run_start;
        while cur < run_end {
            let mut sub_end = run_end;
            if actual == 3 && normal == 2 {
                // Cherche le plus petit préfixe (>= 2 événements) formant une unité métrique complète :
                // 24t (triolet de doubles), 48t (triolet de croches ou noire+croche), 96t (triolet de noires), 192t (blanches).
                let mut sum = 0u32;
                let mut max_ev = 0u32;
                for k in cur..run_end {
                    let t = group_duration_ticks(events, groups[k]);
                    sum += t;
                    max_ev = max_ev.max(t);
                    let len = k - cur + 1;
                    if len >= 2
                        && ((sum == 24 && max_ev <= 16)
                            || (sum == 48 && max_ev <= 32)
                            || (sum == 96 && max_ev <= 64)
                            || sum == 192)
                    {
                        sub_end = k + 1;
                        break;
                    }
                }
            }

            if sub_end > cur {
                let first_ev_idx = groups[cur].0;
                let last_ev_idx = groups[sub_end - 1].0;
                let has_rest_or_unbeamed = (cur..sub_end).any(|k| match &events[groups[k].0] {
                    MeasureEvent::Rest { .. } => true,
                    MeasureEvent::Note {
                        note_type, beam, ..
                    } => !matches!(*note_type, "eighth" | "16th" | "32nd" | "64th") || beam.is_none(),
                });
                flags[first_ev_idx].0 = true;
                flags[first_ev_idx].2 = has_rest_or_unbeamed;
                flags[last_ev_idx].1 = true;
            }
            cur = sub_end;
        }

        g_idx = run_end;
    }

    flags
}

fn write_event_xml(
    xml: &mut String,
    event: &MeasureEvent,
    tuplet_start: bool,
    tuplet_stop: bool,
    tuplet_bracket: bool,
) {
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
            accidental_cautionary,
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
                if *accidental_cautionary {
                    xml.push_str(&format!("<accidental cautionary=\"yes\">{acc}</accidental>"));
                } else {
                    xml.push_str(&format!("<accidental>{acc}</accidental>"));
                }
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
            if *tie_stop || *tie_start || *slur_stop || *slur_start || tuplet_start || tuplet_stop {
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
                if tuplet_start {
                    xml.push_str(&format!(
                        "<tuplet type=\"start\" bracket=\"{}\"/>",
                        if tuplet_bracket { "yes" } else { "no" }
                    ));
                }
                if tuplet_stop {
                    xml.push_str("<tuplet type=\"stop\"/>");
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
            if tuplet_start || tuplet_stop {
                xml.push_str("<notations>");
                if tuplet_start {
                    xml.push_str("<tuplet type=\"start\" bracket=\"yes\"/>");
                }
                if tuplet_stop {
                    xml.push_str("<tuplet type=\"stop\"/>");
                }
                xml.push_str("</notations>");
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

// ============================================================================
// Extraction & remplacement chirurgical d'une seule mesure dans un MusicXML
// (utilisés par la ré-analyse localisée haute précision et l'éditeur manuel).
// ============================================================================

#[derive(Debug, Clone)]
pub struct ExtractedMeasureContext {
    pub clef_token: String,
    pub key_fifths: i8,
    pub time_beats: u8,
    pub time_beat_type: u8,
    pub divisions: u32,
    pub events: Vec<EditableMeasureEvent>,
}

fn find_xml_tag_range(haystack: &str, tag: &str, start_from: usize) -> Option<(usize, usize)> {
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut pos = start_from;
    while let Some(rel) = haystack[pos..].find(&open_prefix) {
        let start = pos + rel;
        let after = start + open_prefix.len();
        let next = haystack.as_bytes().get(after).copied();
        if !matches!(next, Some(b'>') | Some(b' ') | Some(b'\n') | Some(b'\t')) {
            pos = after;
            continue;
        }
        let end_rel = haystack[after..].find(&close_tag)?;
        let end = after + end_rel + close_tag.len();
        return Some((start, end));
    }
    None
}

/// Comme `find_xml_tag_range`, mais gère aussi les balises auto-fermantes (`<print .../>`).
fn find_xml_element_range(haystack: &str, tag: &str, start_from: usize) -> Option<(usize, usize)> {
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut pos = start_from;
    while let Some(rel) = haystack[pos..].find(&open_prefix) {
        let start = pos + rel;
        let after = start + open_prefix.len();
        let next = haystack.as_bytes().get(after).copied();
        if !matches!(
            next,
            Some(b'>') | Some(b'/') | Some(b' ') | Some(b'\n') | Some(b'\t')
        ) {
            pos = after;
            continue;
        }
        let gt_rel = haystack[after..].find('>')?;
        let gt_pos = after + gt_rel;
        if haystack.as_bytes().get(gt_pos.saturating_sub(1)) == Some(&b'/') {
            return Some((start, gt_pos + 1));
        }
        let end_rel = haystack[gt_pos + 1..].find(&close_tag)?;
        let end = gt_pos + 1 + end_rel + close_tag.len();
        return Some((start, end));
    }
    None
}

fn xml_inner_text<'a>(block: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let s = block.find(&open)? + open.len();
    let e = block[s..].find(&close)? + s;
    Some(block[s..e].trim())
}

/// Extrait le tempo initial (en noires par minute, `30.0..=240.0`) depuis un document MusicXML
/// (`<sound tempo="..."/>` en priorité, sinon `<metronome><beat-unit>...</beat-unit><per-minute>...</per-minute>`).
pub fn extract_tempo_from_musicxml(xml: &str) -> Option<f32> {
    // 1. Attribut `tempo="..."` sur une balise `<sound ...>`
    let mut pos = 0usize;
    while let Some((s, e)) = find_xml_element_range(xml, "sound", pos) {
        let tag = &xml[s..e];
        for key in ["tempo=\"", "tempo='"] {
            if let Some(kp) = tag.find(key) {
                let quote = key.as_bytes()[key.len() - 1] as char;
                let rest = &tag[kp + key.len()..];
                if let Some(end_q) = rest.find(quote) {
                    if let Ok(val) = rest[..end_q].trim().parse::<f32>() {
                        if val.is_finite() && (25.0..=260.0).contains(&val) {
                            return Some(val.clamp(30.0, 220.0));
                        }
                    }
                }
            }
        }
        pos = e;
    }

    // 2. Balise `<metronome>` (`<beat-unit>`, `<beat-unit-dot/>`, `<per-minute>`)
    if let Some((ms, me)) = find_xml_tag_range(xml, "metronome", 0) {
        let block = &xml[ms..me];
        if let Some(pm_raw) = xml_inner_text(block, "per-minute") {
            let numeric: String = pm_raw
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(pm) = numeric.parse::<f32>() {
                if pm.is_finite() && pm >= 15.0 && pm <= 320.0 {
                    let unit = xml_inner_text(block, "beat-unit").unwrap_or("quarter");
                    let mut factor = match unit {
                        "whole" => 4.0f32,
                        "half" => 2.0,
                        "quarter" => 1.0,
                        "eighth" => 0.5,
                        "16th" => 0.25,
                        _ => 1.0,
                    };
                    if block.contains("<beat-unit-dot") {
                        factor *= 1.5;
                    }
                    let quarter_bpm = pm * factor;
                    if (25.0..=260.0).contains(&quarter_bpm) {
                        return Some(quarter_bpm.clamp(30.0, 220.0));
                    }
                }
            }
        }
    }

    None
}

fn find_part_range(xml: &str, part_id: &str) -> Option<(usize, usize)> {
    let target_attr = format!("id=\"{part_id}\"");
    let mut pos = 0usize;
    while let Some((s, e)) = find_xml_tag_range(xml, "part", pos) {
        let header_end = xml[s..e].find('>').map(|d| s + d).unwrap_or(e);
        if xml[s..header_end].contains(&target_attr) {
            return Some((s, e));
        }
        pos = e;
    }
    None
}

fn clef_to_homr_token(sign: &str, line: u8, octave_change: i8) -> String {
    match (sign, line, octave_change) {
        ("G", 2, -1) => "clef_G2_8vb".to_string(),
        ("G", 2, 1) => "clef_G2_8va".to_string(),
        ("F", 4, _) => "clef_F4".to_string(),
        ("C", 3, _) => "clef_C3".to_string(),
        ("C", 4, _) => "clef_C4".to_string(),
        _ => "clef_G2".to_string(),
    }
}

/// Extrait le contexte musical actif (clef, armure, chiffrage, divisions) et la liste éditable
/// des notes/silences pour `(part_id, measure_number)` dans `xml`.
pub fn extract_editable_measure_from_musicxml(
    xml: &str,
    part_id: &str,
    measure_number: usize,
) -> Result<ExtractedMeasureContext, String> {
    if measure_number == 0 {
        return Err("Le numéro de mesure doit être >= 1.".to_string());
    }
    let (ps, pe) = find_part_range(xml, part_id)
        .ok_or_else(|| format!("Voix '{part_id}' introuvable dans la partition MusicXML."))?;
    let part_xml = &xml[ps..pe];

    let mut divisions: u32 = DIVISIONS_PER_QUARTER;
    let mut key_fifths: i8 = 0;
    let mut time_beats: u8 = 4;
    let mut time_beat_type: u8 = 4;
    let mut clef_token = "clef_G2".to_string();

    let mut pos = 0usize;
    let mut cur_m = 0usize;
    let mut target_measure_xml: Option<&str> = None;

    while let Some((ms, me)) = find_xml_tag_range(part_xml, "measure", pos) {
        cur_m += 1;
        let m_xml = &part_xml[ms..me];

        if let Some((as_, ae)) = find_xml_tag_range(m_xml, "attributes", 0) {
            let attr = &m_xml[as_..ae];
            if let Some(d) = xml_inner_text(attr, "divisions").and_then(|s| s.parse::<u32>().ok()) {
                if d > 0 {
                    divisions = d;
                }
            }
            if let Some((ks, ke)) = find_xml_tag_range(attr, "key", 0) {
                if let Some(f) = xml_inner_text(&attr[ks..ke], "fifths").and_then(|s| s.parse::<i8>().ok()) {
                    key_fifths = f.clamp(-7, 7);
                }
            }
            if let Some((ts, te)) = find_xml_tag_range(attr, "time", 0) {
                let tb = &attr[ts..te];
                if let Some(b) = xml_inner_text(tb, "beats").and_then(|s| s.parse::<u8>().ok()) {
                    time_beats = b;
                }
                if let Some(bt) = xml_inner_text(tb, "beat-type").and_then(|s| s.parse::<u8>().ok()) {
                    time_beat_type = bt;
                }
            }
            if let Some((cs, ce)) = find_xml_tag_range(attr, "clef", 0) {
                let cb = &attr[cs..ce];
                let sign = xml_inner_text(cb, "sign").unwrap_or("G");
                let line = xml_inner_text(cb, "line")
                    .and_then(|s| s.parse::<u8>().ok())
                    .unwrap_or(if sign == "F" { 4 } else { 2 });
                let oct = xml_inner_text(cb, "clef-octave-change")
                    .and_then(|s| s.parse::<i8>().ok())
                    .unwrap_or(0);
                clef_token = clef_to_homr_token(sign, line, oct);
            }
        }

        if cur_m == measure_number {
            target_measure_xml = Some(m_xml);
            break;
        }
        pos = me;
    }

    let m_xml = target_measure_xml.ok_or_else(|| {
        format!("Mesure {measure_number} introuvable dans la voix '{part_id}' ({cur_m} mesure(s)).")
    })?;

    let mut events = Vec::new();
    let mut n_pos = 0usize;
    while let Some((ns, ne)) = find_xml_tag_range(m_xml, "note", n_pos) {
        let n_xml = &m_xml[ns..ne];
        n_pos = ne;
        if n_xml.contains("<grace") {
            continue;
        }
        let is_rest = n_xml.contains("<rest");
        let is_chord = n_xml.contains("<chord");
        let raw_dur = xml_inner_text(n_xml, "duration")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(divisions);
        let ticks = ((raw_dur as u64 * DIVISIONS_PER_QUARTER as u64 + (divisions as u64 / 2))
            / (divisions.max(1) as u64))
            .max(6) as u32;

        let dots = n_xml.matches("<dot/>").count().min(2) as u8;
        let note_type = xml_inner_text(n_xml, "type")
            .map(str::to_string)
            .or_else(|| ticks_to_note_type_and_dots(ticks).map(|(t, _)| t.to_string()))
            .unwrap_or_else(|| "quarter".to_string());

        let (step, alter, octave) = if is_rest {
            ("R".to_string(), 0, 4)
        } else {
            let step = xml_inner_text(n_xml, "step")
                .unwrap_or("C")
                .to_string();
            let alter = xml_inner_text(n_xml, "alter")
                .and_then(|s| s.parse::<i8>().ok())
                .unwrap_or(0);
            let octave = xml_inner_text(n_xml, "octave")
                .and_then(|s| s.parse::<i8>().ok())
                .unwrap_or(4);
            (step, alter, octave)
        };

        let tie_start =
            n_xml.contains("<tie type=\"start\"") || n_xml.contains("<tied type=\"start\"");
        let tie_stop =
            n_xml.contains("<tie type=\"stop\"") || n_xml.contains("<tied type=\"stop\"");

        let (tuplet_actual, tuplet_normal) =
            if let Some((tms, tme)) = find_xml_tag_range(n_xml, "time-modification", 0) {
                let tm = &n_xml[tms..tme];
                let act = xml_inner_text(tm, "actual-notes").and_then(|s| s.parse::<u8>().ok());
                let norm = xml_inner_text(tm, "normal-notes").and_then(|s| s.parse::<u8>().ok());
                match (act, norm) {
                    (Some(a), Some(n)) if a > 0 && n > 0 && a != n => (Some(a), Some(n)),
                    _ => (None, None),
                }
            } else {
                (None, None)
            };

        events.push(EditableMeasureEvent {
            is_rest,
            is_chord,
            step,
            alter,
            octave,
            duration_ticks: ticks,
            note_type,
            dots,
            tie_start,
            tie_stop,
            slur_start: has_slur_mark(n_xml, "start"),
            slur_stop: has_slur_mark(n_xml, "stop"),
            tuplet_actual,
            tuplet_normal,
            lyric: if is_rest {
                None
            } else {
                crate::lyrics::lyric_display_from_note_xml(n_xml)
            },
        });
    }

    Ok(ExtractedMeasureContext {
        clef_token,
        key_fifths,
        time_beats,
        time_beat_type,
        divisions,
        events,
    })
}

/// La note porte une liaison de phrasé `<slur ... type="start|stop">` (ordre des attributs libre).
fn has_slur_mark(n_xml: &str, kind: &str) -> bool {
    let want = format!("type=\"{kind}\"");
    let mut rest = n_xml;
    while let Some(i) = rest.find("<slur") {
        let tag = &rest[i..];
        let end = tag.find('>').unwrap_or(tag.len());
        if tag[..end].contains(&want) {
            return true;
        }
        rest = &tag[end..];
    }
    false
}

/// Convertit une tranche de symboles `DecodedSymbol` (une mesure isolée reconnue par `homr`)
/// en événements éditables normalisés selon la clef, l'armure et la signature rythmique connues.
/// Retourne `(events, naturally_exact_duration)`.
pub fn convert_decoded_symbols_to_editable_measure(
    symbols: &[DecodedSymbol],
    clef_token: &str,
    key_fifths: i8,
    time_sig: (u8, u8),
    force_monophonic: bool,
) -> (Vec<EditableMeasureEvent>, bool) {
    let clef = parse_clef_token(clef_token).unwrap_or_default();
    let target_ticks = measure_duration_ticks(time_sig);

    let mut prefixed = Vec::with_capacity(symbols.len() + 3);
    prefixed.push(DecodedSymbol {
        rhythm: clef_token.to_string(),
        pitch: "_".to_string(),
        lift: "_".to_string(),
        position: ".".to_string(),
        articulation: ".".to_string(),
        slur: ".".to_string(),
        attention: None,
    });
    prefixed.push(DecodedSymbol {
        rhythm: format!("keySignature_{key_fifths}"),
        pitch: ".".to_string(),
        lift: ".".to_string(),
        position: ".".to_string(),
        articulation: ".".to_string(),
        slur: ".".to_string(),
        attention: None,
    });

    let mut skip_next_chord_note = false;
    for s in symbols {
        let tok = s.rhythm.as_str();
        if tok.starts_with("clef_")
            || tok.starts_with("keySignature_")
            || tok.starts_with("timeSignature/")
            || tok == "systemBreak"
            || tok.contains("barline")
            || tok.contains("repeat")
        {
            continue;
        }
        if force_monophonic {
            if tok == "chord" {
                skip_next_chord_note = true;
                continue;
            }
            if skip_next_chord_note {
                skip_next_chord_note = false;
                continue;
            }
        }
        prefixed.push(s.clone());
    }

    let (measures, _) = parse_voice_symbols(&prefixed, clef);
    let Some(mut measure) = measures.into_iter().next() else {
        return (
            vec![EditableMeasureEvent {
                is_rest: true,
                is_chord: false,
                step: "R".to_string(),
                alter: 0,
                octave: 4,
                duration_ticks: target_ticks,
                note_type: "whole".to_string(),
                dots: 0,
                tie_start: false,
                tie_stop: false,
                slur_start: false,
                slur_stop: false,
                tuplet_actual: None,
                tuplet_normal: None,
                lyric: None,
            }],
            false,
        );
    };

    let raw_ticks = measure_events_ticks(&measure.events);
    let naturally_exact = raw_ticks == target_ticks;
    repair_measure_duration(&mut measure, target_ticks, time_sig);

    let mut single = vec![measure];
    convert_same_pitch_slurs_to_ties(&mut single);
    let final_m = single.remove(0);

    let editable: Vec<EditableMeasureEvent> = final_m
        .events
        .into_iter()
        .map(|ev| match ev {
            MeasureEvent::Note {
                step,
                alter,
                octave,
                duration_ticks,
                note_type,
                dots,
                is_chord,
                tuplet,
                tie_start,
                tie_stop,
                slur_start,
                slur_stop,
                ..
            } => EditableMeasureEvent {
                is_rest: false,
                is_chord,
                step: step.to_string(),
                alter,
                octave,
                duration_ticks,
                note_type: note_type.to_string(),
                dots,
                tie_start,
                tie_stop,
                slur_start,
                slur_stop,
                tuplet_actual: tuplet.map(|(a, _)| a.min(255) as u8),
                tuplet_normal: tuplet.map(|(_, n)| n.min(255) as u8),
                lyric: None,
            },
            MeasureEvent::Rest {
                duration_ticks,
                note_type,
                dots,
                tuplet,
                ..
            } => EditableMeasureEvent {
                is_rest: true,
                is_chord: false,
                step: "R".to_string(),
                alter: 0,
                octave: 4,
                duration_ticks,
                note_type: note_type.to_string(),
                dots,
                tie_start: false,
                tie_stop: false,
                slur_start: false,
                slur_stop: false,
                tuplet_actual: tuplet.map(|(a, _)| a.min(255) as u8),
                tuplet_normal: tuplet.map(|(_, n)| n.min(255) as u8),
                lyric: None,
            },
        })
        .collect();

    (editable, naturally_exact)
}

enum AttrPatch<T> {
    Keep,
    Set(T),
    Remove,
}

fn format_clef_inline(clef: ClefInfo) -> String {
    let mut s = format!("<clef><sign>{}</sign><line>{}</line>", clef.sign, clef.line);
    if clef.octave_change != 0 {
        s.push_str(&format!(
            "<clef-octave-change>{}</clef-octave-change>",
            clef.octave_change
        ));
    }
    s.push_str("</clef>");
    s
}

fn upsert_or_remove_child_tag(
    attr_block: &mut String,
    tag: &str,
    replacement: Option<&str>,
    insert_before_tags: &[&str],
) {
    if let Some((s, e)) = find_xml_tag_range(attr_block, tag, 0) {
        match replacement {
            Some(rep) => attr_block.replace_range(s..e, rep),
            None => attr_block.replace_range(s..e, ""),
        }
        return;
    }
    let Some(rep) = replacement else {
        return;
    };
    // Insère dans l'ordre DTD MusicXML (<divisions>, <key>, <time>, <staves>, <clef>).
    let mut insert_pos: Option<usize> = None;
    for &before_tag in insert_before_tags {
        if let Some((bs, _)) = find_xml_tag_range(attr_block, before_tag, 0) {
            insert_pos = Some(bs);
            break;
        }
    }
    let pos = insert_pos
        .or_else(|| attr_block.rfind("</attributes>"))
        .unwrap_or(attr_block.len());
    attr_block.insert_str(pos, rep);
}

fn build_patched_attributes_xml(
    preserved_attributes: &[String],
    divisions_override: Option<u32>,
    key_patch: AttrPatch<i8>,
    time_patch: AttrPatch<(u8, u8)>,
    clef_patch: AttrPatch<ClefInfo>,
) -> Option<String> {
    let need_block = !preserved_attributes.is_empty()
        || divisions_override.is_some()
        || matches!(key_patch, AttrPatch::Set(_))
        || matches!(time_patch, AttrPatch::Set(_))
        || matches!(clef_patch, AttrPatch::Set(_));
    if !need_block {
        return None;
    }

    let mut block = if let Some(first) = preserved_attributes.first() {
        first.trim().to_string()
    } else {
        "<attributes></attributes>".to_string()
    };

    if let Some(div) = divisions_override {
        let rep = format!("<divisions>{div}</divisions>");
        upsert_or_remove_child_tag(&mut block, "divisions", Some(&rep), &["key", "time", "staves", "clef"]);
    }
    match key_patch {
        AttrPatch::Keep => {}
        AttrPatch::Set(k) => {
            let rep = format!("<key><fifths>{k}</fifths></key>");
            upsert_or_remove_child_tag(&mut block, "key", Some(&rep), &["time", "staves", "clef"]);
        }
        AttrPatch::Remove => {
            upsert_or_remove_child_tag(&mut block, "key", None, &[]);
        }
    }
    match time_patch {
        AttrPatch::Keep => {}
        AttrPatch::Set((b, bt)) => {
            let rep = format!("<time><beats>{b}</beats><beat-type>{bt}</beat-type></time>");
            upsert_or_remove_child_tag(&mut block, "time", Some(&rep), &["staves", "clef"]);
        }
        AttrPatch::Remove => {
            upsert_or_remove_child_tag(&mut block, "time", None, &[]);
        }
    }
    match clef_patch {
        AttrPatch::Keep => {}
        AttrPatch::Set(clef) => {
            let rep = format_clef_inline(clef);
            upsert_or_remove_child_tag(&mut block, "clef", Some(&rep), &[]);
        }
        AttrPatch::Remove => {
            upsert_or_remove_child_tag(&mut block, "clef", None, &[]);
        }
    }

    // Supprime le bloc `<attributes>` s'il ne contient plus aucun élément enfant.
    if let (Some(gt), Some(close)) = (block.find('>'), block.rfind("</attributes>")) {
        if block[gt + 1..close].trim().is_empty() {
            return None;
        }
    }
    Some(block)
}

fn list_musicxml_part_ids(xml: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut pos = 0usize;
    while let Some((s, e)) = find_xml_tag_range(xml, "part", pos) {
        let header_end = xml[s..e].find('>').map(|d| s + d).unwrap_or(e);
        let header = &xml[s..header_end];
        if let Some(id_pos) = header.find("id=\"") {
            let after = &header[id_pos + 4..];
            if let Some(end_q) = after.find('"') {
                ids.push(after[..end_q].to_string());
            }
        }
        pos = e;
    }
    ids
}

fn patch_other_part_measure_attributes(
    xml: &str,
    part_id: &str,
    measure_number: usize,
    key_override: Option<i8>,
    time_override: Option<(u8, u8)>,
) -> Result<String, String> {
    if key_override.is_none() && time_override.is_none() {
        return Ok(xml.to_string());
    }
    let prev_ctx = if measure_number > 1 {
        extract_editable_measure_from_musicxml(xml, part_id, measure_number - 1).ok()
    } else {
        None
    };
    let (ps, pe) = match find_part_range(xml, part_id) {
        Some(r) => r,
        None => return Ok(xml.to_string()),
    };
    let part_xml = &xml[ps..pe];

    let mut pos = 0usize;
    let mut cur_m = 0usize;
    let mut target_range: Option<(usize, usize)> = None;
    while let Some((ms, me)) = find_xml_tag_range(part_xml, "measure", pos) {
        cur_m += 1;
        if cur_m == measure_number {
            target_range = Some((ps + ms, ps + me));
            break;
        }
        pos = me;
    }
    let Some((abs_ms, abs_me)) = target_range else {
        return Ok(xml.to_string());
    };
    let m_xml = &xml[abs_ms..abs_me];
    let Some(open_end) = m_xml.find('>').map(|d| d + 1) else {
        return Ok(xml.to_string());
    };

    let key_patch = match key_override {
        Some(k) => {
            if measure_number > 1 && prev_ctx.as_ref().map(|p| p.key_fifths) == Some(k) {
                AttrPatch::Remove
            } else {
                AttrPatch::Set(k)
            }
        }
        None => AttrPatch::Keep,
    };
    let time_patch = match time_override {
        Some((b, bt)) => {
            if measure_number > 1
                && prev_ctx
                    .as_ref()
                    .map(|p| (p.time_beats, p.time_beat_type))
                    == Some((b, bt))
            {
                AttrPatch::Remove
            } else {
                AttrPatch::Set((b, bt))
            }
        }
        None => AttrPatch::Keep,
    };

    let mut new_m_xml = m_xml.to_string();
    if let Some((as_, ae)) = find_xml_tag_range(m_xml, "attributes", open_end) {
        let existing = vec![m_xml[as_..ae].to_string()];
        let patched = build_patched_attributes_xml(&existing, None, key_patch, time_patch, AttrPatch::Keep);
        match patched {
            Some(rep) => new_m_xml.replace_range(as_..ae, &rep),
            None => new_m_xml.replace_range(as_..ae, ""),
        }
    } else if let Some(rep) =
        build_patched_attributes_xml(&[], None, key_patch, time_patch, AttrPatch::Keep)
    {
        new_m_xml.insert_str(open_end, &format!("\n      {rep}"));
    }

    let mut out = String::with_capacity(xml.len() + 64);
    out.push_str(&xml[..abs_ms]);
    out.push_str(&new_m_xml);
    out.push_str(&xml[abs_me..]);
    Ok(out)
}

/// Remplace chirurgicalement uniquement les notes/silences de `(part_id, measure_number)` dans
/// `xml`, en préservant intégralement `<attributes>`, `<barline>` et toutes les autres mesures/voix.
pub fn replace_measure_in_musicxml(
    xml: &str,
    part_id: &str,
    measure_number: usize,
    new_events: &[EditableMeasureEvent],
) -> Result<String, String> {
    replace_measure_in_musicxml_with_attributes(xml, part_id, measure_number, new_events, None)
}

/// Remplace chirurgicalement les notes/silences (et optionnellement l'armure, le chiffrage et la clef)
/// de `(part_id, measure_number)` dans `xml`. Lorsque `apply_key_time_to_all_parts` est activé,
/// l'armure / le chiffrage est propagé ou nettoyé sur l'ensemble des pupitres à cette mesure.
pub fn replace_measure_in_musicxml_with_attributes(
    xml: &str,
    part_id: &str,
    measure_number: usize,
    new_events: &[EditableMeasureEvent],
    attr_override: Option<&MeasureAttributeOverride>,
) -> Result<String, String> {
    replace_measure_in_musicxml_inner(xml, part_id, measure_number, new_events, attr_override, true)
}

/// Comme `replace_measure_in_musicxml_with_attributes`, avec `sync_adjacent = false` pour ne pas
/// retoucher les mesures voisines (les deux bouts d'une liaison sont alors écrits par l'appelant).
pub fn replace_measure_in_musicxml_with_options(
    xml: &str,
    part_id: &str,
    measure_number: usize,
    new_events: &[EditableMeasureEvent],
    attr_override: Option<&MeasureAttributeOverride>,
    sync_adjacent: bool,
) -> Result<String, String> {
    replace_measure_in_musicxml_inner(xml, part_id, measure_number, new_events, attr_override, sync_adjacent)
}

fn editable_onset_groups(events: &[EditableMeasureEvent]) -> Vec<(usize, usize)> {
    let mut groups = Vec::new();
    let mut i = 0usize;
    while i < events.len() {
        let start = i;
        i += 1;
        if !events[start].is_rest {
            while i < events.len() && !events[i].is_rest && events[i].is_chord {
                i += 1;
            }
        }
        groups.push((start, i));
    }
    groups
}

fn replace_measure_in_musicxml_inner(
    xml: &str,
    part_id: &str,
    measure_number: usize,
    new_events: &[EditableMeasureEvent],
    attr_override: Option<&MeasureAttributeOverride>,
    sync_adjacent_ties: bool,
) -> Result<String, String> {
    let ctx = extract_editable_measure_from_musicxml(xml, part_id, measure_number)?;
    let prev_ctx = if measure_number > 1 {
        extract_editable_measure_from_musicxml(xml, part_id, measure_number - 1).ok()
    } else {
        None
    };

    let eff_key_fifths = attr_override
        .and_then(|o| o.key_fifths)
        .map(|k| k.clamp(-7, 7))
        .unwrap_or(ctx.key_fifths);
    let eff_time_beats = attr_override
        .and_then(|o| o.time_beats)
        .filter(|&b| b > 0)
        .unwrap_or(ctx.time_beats);
    let eff_time_beat_type = attr_override
        .and_then(|o| o.time_beat_type)
        .filter(|&bt| matches!(bt, 1 | 2 | 4 | 8 | 16))
        .unwrap_or(ctx.time_beat_type);
    let eff_clef_token = attr_override
        .and_then(|o| o.clef.as_deref())
        .unwrap_or(&ctx.clef_token);

    let key_patch = match attr_override.and_then(|o| o.key_fifths) {
        Some(k) => {
            let k = k.clamp(-7, 7);
            if measure_number > 1 && prev_ctx.as_ref().map(|p| p.key_fifths) == Some(k) {
                AttrPatch::Remove
            } else {
                AttrPatch::Set(k)
            }
        }
        None => AttrPatch::Keep,
    };
    let time_patch = match (
        attr_override.and_then(|o| o.time_beats),
        attr_override.and_then(|o| o.time_beat_type),
    ) {
        (Some(b), Some(bt)) if b > 0 && matches!(bt, 1 | 2 | 4 | 8 | 16) => {
            if measure_number > 1
                && prev_ctx
                    .as_ref()
                    .map(|p| (p.time_beats, p.time_beat_type))
                    == Some((b, bt))
            {
                AttrPatch::Remove
            } else {
                AttrPatch::Set((b, bt))
            }
        }
        _ => AttrPatch::Keep,
    };
    let clef_patch = match attr_override.and_then(|o| o.clef.as_deref()) {
        Some(c_tok) => {
            if let Some(clef_info) = parse_clef_token(c_tok) {
                if measure_number > 1
                    && prev_ctx.as_ref().map(|p| p.clef_token.as_str()) == Some(c_tok)
                {
                    AttrPatch::Remove
                } else {
                    AttrPatch::Set(clef_info)
                }
            } else {
                AttrPatch::Keep
            }
        }
        None => AttrPatch::Keep,
    };
    let _ = eff_clef_token;

    let (ps, pe) = find_part_range(xml, part_id)
        .ok_or_else(|| format!("Voix '{part_id}' introuvable."))?;
    let part_xml = &xml[ps..pe];

    let mut pos = 0usize;
    let mut cur_m = 0usize;
    let mut target_range: Option<(usize, usize)> = None;
    while let Some((ms, me)) = find_xml_tag_range(part_xml, "measure", pos) {
        cur_m += 1;
        if cur_m == measure_number {
            target_range = Some((ps + ms, ps + me));
            break;
        }
        pos = me;
    }

    let (abs_ms, abs_me) = target_range
        .ok_or_else(|| format!("Mesure {measure_number} introuvable dans '{part_id}'."))?;
    let m_xml = &xml[abs_ms..abs_me];

    // Préserve la balise ouvrante `<measure ...>`, `<print .../>`, `<attributes>` et `<barline>`.
    let open_end = m_xml
        .find('>')
        .ok_or_else(|| "Balise <measure> malformée.".to_string())?
        + 1;
    let open_tag = &m_xml[..open_end];

    let mut preserved_prints = Vec::new();
    let mut p_pos = open_end;
    while let Some((s, e)) = find_xml_element_range(m_xml, "print", p_pos) {
        preserved_prints.push(m_xml[s..e].to_string());
        p_pos = e;
    }
    let measure_has_new_system = preserved_prints
        .iter()
        .any(|p| p.contains("new-system=\"yes\"") || p.contains("new-page=\"yes\""));

    let mut preserved_attributes = Vec::new();
    let mut a_pos = open_end;
    while let Some((s, e)) = find_xml_tag_range(m_xml, "attributes", a_pos) {
        preserved_attributes.push(m_xml[s..e].to_string());
        a_pos = e;
    }

    let mut preserved_barlines = Vec::new();
    let mut b_pos = open_end;
    while let Some((s, e)) = find_xml_tag_range(m_xml, "barline", b_pos) {
        preserved_barlines.push(m_xml[s..e].to_string());
        b_pos = e;
    }

    let mut rebuilt = String::new();
    rebuilt.push_str(open_tag);
    rebuilt.push('\n');
    for pr in &preserved_prints {
        rebuilt.push_str("      ");
        rebuilt.push_str(pr.trim());
        rebuilt.push('\n');
    }

    let has_tuplet = new_events.iter().any(|ev| {
        matches!(
            (ev.tuplet_actual, ev.tuplet_normal),
            (Some(a), Some(n)) if a > 0 && n > 0 && a != n
        )
    });
    let need_div_upscale = has_tuplet && ctx.divisions % 3 != 0;
    let effective_divisions = if need_div_upscale {
        DIVISIONS_PER_QUARTER
    } else {
        ctx.divisions
    };

    if let Some(patched_attr) = build_patched_attributes_xml(
        &preserved_attributes,
        if need_div_upscale {
            Some(effective_divisions)
        } else {
            None
        },
        key_patch,
        time_patch,
        clef_patch,
    ) {
        rebuilt.push_str("      ");
        rebuilt.push_str(&patched_attr);
        rebuilt.push('\n');
    }
    for extra_attr in preserved_attributes.iter().skip(1) {
        rebuilt.push_str("      ");
        rebuilt.push_str(extra_attr.trim());
        rebuilt.push('\n');
    }
    // Les barres de gauche (reprise ouvrante `||:`) restent avant les notes.
    let (left_barlines, right_barlines): (Vec<String>, Vec<String>) = preserved_barlines
        .into_iter()
        .partition(|bl| bl.contains("location=\"left\""));
    for bl in &left_barlines {
        rebuilt.push_str("      ");
        rebuilt.push_str(bl.trim());
        rebuilt.push('\n');
    }

    let target_ticks = measure_duration_ticks((eff_time_beats, eff_time_beat_type));
    let mut measure_accidentals: HashMap<(char, i8), i8> = HashMap::new();

    if new_events.is_empty() {
        let dur_scaled = ((target_ticks as u64 * effective_divisions as u64)
            / DIVISIONS_PER_QUARTER as u64)
            .max(1);
        rebuilt.push_str(&format!(
            "      <note><rest measure=\"yes\"/><duration>{dur_scaled}</duration><voice>1</voice><type>whole</type></note>\n"
        ));
    } else {
        let mut measure_events: Vec<MeasureEvent> = Vec::with_capacity(new_events.len());
        let mut onset_group_idx: usize = 0;
        let mut seen_any_onset = false;
        for ev in new_events {
            if !ev.is_chord || ev.is_rest {
                if seen_any_onset {
                    onset_group_idx += 1;
                }
                seen_any_onset = true;
            }
            let tuplet = match (ev.tuplet_actual, ev.tuplet_normal) {
                (Some(a), Some(n)) if a > 0 && n > 0 && a != n => Some((a as u32, n as u32)),
                _ => None,
            };
            let note_type: &'static str = match ev.note_type.as_str() {
                "whole" => "whole",
                "half" => "half",
                "quarter" => "quarter",
                "eighth" => "eighth",
                "16th" => "16th",
                "32nd" => "32nd",
                "64th" => "64th",
                _ => "quarter",
            };
            if ev.is_rest {
                let is_whole_m = new_events.len() == 1 && ev.duration_ticks >= target_ticks;
                measure_events.push(MeasureEvent::Rest {
                    duration_ticks: ev.duration_ticks.max(1),
                    note_type,
                    dots: ev.dots.min(2),
                    is_measure_rest: is_whole_m,
                    tuplet,
                });
                continue;
            }

            let step_char = ev
                .step
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase())
                .filter(|c| matches!(c, 'A'..='G'))
                .unwrap_or('C');
            let alter = ev.alter.clamp(-2, 2);
            let octave = ev.octave.clamp(0, 8);

            let key_alt = key_signature_alter(eff_key_fifths, step_char);
            let (accidental_display, accidental_cautionary) = if ev.tie_stop {
                if onset_group_idx == 0 && measure_has_new_system && alter != key_alt {
                    (alter_to_accidental_name(alter), true)
                } else {
                    (None, false)
                }
            } else {
                let expected_alter = measure_accidentals
                    .get(&(step_char, octave))
                    .copied()
                    .unwrap_or(key_alt);
                if alter != expected_alter {
                    measure_accidentals.insert((step_char, octave), alter);
                    (alter_to_accidental_name(alter), false)
                } else {
                    (None, false)
                }
            };

            measure_events.push(MeasureEvent::Note {
                step: step_char,
                alter,
                octave,
                duration_ticks: ev.duration_ticks.max(1),
                note_type,
                dots: ev.dots.min(2),
                is_chord: ev.is_chord,
                is_grace: false,
                tuplet,
                accidental_display,
                accidental_cautionary,
                beam: None,
                slur_start: ev.slur_start,
                slur_stop: ev.slur_stop,
                tie_start: ev.tie_start,
                tie_stop: ev.tie_stop,
            });
        }

        // Calcule les bornes de triolets (avant mise à l'échelle des ticks vers `effective_divisions`)
        // et ligature proprement les groupes de croches/doubles en triolet.
        let tuplet_flags = compute_tuplet_boundaries(&measure_events);
        {
            let mut beam_run: Vec<usize> = Vec::new();
            let flush_beam_run = |evs: &mut [MeasureEvent], run: &mut Vec<usize>| {
                if run.len() >= 2 {
                    let last = run.len() - 1;
                    for (pos, &idx) in run.iter().enumerate() {
                        if let MeasureEvent::Note { beam, .. } = &mut evs[idx] {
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
                run.clear();
            };
            for (idx, (t_start, t_stop, _)) in tuplet_flags.iter().enumerate() {
                let beamable_tuplet = matches!(
                    measure_events[idx],
                    MeasureEvent::Note {
                        note_type: "eighth" | "16th" | "32nd",
                        tuplet: Some(_),
                        is_chord: false,
                        ..
                    }
                );
                if *t_start {
                    flush_beam_run(&mut measure_events, &mut beam_run);
                }
                if beamable_tuplet {
                    beam_run.push(idx);
                } else if !matches!(measure_events[idx], MeasureEvent::Note { is_chord: true, .. }) {
                    flush_beam_run(&mut measure_events, &mut beam_run);
                }
                if *t_stop {
                    flush_beam_run(&mut measure_events, &mut beam_run);
                }
            }
            flush_beam_run(&mut measure_events, &mut beam_run);
        }

        // Ligatures des croches et plus courtes hors triolets, regroupées par temps.
        auto_beam_by_beat(&mut measure_events, eff_time_beats as u32, eff_time_beat_type as u32);

        // Met à l'échelle `duration_ticks` vers `effective_divisions` si différent de 48.
        if effective_divisions != DIVISIONS_PER_QUARTER {
            for ev in &mut measure_events {
                match ev {
                    MeasureEvent::Note { duration_ticks, .. }
                    | MeasureEvent::Rest { duration_ticks, .. } => {
                        *duration_ticks = ((*duration_ticks as u64 * effective_divisions as u64
                            + (DIVISIONS_PER_QUARTER as u64 / 2))
                            / DIVISIONS_PER_QUARTER as u64)
                            .max(1) as u32;
                    }
                }
            }
        }

        for (ev, (t_start, t_stop, t_bracket)) in measure_events.iter().zip(tuplet_flags) {
            write_event_xml(&mut rebuilt, ev, t_start, t_stop, t_bracket);
        }
    }

    for bl in right_barlines {
        rebuilt.push_str("      ");
        rebuilt.push_str(bl.trim());
        rebuilt.push('\n');
    }
    rebuilt.push_str("    </measure>");
    // Paroles : couplet 1 issu des événements édités (syllabique recalculée d'après les tirets et
    // la mesure précédente), autres couplets conservés dans l'ordre des notes chantées.
    let prev_in_word = crate::lyrics::in_word_before_measure(xml, part_id, measure_number);
    let (rebuilt, trailing_in_word) =
        crate::lyrics::write_event_lyrics_into_measure(&rebuilt, new_events, prev_in_word);
    let rebuilt = crate::lyrics::carry_over_measure_lyrics(m_xml, &rebuilt);

    let mut tail = xml[abs_me..].to_string();
    if need_div_upscale {
        // Si la mesure suivante dans le même `<part>` ne redéclare pas `<divisions>`,
        // restaure l'ancien `<divisions>` afin de ne pas décaler le reste du morceau.
        let part_end_rel = pe.saturating_sub(abs_me);
        if let Some((nms, nme)) = find_xml_tag_range(&tail[..part_end_rel], "measure", 0) {
            let next_m_slice = &tail[nms..nme];
            if !next_m_slice.contains("<divisions>") {
                if let Some(gt) = next_m_slice.find('>') {
                    let insert_at = nms + gt + 1;
                    tail.insert_str(
                        insert_at,
                        &format!("\n      <attributes><divisions>{}</divisions></attributes>", ctx.divisions),
                    );
                }
            }
        }
    }

    let mut out = String::with_capacity(xml.len() + rebuilt.len());
    out.push_str(&xml[..abs_ms]);
    out.push_str(&rebuilt);
    out.push_str(&tail);
    // Un tiret ajouté ou retiré en fin de mesure change le statut de la syllabe suivante.
    out = crate::lyrics::resync_following_syllabic(&out, part_id, measure_number, trailing_in_word);

    if let Some(ov) = attr_override {
        if ov.apply_key_time_to_all_parts && (ov.key_fifths.is_some() || ov.time_beats.is_some()) {
            let k_ov = ov.key_fifths.map(|k| k.clamp(-7, 7));
            let t_ov = match (ov.time_beats, ov.time_beat_type) {
                (Some(b), Some(bt)) if b > 0 && matches!(bt, 1 | 2 | 4 | 8 | 16) => Some((b, bt)),
                _ => None,
            };
            for other_pid in list_musicxml_part_ids(&out) {
                if other_pid == part_id {
                    continue;
                }
                out = patch_other_part_measure_attributes(
                    &out,
                    &other_pid,
                    measure_number,
                    k_ov,
                    t_ov,
                )?;
            }
        }
    }

    if sync_adjacent_ties {
        let cur_groups = editable_onset_groups(new_events);

        // 1. Synchronisation avant (`M` -> `M+1`) :
        //    - Si la dernière note de `M` porte `tie_start`, active `tie_stop` sur la 1re note
        //      de `M+1` de même `(step, octave)` ET propage son `alter` le long de toute la
        //      chaîne de notes liées dans `M+1` (ex. bécarre porté de M88 vers M89).
        //    - Sinon, supprime un éventuel `tie_stop` orphelin au début de `M+1`.
        if let Ok(mut next_ctx) =
            extract_editable_measure_from_musicxml(&out, part_id, measure_number + 1)
        {
            let next_groups = editable_onset_groups(&next_ctx.events);
            if let Some(&(n0_s, n0_e)) = next_groups.first() {
                let last_cur_slice: &[EditableMeasureEvent] = cur_groups
                    .last()
                    .map(|&(s, e)| &new_events[s..e])
                    .unwrap_or(&[]);
                let mut changed = false;

                for idx in n0_s..n0_e {
                    if next_ctx.events[idx].is_rest {
                        continue;
                    }
                    let step = next_ctx.events[idx].step.clone();
                    let octave = next_ctx.events[idx].octave;

                    if let Some(src) = last_cur_slice.iter().find(|e| {
                        !e.is_rest
                            && e.tie_start
                            && e.step.eq_ignore_ascii_case(&step)
                            && e.octave == octave
                    }) {
                        let carried_alter = src.alter.clamp(-2, 2);
                        if !next_ctx.events[idx].tie_stop || next_ctx.events[idx].alter != carried_alter {
                            next_ctx.events[idx].tie_stop = true;
                            next_ctx.events[idx].alter = carried_alter;
                            changed = true;
                        }
                        // Propage l'altération le long de la chaîne de liaisons intra-mesure dans `M+1`.
                        let mut chain_active = next_ctx.events[idx].tie_start;
                        for &(gs, ge) in next_groups.iter().skip(1) {
                            if !chain_active {
                                break;
                            }
                            if next_ctx.events[gs].is_rest {
                                break;
                            }
                            if let Some(k) = (gs..ge).find(|&k| {
                                !next_ctx.events[k].is_rest
                                    && next_ctx.events[k].step.eq_ignore_ascii_case(&step)
                                    && next_ctx.events[k].octave == octave
                                    && next_ctx.events[k].tie_stop
                            }) {
                                if next_ctx.events[k].alter != carried_alter {
                                    next_ctx.events[k].alter = carried_alter;
                                    changed = true;
                                }
                                chain_active = next_ctx.events[k].tie_start;
                            } else {
                                break;
                            }
                        }
                    } else if next_ctx.events[idx].tie_stop {
                        next_ctx.events[idx].tie_stop = false;
                        changed = true;
                    }
                }

                if changed {
                    out = replace_measure_in_musicxml_inner(
                        &out,
                        part_id,
                        measure_number + 1,
                        &next_ctx.events,
                        None,
                        false,
                    )?;
                }
            }
        }

        // 2. Synchronisation arrière (`M` -> `M-1`) :
        //    - Active ou retire `tie_start` sur la dernière note de `M-1` de même `(step, octave)`
        //      sans modifier la hauteur d'origine de `M-1`.
        if measure_number > 1 {
            if let Ok(mut prev_ctx) =
                extract_editable_measure_from_musicxml(&out, part_id, measure_number - 1)
            {
                let prev_groups = editable_onset_groups(&prev_ctx.events);
                if let Some(&(p_last_s, p_last_e)) = prev_groups.last() {
                    let first_cur_slice: &[EditableMeasureEvent] = cur_groups
                        .first()
                        .map(|&(s, e)| &new_events[s..e])
                        .unwrap_or(&[]);
                    let mut changed = false;

                    for idx in p_last_s..p_last_e {
                        if prev_ctx.events[idx].is_rest {
                            continue;
                        }
                        let step = prev_ctx.events[idx].step.clone();
                        let octave = prev_ctx.events[idx].octave;
                        let incoming = first_cur_slice.iter().any(|e| {
                            !e.is_rest
                                && e.tie_stop
                                && e.step.eq_ignore_ascii_case(&step)
                                && e.octave == octave
                        });
                        if prev_ctx.events[idx].tie_start != incoming {
                            prev_ctx.events[idx].tie_start = incoming;
                            changed = true;
                        }
                    }

                    if changed {
                        out = replace_measure_in_musicxml_inner(
                            &out,
                            part_id,
                            measure_number - 1,
                            &prev_ctx.events,
                            None,
                            false,
                        )?;
                    }
                }
            }
        }
    }

    if sync_adjacent_ties {
        out = sync_adjacent_slurs(out, part_id, measure_number, &ctx.events, new_events)?;
    }

    Ok(out)
}

/// Liaisons de phrasé à cheval sur une barre : quand l'édition ajoute ou retire la liaison qui
/// part de la dernière note (ou arrive sur la première), la mesure voisine suit. Une liaison
/// inchangée n'est jamais touchée (les longues liaisons reconnues sur la partition restent).
fn sync_adjacent_slurs(
    mut out: String,
    part_id: &str,
    measure_number: usize,
    old_events: &[EditableMeasureEvent],
    new_events: &[EditableMeasureEvent],
) -> Result<String, String> {
    fn group_has(events: &[EditableMeasureEvent], group: Option<(usize, usize)>, f: impl Fn(&EditableMeasureEvent) -> bool) -> bool {
        group.is_some_and(|(s, e)| events[s..e].iter().any(|ev| !ev.is_rest && f(ev)))
    }
    fn first_note(events: &[EditableMeasureEvent], group: Option<(usize, usize)>) -> Option<usize> {
        let (s, e) = group?;
        (s..e).find(|&i| !events[i].is_rest)
    }
    let old_groups = editable_onset_groups(old_events);
    let new_groups = editable_onset_groups(new_events);

    // Départ depuis la dernière note de `M` -> arrivée sur la première note de `M+1`.
    let old_out = group_has(old_events, old_groups.last().copied(), |e| e.slur_start);
    let new_out = group_has(new_events, new_groups.last().copied(), |e| e.slur_start);
    if old_out != new_out {
        if let Ok(mut next) = extract_editable_measure_from_musicxml(&out, part_id, measure_number + 1) {
            let groups = editable_onset_groups(&next.events);
            if let Some(i) = first_note(&next.events, groups.first().copied()) {
                if next.events[i].slur_stop != new_out {
                    next.events[i].slur_stop = new_out;
                    out = replace_measure_in_musicxml_inner(&out, part_id, measure_number + 1, &next.events, None, false)?;
                }
            }
        }
    }

    // Arrivée sur la première note de `M` <- départ depuis la dernière note de `M-1`.
    let old_in = group_has(old_events, old_groups.first().copied(), |e| e.slur_stop);
    let new_in = group_has(new_events, new_groups.first().copied(), |e| e.slur_stop);
    if old_in != new_in && measure_number > 1 {
        if let Ok(mut prev) = extract_editable_measure_from_musicxml(&out, part_id, measure_number - 1) {
            let groups = editable_onset_groups(&prev.events);
            if let Some(i) = first_note(&prev.events, groups.last().copied()) {
                if prev.events[i].slur_start != new_in {
                    prev.events[i].slur_start = new_in;
                    out = replace_measure_in_musicxml_inner(&out, part_id, measure_number - 1, &prev.events, None, false)?;
                }
            }
        }
    }
    Ok(out)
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
            volume: 1.0,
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
            volume: 1.0,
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
            volume: 1.0,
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

    #[test]
    fn enforces_strict_time_signature_integrity_on_overflow_and_underflow() {
        // Reproduit la mesure 18 de September (4/4 = 192 ticks) avec 1 croche E3 dupliquée en trop (216 ticks)
        // suivie d'une mesure 2 trop courte (144 ticks -> doit être complétée par 1 soupir de 48 ticks).
        let mut e_tie_start = sym("note_8", "E3", "_");
        e_tie_start.slur = "slurStart".to_string();
        let mut e_tie_stop = sym("note_8", "E3", "_");
        e_tie_stop.slur = "slurStop".to_string();

        let tokens = vec![
            sym("clef_F4", ".", "."),
            sym("keySignature_3", ".", "."),
            sym("timeSignature/4", ".", "."),
            sym("note_4", "A2", "_"),
            sym("note_8", "F3", "#"),
            e_tie_start,
            e_tie_stop,
            sym("note_8", "E3", "_"),
            sym("note_8", "E3", "_"), // croche en trop (+24 ticks)
            sym("note_8", "D3", "_"),
            sym("note_8", "B2", "_"),
            sym("barline", ".", "."),
            sym("note_2", "B2", "_"),
            sym("note_4", "A2", "_"), // 144 ticks (< 192)
            sym("barline", ".", "."),
        ];

        let (mut measures, _) = parse_voice_symbols(&tokens, ClefInfo { sign: 'F', line: 4, octave_change: 0 });
        assert_eq!(measure_events_ticks(&measures[0].events), 216);
        assert_eq!(measure_events_ticks(&measures[1].events), 144);

        let mut all_parts = vec![measures];
        enforce_time_signature_integrity(&mut all_parts, 2);
        measures = all_parts.remove(0);

        // Les deux mesures doivent désormais respecter exactement 4/4 (192 ticks).
        assert_eq!(measure_events_ticks(&measures[0].events), 192);
        assert_eq!(measure_events_ticks(&measures[1].events), 192);
        // La liaison E3->E3 doit être intacte et la croche dupliquée supprimée (7 notes en M1).
        assert_eq!(measures[0].events.len(), 7);
    }

    #[test]
    fn slurs_do_not_cross_rests_and_allow_syncopated_tie_after_rest() {
        let parts = vec![PartConfig {
            part_id: "P2".to_string(),
            label: "Alto".to_string(),
            midi_channel: 1,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        }];

        // Un `slurStart` orphelin en mesure 1 ne doit pas traverser les silences de mesure 2
        // ni empêcher la liaison de prolongation syncopée `G4 -> G4` après le demi-soupir.
        let mut orphan_start = sym("note_2", "E4", "_");
        orphan_start.slur = "slurStart".to_string();
        let mut sync_stop = sym("note_8", "G4", "#");
        sync_stop.slur = "slurStop".to_string();

        let tokens = vec![
            sym("clef_G2", ".", "."),
            sym("keySignature_3", ".", "."),
            sym("timeSignature/4", ".", "."),
            orphan_start,
            sym("note_2", "F4", "#"),
            sym("barline", ".", "."),
            sym("rest_8", ".", "."),
            sym("note_8", "G4", "#"),
            sync_stop,
            sym("note_2", "A4", "_"),
            sym("note_8", "B4", "_"),
            sym("barline", ".", "."),
        ];

        let (xml, _) = build_musicxml_from_homr_parts("SlurRest", &parts, &[tokens], 122);
        assert!(!xml.contains("<slur "), "Aucune liaison de phrasé ne doit traverser un silence: {xml}");
        assert_eq!(xml.matches("<tie type=\"start\"/>").count(), 1);
        assert_eq!(xml.matches("<tie type=\"stop\"/>").count(), 1);
    }

    #[test]
    fn extract_and_replace_single_measure_preserves_attributes_and_other_measures() {
        let xml = r#"<score-partwise version="3.1">
  <part id="P1">
    <measure number="1">
      <attributes><divisions>48</divisions><key><fifths>3</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>
      <note><pitch><step>A</step><octave>4</octave></pitch><duration>192</duration><voice>1</voice><type>whole</type></note>
    </measure>
    <measure number="2">
      <note><pitch><step>B</step><alter>1</alter><octave>5</octave></pitch><duration>192</duration><voice>1</voice><type>whole</type><accidental>sharp</accidental></note>
      <barline location="right"><bar-style>light-heavy</bar-style></barline>
    </measure>
  </part>
</score-partwise>"#;

        let ctx = extract_editable_measure_from_musicxml(xml, "P1", 2).expect("extract M2");
        assert_eq!(ctx.clef_token, "clef_G2");
        assert_eq!(ctx.key_fifths, 3);
        assert_eq!(ctx.time_beats, 4);
        assert_eq!(ctx.events.len(), 1);
        assert_eq!(ctx.events[0].step, "B");
        assert_eq!(ctx.events[0].alter, 1);

        let fixed = vec![EditableMeasureEvent {
            is_rest: false,
            is_chord: false,
            step: "C".to_string(),
            alter: 1,
            octave: 4,
            duration_ticks: 192,
            note_type: "whole".to_string(),
            dots: 0,
            tie_start: false,
            tie_stop: true,
            slur_start: false,
            slur_stop: false,
            tuplet_actual: None,
            tuplet_normal: None,
            lyric: None,
        }];
        let updated = replace_measure_in_musicxml(xml, "P1", 2, &fixed).expect("replace M2");
        assert!(updated.contains("<step>A</step><octave>4</octave>")); // M1 intacte
        assert!(updated.contains("<step>C</step><alter>1</alter><octave>4</octave>"));
        assert!(!updated.contains("<accidental>sharp</accidental>")); // C# est dans l'armure 3#!
        assert!(updated.contains("<bar-style>light-heavy</bar-style>")); // barre finale préservée
    }

    #[test]
    fn emits_tuplet_notations_and_splits_consecutive_triplets() {
        let parts = vec![PartConfig {
            part_id: "P1".to_string(),
            label: "Soprano".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        }];

        let mut tokens = vec![
            sym("clef_G2", ".", "."),
            sym("keySignature_0", ".", "."),
            sym("timeSignature/4", ".", "."),
        ];
        // Deux triolets de croches consécutifs + une blanche = 4 temps exacts.
        for &(pitch, sl) in &[
            ("G4", "beamStart"),
            ("A4", "beamContinue"),
            ("B4", "beamStop"),
            ("C5", "beamStart"),
            ("B4", "beamContinue"),
            ("A4", "beamStop"),
        ] {
            let mut s = sym("note_12", pitch, "_");
            s.slur = sl.to_string();
            tokens.push(s);
        }
        tokens.push(sym("note_2", "G4", "_"));
        tokens.push(sym("barline", ".", "."));

        let (xml, _) = build_musicxml_from_homr_parts("Triplets", &parts, &[tokens], 100);
        assert_eq!(xml.matches("<actual-notes>3</actual-notes>").count(), 6);
        assert_eq!(xml.matches("<tuplet type=\"start\"").count(), 2);
        assert_eq!(xml.matches("<tuplet type=\"stop\"/>").count(), 2);
    }

    #[test]
    fn recovers_untagged_beamed_eighth_triplet_and_partial_triplet() {
        let parts = vec![PartConfig {
            part_id: "P1".to_string(),
            label: "Soprano".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        }];

        // Mesure 1 : `homr` a manqué le chiffre `3` et émis 3 croches ligaturées (`note_8`) -> 4.5 temps en 4/4.
        // Mesure 2 : `homr` n'a vu le triolet que sur la première note (`note_12, note_8, note_8`).
        let mk_b = |r: &str, p: &str, b: &str| {
            let mut s = sym(r, p, "_");
            s.slur = b.to_string();
            s
        };
        let tokens = vec![
            sym("clef_G2", ".", "."),
            sym("keySignature_0", ".", "."),
            sym("timeSignature/4", ".", "."),
            sym("note_4", "C4", "_"),
            sym("note_4", "D4", "_"),
            sym("note_4", "E4", "_"),
            mk_b("note_8", "F4", "beamStart"),
            mk_b("note_8", "G4", "beamContinue"),
            mk_b("note_8", "A4", "beamStop"),
            sym("barline", ".", "."),
            mk_b("note_12", "G4", "beamStart"),
            mk_b("note_8", "F4", "beamContinue"),
            mk_b("note_8", "E4", "beamStop"),
            sym("note_2.", "D4", "_"),
            sym("barline", ".", "."),
        ];

        let (xml, _) = build_musicxml_from_homr_parts("TripletRecovery", &parts, &[tokens], 100);
        // Les 6 notes des deux triolets doivent toutes être converties en `duration=16` + `<actual-notes>3</actual-notes>`.
        assert_eq!(xml.matches("<duration>16</duration>").count(), 6, "xml={xml}");
        assert_eq!(xml.matches("<actual-notes>3</actual-notes>").count(), 6, "xml={xml}");
        assert_eq!(xml.matches("<tuplet type=\"start\"").count(), 2, "xml={xml}");
        assert_eq!(xml.matches("<tuplet type=\"stop\"/>").count(), 2, "xml={xml}");
    }

    #[test]
    fn extract_and_replace_measure_preserves_triplets_and_upscales_divisions() {
        let xml = r#"<score-partwise version="3.1">
  <part id="P1">
    <measure number="1">
      <attributes><divisions>4</divisions><key><fifths>0</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>
      <note><pitch><step>C</step><octave>4</octave></pitch><duration>16</duration><voice>1</voice><type>whole</type></note>
    </measure>
    <measure number="2">
      <note><pitch><step>D</step><octave>4</octave></pitch><duration>16</duration><voice>1</voice><type>whole</type></note>
    </measure>
  </part>
</score-partwise>"#;

        let trip = |step: &str| EditableMeasureEvent {
            is_rest: false,
            is_chord: false,
            step: step.to_string(),
            alter: 0,
            octave: 4,
            duration_ticks: 16,
            note_type: "eighth".to_string(),
            dots: 0,
            tie_start: false,
            tie_stop: false,
            slur_start: false,
            slur_stop: false,
            tuplet_actual: Some(3),
            tuplet_normal: Some(2),
            lyric: None,
        };
        let half = EditableMeasureEvent {
            is_rest: false,
            is_chord: false,
            step: "G".to_string(),
            alter: 0,
            octave: 4,
            duration_ticks: 144,
            note_type: "half".to_string(),
            dots: 1,
            tie_start: false,
            tie_stop: false,
            slur_start: false,
            slur_stop: false,
            tuplet_actual: None,
            tuplet_normal: None,
            lyric: None,
        };

        let updated = replace_measure_in_musicxml(xml, "P1", 1, &[trip("E"), trip("F"), trip("G"), half])
            .expect("replace M1 with triplet");
        assert!(updated.contains("<divisions>48</divisions>"), "M1 doit passer à divisions=48");
        assert!(updated.contains("<divisions>4</divisions>"), "M2 doit restaurer divisions=4");
        assert_eq!(updated.matches("<actual-notes>3</actual-notes>").count(), 3);
        assert_eq!(updated.matches("<tuplet type=\"start\"").count(), 1);
        assert_eq!(updated.matches("<tuplet type=\"stop\"/>").count(), 1);

        let reextracted = extract_editable_measure_from_musicxml(&updated, "P1", 1).expect("re-extract M1");
        assert_eq!(reextracted.events.len(), 4);
        assert_eq!(reextracted.events[0].tuplet_actual, Some(3));
        assert_eq!(reextracted.events[0].duration_ticks, 16);
        assert_eq!(reextracted.events[3].tuplet_actual, None);
    }

    #[test]
    fn replace_measure_removes_spurious_key_change_across_all_parts() {
        let xml = r#"<score-partwise version="3.1">
  <part id="P1">
    <measure number="1">
      <attributes><divisions>48</divisions><key><fifths>1</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>192</duration><voice>1</voice><type>whole</type></note>
    </measure>
    <measure number="2">
      <attributes><key><fifths>4</fifths></key></attributes>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>192</duration><voice>1</voice><type>whole</type></note>
    </measure>
  </part>
  <part id="P2">
    <measure number="1">
      <attributes><divisions>48</divisions><key><fifths>1</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>F</sign><line>4</line></clef></attributes>
      <note><pitch><step>G</step><octave>3</octave></pitch><duration>192</duration><voice>1</voice><type>whole</type></note>
    </measure>
    <measure number="2">
      <attributes><key><fifths>4</fifths></key></attributes>
      <note><pitch><step>G</step><octave>3</octave></pitch><duration>192</duration><voice>1</voice><type>whole</type></note>
    </measure>
  </part>
</score-partwise>"#;

        let ev = EditableMeasureEvent {
            is_rest: false,
            is_chord: false,
            step: "G".to_string(),
            alter: 0,
            octave: 4,
            duration_ticks: 192,
            note_type: "whole".to_string(),
            dots: 0,
            tie_start: false,
            tie_stop: false,
            slur_start: false,
            slur_stop: false,
            tuplet_actual: None,
            tuplet_normal: None,
            lyric: None,
        };
        let ov = MeasureAttributeOverride {
            clef: None,
            key_fifths: Some(1),
            time_beats: None,
            time_beat_type: None,
            apply_key_time_to_all_parts: true,
        };
        let updated =
            replace_measure_in_musicxml_with_attributes(xml, "P1", 2, &[ev], Some(&ov))
                .expect("strip spurious key change on all parts");
        assert!(!updated.contains("<fifths>4</fifths>"), "l'armure 4# parasite doit être supprimée sur toutes les voix: {updated}");
        assert_eq!(updated.matches("<fifths>1</fifths>").count(), 2);
    }

    #[test]
    fn repeat_barlines_from_omr_are_written_and_kept_by_measure_editor() {
        let part = |id: &str| PartConfig {
            part_id: id.to_string(),
            label: id.to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        };
        let parts = vec![part("P1"), part("P2")];
        let mk = |rhythm: &str, pitch: &str| DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: "_".to_string(),
            position: "upper".to_string(),
            articulation: "_".to_string(),
            slur: "_".to_string(),
            attention: None,
        };
        // M1 | ||: M2 :|| M3 — la reprise ouvrante est lue en début de mesure (portée vide).
        let voice = |with_repeats: bool| {
            let mut v = vec![mk("clef_G2", "."), mk("timeSignature/4", ".")];
            v.push(mk("note_1", "C4"));
            v.push(mk(if with_repeats { "repeatStart" } else { "barline" }, "."));
            v.push(mk("note_1", "D4"));
            v.push(mk(if with_repeats { "repeatEnd" } else { "barline" }, "."));
            v.push(mk("note_1", "E4"));
            v.push(mk("barline", "."));
            v
        };
        let (xml, _) = build_musicxml_from_homr_parts("Reprise", &parts, &[voice(true), voice(true)], 90);
        assert_eq!(xml.matches("<repeat direction=\"forward\"/>").count(), 2, "{xml}");
        assert_eq!(xml.matches("<repeat direction=\"backward\"/>").count(), 2, "{xml}");
        let m2 = xml.split("<measure number=\"2\">").nth(1).unwrap().split("</measure>").next().unwrap();
        assert!(m2.find("forward").unwrap() < m2.find("<note>").unwrap());
        assert!(m2.find("backward").unwrap() > m2.find("<note>").unwrap());

        // Une reprise vue sur une seule des deux voix chantantes est retenue (1 vote sur 2)…
        let (xml_half, _) = build_musicxml_from_homr_parts("Reprise", &parts, &[voice(true), voice(false)], 90);
        assert_eq!(xml_half.matches("direction=\"backward\"").count(), 2);
        // …mais pas sur une voix seule parmi trois.
        let parts3 = vec![part("P1"), part("P2"), part("P3")];
        let (xml_third, _) = build_musicxml_from_homr_parts(
            "Reprise",
            &parts3,
            &[voice(true), voice(false), voice(false)],
            90,
        );
        assert!(!xml_third.contains("<repeat"));

        // L'éditeur de mesure garde la reprise ouvrante avant les notes.
        let ctx = extract_editable_measure_from_musicxml(&xml, "P1", 2).unwrap();
        let mut events = ctx.events.clone();
        events[0].step = "F".into();
        let edited = replace_measure_in_musicxml(&xml, "P1", 2, &events).unwrap();
        let p1 = edited.split("<part id=\"P1\">").nth(1).unwrap();
        let m2 = p1.split("<measure number=\"2\">").nth(1).unwrap().split("</measure>").next().unwrap();
        assert!(m2.contains("<step>F</step>"));
        assert!(m2.find("forward").unwrap() < m2.find("<note>").unwrap(), "{m2}");
        assert!(m2.find("backward").unwrap() > m2.find("<note>").unwrap(), "{m2}");
    }

    #[test]
    fn carries_natural_accidental_across_barline_and_system_break_ties() {
        let parts = vec![PartConfig {
            part_id: "P1".to_string(),
            label: "Alto".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        }];
        let mk = |rhythm: &str, pitch: &str, lift: &str, slur: &str| DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: lift.to_string(),
            position: "upper".to_string(),
            articulation: "_".to_string(),
            slur: slur.to_string(),
            attention: None,
        };
        // Reproduit September Alto M88 -> M89 en La majeur (3# : F#, C#, G#),
        // séparées par un saut de ligne (`systemBreak`) :
        // M88 : G♮4 (2.) liée à G4 (8) + G4 (8) avec slurStart vers M89.
        // M89 : G4 (2, sans bécarre imprimé -> homr prédit `#` d'armure!) liée à G4 (8),
        //       puis G♮4 (8) non liée + G4 (8) + G4 (8).
        let tokens = vec![
            mk("clef_G2", ".", ".", "."),
            mk("keySignature_3", ".", ".", "."),
            mk("timeSignature/4", ".", ".", "."),
            mk("note_2.", "G4", "N", "slurStart"),
            mk("note_8", "G4", "_", "slurStop"),
            mk("note_8", "G4", "_", "slurStart"),
            mk("barline", ".", ".", "."),
            mk("systemBreak", ".", ".", "."),
            mk("note_2", "G4", "#", "slurStart_slurStop"),
            mk("note_8", "G4", "#", "slurStop"),
            mk("note_8", "G4", "N", "_"),
            mk("note_8", "G4", "_", "_"),
            mk("note_8", "G4", "_", "_"),
            mk("barline", ".", ".", "."),
        ];

        let (xml, _) = build_musicxml_from_homr_parts("SeptemberTieTest", &parts, &[tokens], 120);
        // Saut de ligne conservé dans le MusicXML
        assert!(xml.contains("<print new-system=\"yes\"/>"), "xml={xml}");
        // AUCUN Sol dièse ne doit subsister : M89 notes 1 & 2 héritent du Sol bécarre de M88 !
        assert!(
            !xml.contains("<step>G</step><alter>1</alter>"),
            "Le bécarre doit se prolonger par-dessus la barre et le saut de ligne : {xml}"
        );
        // La 1re note de M89 porte un bécarre de précaution sur le saut de ligne
        assert!(
            xml.contains("<accidental cautionary=\"yes\">natural</accidental>"),
            "Un bécarre de précaution doit apparaître après saut de ligne : {xml}"
        );
        // Et la 3e note de M89 (non liée) doit conserver son `<accidental>natural</accidental>` standard !
        assert_eq!(
            xml.matches("<accidental>natural</accidental>").count(),
            2,
            "M88 note 1 et M89 note 3 (non liée) doivent porter <accidental>natural</accidental> : {xml}"
        );
    }

    #[test]
    fn replace_measure_syncs_cross_barline_tie_and_propagates_natural_into_next_measure() {
        // Reproduit l'édition de M88 Alto (ajout de `tie_start` sur la dernière note G♮4)
        // alors que M89 commençait par G#4 lié à G#4 puis G♮4 non liée.
        let xml = r#"<score-partwise version="3.1">
  <part id="P2">
    <measure number="1">
      <attributes><divisions>48</divisions><key><fifths>3</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>144</duration><tie type="start"/><voice>1</voice><type>half</type><dot/><accidental>natural</accidental><notations><tied type="start"/></notations></note>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>24</duration><tie type="stop"/><voice>1</voice><type>eighth</type><notations><tied type="stop"/></notations></note>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>24</duration><voice>1</voice><type>eighth</type></note>
    </measure>
    <measure number="2">
      <print new-system="yes"/>
      <note><pitch><step>G</step><alter>1</alter><octave>4</octave></pitch><duration>96</duration><tie type="start"/><voice>1</voice><type>half</type><notations><tied type="start"/></notations></note>
      <note><pitch><step>G</step><alter>1</alter><octave>4</octave></pitch><duration>24</duration><tie type="stop"/><voice>1</voice><type>eighth</type><notations><tied type="stop"/></notations></note>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>24</duration><voice>1</voice><type>eighth</type><accidental>natural</accidental></note>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>24</duration><voice>1</voice><type>eighth</type></note>
      <note><pitch><step>G</step><octave>4</octave></pitch><duration>24</duration><voice>1</voice><type>eighth</type></note>
    </measure>
  </part>
</score-partwise>"#;

        let mut m1 = extract_editable_measure_from_musicxml(xml, "P2", 1).expect("extract M1");
        // L'utilisateur coche `⌒` (tie_start) sur la dernière note de M1 (G♮4).
        m1.events[2].tie_start = true;

        let updated = replace_measure_in_musicxml(xml, "P2", 1, &m1.events).expect("replace M1");
        let m2 = extract_editable_measure_from_musicxml(&updated, "P2", 2).expect("extract M2");

        // M2 doit préserver `<print new-system="yes"/>`, synchroniser `tie_stop` sur sa 1re note
        // ET propager `alter = 0` (G♮4) sur ses deux notes liées !
        assert!(updated.contains("<print new-system=\"yes\"/>"), "updated={updated}");
        assert!(m2.events[0].tie_stop, "M2 note 1 doit recevoir tie_stop");
        assert_eq!(m2.events[0].alter, 0, "M2 note 1 doit hériter de G♮4");
        assert_eq!(m2.events[1].alter, 0, "M2 note 2 liée doit aussi hériter de G♮4");
        assert!(
            updated.contains("<accidental cautionary=\"yes\">natural</accidental>"),
            "M2 sur saut de ligne doit recevoir le bécarre de précaution : {updated}"
        );
        assert!(
            !updated.contains("<alter>1</alter>"),
            "Plus aucun G#4 ne doit rester dans M2 : {updated}"
        );
    }

    #[test]
    fn extracts_tempo_from_sound_and_dotted_metronome() {
        let xml_sound = r#"<score-partwise><part id="P1"><measure number="1"><direction><sound tempo="124"/></direction></measure></part></score-partwise>"#;
        assert_eq!(extract_tempo_from_musicxml(xml_sound), Some(124.0));

        let xml_dotted = r#"<score-partwise><part id="P1"><measure number="1"><direction><direction-type><metronome><beat-unit>quarter</beat-unit><beat-unit-dot/><per-minute>66</per-minute></metronome></direction-type></direction></measure></part></score-partwise>"#;
        assert_eq!(extract_tempo_from_musicxml(xml_dotted), Some(99.0));

        let xml_half = r#"<score-partwise><part id="P1"><measure number="1"><direction><direction-type><metronome><beat-unit>half</beat-unit><per-minute>64</per-minute></metronome></direction-type></direction></measure></part></score-partwise>"#;
        assert_eq!(extract_tempo_from_musicxml(xml_half), Some(128.0));
    }

    #[test]
    fn infers_three_four_despite_two_beat_anacrusis_and_preserves_pickup() {
        let mk = |rhythm: &str, pitch: &str, lift: &str| DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: lift.to_string(),
            position: ".".to_string(),
            articulation: ".".to_string(),
            slur: ".".to_string(),
            attention: None,
        };
        // Reproduit l'ouverture de *In This Heart* : 2# + 3/4 avec anacrouse de 2 noires (D4, E4),
        // suivie de mesures complètes à 3 temps (F#4 blanche pointée, D4 blanche pointée).
        let sop = vec![
            mk("clef_G2", "_", "_"),
            mk("keySignature_2", ".", "."),
            mk("timeSignature/4", ".", "."),
            mk("note_4", "D4", "_"),
            mk("note_4", "E4", "_"),
            mk("barline", ".", "."),
            mk("note_2.", "F4", "#"),
            mk("barline", ".", "."),
            mk("note_2.", "D4", "_"),
            mk("barline", ".", "."),
        ];
        // Voix tacet sur ces mesures (ne doit pas voter 4/4 ni écraser le 3/4 de Soprano).
        let bass = vec![
            mk("clef_F4", "_", "_"),
            mk("keySignature_2", ".", "."),
            mk("rest_1", ".", "."),
            mk("barline", ".", "."),
            mk("rest_1", ".", "."),
            mk("barline", ".", "."),
            mk("rest_1", ".", "."),
            mk("barline", ".", "."),
        ];
        let parts = vec![
            PartConfig {
                part_id: "P1".to_string(),
                label: "Soprano".to_string(),
                midi_channel: 0,
                gm_program: 0,
                octave_offset: 0,
                mix_mode: crate::models::MixMode::Normal,
                volume: 1.0,
            },
            PartConfig {
                part_id: "P2".to_string(),
                label: "Basse".to_string(),
                midi_channel: 1,
                gm_program: 0,
                octave_offset: 0,
                mix_mode: crate::models::MixMode::Normal,
                volume: 1.0,
            },
        ];

        let (xml, _) = build_musicxml_from_homr_parts("In This Heart", &parts, &[sop, bass], 90);
        assert!(
            xml.contains("<beats>3</beats><beat-type>4</beat-type>"),
            "La signature doit être 3/4 malgré l'anacrouse de 2 temps : {xml}"
        );
        assert!(
            xml.contains("<duration>144</duration><voice>1</voice><type>half</type><dot/>"),
            "Les blanches pointées (144 ticks) des mesures 2-3 doivent être préservées : {xml}"
        );
    }
}

#[cfg(test)]
mod slur_edit_tests {
    use super::*;

    #[test]
    fn edited_measure_beams_eighths_and_sixteenths_by_beat() {
        let n = |step: &str, dur: u32, ty: &str| {
            format!("<note><pitch><step>{step}</step><octave>4</octave></pitch><duration>{dur}</duration><voice>1</voice><type>{ty}</type></note>")
        };
        let body = [
            n("C", 2, "eighth"),
            n("D", 2, "eighth"),
            n("E", 1, "16th"),
            n("F", 1, "16th"),
            n("G", 1, "16th"),
            n("A", 1, "16th"),
            "<note><rest/><duration>2</duration><voice>1</voice><type>eighth</type></note>".to_string(),
            n("B", 2, "eighth"),
            n("C", 4, "quarter"),
        ]
        .concat();
        let xml = format!(
            r#"<?xml version="1.0"?><score-partwise version="3.1"><part-list><score-part id="P1"><part-name>S</part-name></score-part></part-list><part id="P1">
<measure number="1"><attributes><divisions>4</divisions><key><fifths>0</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>{body}</measure>
</part></score-partwise>"#
        );
        let mut m = extract_editable_measure_from_musicxml(&xml, "P1", 1).unwrap();
        m.events[0].octave = 5; // une modification quelconque
        let out = replace_measure_in_musicxml(&xml, "P1", 1, &m.events).unwrap();
        let beams: Vec<&str> = out
            .split("<note>")
            .skip(1)
            .map(|n| {
                ["begin", "continue", "end"]
                    .into_iter()
                    .find(|b| n.contains(&format!(">{b}</beam>")))
                    .unwrap_or("-")
            })
            .collect();
        assert_eq!(beams, ["begin", "end", "begin", "continue", "continue", "end", "-", "-", "-"]);
    }

    const TWO_WHOLES: &str = r#"<?xml version="1.0"?><score-partwise version="3.1"><part-list><score-part id="P1"><part-name>B</part-name></score-part></part-list><part id="P1">
<measure number="1"><attributes><divisions>1</divisions><key><fifths>0</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>F</sign><line>4</line></clef></attributes>
<note><pitch><step>C</step><octave>3</octave></pitch><duration>4</duration><voice>1</voice><type>whole</type></note></measure>
<measure number="2"><note><pitch><step>B</step><alter>-1</alter><octave>2</octave></pitch><duration>4</duration><voice>1</voice><type>whole</type><notations><slur number="1" type="stop"/></notations></note></measure>
<measure number="3"><note><pitch><step>A</step><octave>2</octave></pitch><duration>4</duration><voice>1</voice><type>whole</type></note></measure>
</part></score-partwise>"#;

    #[test]
    fn link_tool_writes_both_ends_without_touching_neighbours() {
        // Liaison de phrasé de la mesure 1 à la mesure 3 : la mesure 2 reste intacte.
        let mut m1 = extract_editable_measure_from_musicxml(TWO_WHOLES, "P1", 1).unwrap();
        m1.events[0].slur_start = true;
        let out = replace_measure_in_musicxml_with_options(TWO_WHOLES, "P1", 1, &m1.events, None, false).unwrap();
        let before_m2 = extract_editable_measure_from_musicxml(TWO_WHOLES, "P1", 2).unwrap();
        let after_m2 = extract_editable_measure_from_musicxml(&out, "P1", 2).unwrap();
        assert_eq!(before_m2.events[0].slur_stop, after_m2.events[0].slur_stop);
        let mut m3 = extract_editable_measure_from_musicxml(&out, "P1", 3).unwrap();
        m3.events[0].slur_stop = true;
        let out = replace_measure_in_musicxml_with_options(&out, "P1", 3, &m3.events, None, false).unwrap();
        assert!(extract_editable_measure_from_musicxml(&out, "P1", 1).unwrap().events[0].slur_start);
        assert!(extract_editable_measure_from_musicxml(&out, "P1", 3).unwrap().events[0].slur_stop);
    }

    #[test]
    fn tie_inside_a_measure_is_kept_when_both_ends_are_set() {
        let mut m1 = extract_editable_measure_from_musicxml(TWO_WHOLES, "P1", 1).unwrap();
        let mut a = m1.events[0].clone();
        a.note_type = "half".to_string();
        a.duration_ticks = 96;
        a.slur_start = false;
        let mut b = a.clone();
        a.tie_start = true;
        b.tie_stop = true;
        m1.events = vec![a, b];
        let out = replace_measure_in_musicxml_with_options(TWO_WHOLES, "P1", 1, &m1.events, None, false).unwrap();
        let back = extract_editable_measure_from_musicxml(&out, "P1", 1).unwrap();
        assert!(back.events[0].tie_start, "départ de liaison perdu");
        assert!(back.events[1].tie_stop, "arrivée de liaison perdue");
    }

    #[test]
    fn phrase_slur_across_barline_is_added_kept_and_removed() {
        // L'arrivée de liaison existante (attributs dans l'ordre inverse) est bien lue.
        let m2 = extract_editable_measure_from_musicxml(TWO_WHOLES, "P1", 2).unwrap();
        assert!(m2.events[0].slur_stop);

        // Liaison do -> si bémol ajoutée en mesure 1 : l'arrivée en mesure 2 est conservée.
        let mut m1 = extract_editable_measure_from_musicxml(TWO_WHOLES, "P1", 1).unwrap();
        m1.events[0].slur_start = true;
        let out = replace_measure_in_musicxml(TWO_WHOLES, "P1", 1, &m1.events).unwrap();
        assert_eq!(out.matches("<slur type=\"start\" number=\"1\"/>").count(), 1);
        let m2 = extract_editable_measure_from_musicxml(&out, "P1", 2).unwrap();
        assert!(m2.events[0].slur_stop);
        assert!(!m2.events[0].tie_stop);

        // Éditer la mesure 2 sans toucher aux liaisons ne les efface plus.
        let mut m2e = m2.events.clone();
        m2e[0].octave = 2;
        let out2 = replace_measure_in_musicxml(&out, "P1", 2, &m2e).unwrap();
        assert!(extract_editable_measure_from_musicxml(&out2, "P1", 2).unwrap().events[0].slur_stop);
        assert!(extract_editable_measure_from_musicxml(&out2, "P1", 1).unwrap().events[0].slur_start);

        // Nouvelle liaison sortante en mesure 2 : la mesure 3 reçoit l'arrivée.
        m2e[0].slur_start = true;
        let out3 = replace_measure_in_musicxml(&out2, "P1", 2, &m2e).unwrap();
        assert!(extract_editable_measure_from_musicxml(&out3, "P1", 3).unwrap().events[0].slur_stop);

        // Retrait de la liaison en mesure 1 : l'arrivée en mesure 2 disparaît aussi.
        let mut m1b = extract_editable_measure_from_musicxml(&out3, "P1", 1).unwrap();
        m1b.events[0].slur_start = false;
        let out4 = replace_measure_in_musicxml(&out3, "P1", 1, &m1b.events).unwrap();
        let m2b = extract_editable_measure_from_musicxml(&out4, "P1", 2).unwrap();
        assert!(!m2b.events[0].slur_stop);
        assert!(m2b.events[0].slur_start);
    }
}
