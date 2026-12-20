//! Évaluateur quantitatif OMR : compare un MusicXML reconstruit par le pipeline OMR contre
//! une partition MusicXML de référence (« vérité terrain ») mesure par mesure et voix par voix.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalClef {
    pub sign: String,
    pub line: u8,
    pub octave_change: i8,
}

impl Default for EvalClef {
    fn default() -> Self {
        Self {
            sign: "G".to_string(),
            line: 2,
            octave_change: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalEvent {
    pub is_rest: bool,
    pub is_chord: bool,
    pub step: char,
    pub alter: i8,
    pub octave: i8,
    /// Durée normalisée en ticks (48 ticks = 1 noire).
    pub ticks: u32,
    pub tie_start: bool,
    pub tie_stop: bool,
}

impl EvalEvent {
    pub fn pitch_label(&self) -> String {
        if self.is_rest {
            return format!("R({})", self.ticks);
        }
        let alt = match self.alter {
            2 => "##",
            1 => "#",
            -1 => "b",
            -2 => "bb",
            _ => "",
        };
        format!("{}{}{}:{}", self.step, alt, self.octave, self.ticks)
    }

    pub fn pitch_matches_exact(&self, other: &EvalEvent) -> bool {
        !self.is_rest
            && !other.is_rest
            && self.step == other.step
            && self.alter == other.alter
            && self.octave == other.octave
    }

    pub fn pitch_matches_diatonic(&self, other: &EvalEvent) -> bool {
        !self.is_rest && !other.is_rest && self.step == other.step && self.octave == other.octave
    }
}

#[derive(Debug, Clone)]
pub struct EvalMeasure {
    pub number: usize,
    pub clef: EvalClef,
    pub key_fifths: i8,
    pub time_sig: (u8, u8),
    pub events: Vec<EvalEvent>,
}

#[derive(Debug, Clone)]
pub struct EvalPart {
    pub id: String,
    pub measures: Vec<EvalMeasure>,
}

#[derive(Debug, Clone)]
pub struct EvalScore {
    pub parts: Vec<EvalPart>,
}

#[derive(Debug, Clone)]
pub struct MeasureErrorDetail {
    pub part_idx: usize,
    pub measure_num: usize,
    pub category: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone)]
pub struct OmrEvalReport {
    pub label: String,
    pub expected_voices: usize,
    pub actual_voices: usize,
    pub expected_measures_total: usize,
    pub actual_measures_total: usize,
    pub clef_acc_pct: f64,
    pub key_acc_pct: f64,
    pub time_acc_pct: f64,
    pub expected_notes: usize,
    pub actual_notes: usize,
    pub note_f1_pct: f64,
    pub pitch_exact_pct: f64,
    pub pitch_diatonic_pct: f64,
    pub accidental_acc_pct: f64,
    pub rhythm_exact_pct: f64,
    pub tie_f1_pct: f64,
    pub composite_score: f64,
    pub errors: Vec<MeasureErrorDetail>,
}

impl fmt::Display for OmrEvalReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "=== OMR Benchmark Report [{}] — Score global : {:.2} / 100 ===",
            self.label, self.composite_score
        )?;
        writeln!(
            f,
            "  Voix        : {} / {} attendues | Mesures totales : {} / {}",
            self.actual_voices,
            self.expected_voices,
            self.actual_measures_total,
            self.expected_measures_total
        )?;
        writeln!(
            f,
            "  Attributs   : Clefs {:.1}% | Armures {:.1}% | Chiffrages {:.1}%",
            self.clef_acc_pct, self.key_acc_pct, self.time_acc_pct
        )?;
        writeln!(
            f,
            "  Notes       : {} reconnues / {} attendues (Note F1 {:.1}%)",
            self.actual_notes, self.expected_notes, self.note_f1_pct
        )?;
        writeln!(
            f,
            "  Hauteurs    : Exactes {:.1}% | Diatoniques {:.1}% | Altérations {:.1}%",
            self.pitch_exact_pct, self.pitch_diatonic_pct, self.accidental_acc_pct
        )?;
        writeln!(
            f,
            "  Rythmes/Lia.: Durées exactes {:.1}% | Liaisons (ties) F1 {:.1}%",
            self.rhythm_exact_pct, self.tie_f1_pct
        )?;
        Ok(())
    }
}

fn extract_tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

fn find_all_blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find(&open_prefix) {
        let start = pos + rel;
        let after_prefix = start + open_prefix.len();
        // Vérifie que le caractère après `<tag` est bien `>` ou un espace (évite `<note>` vs `<notations>`).
        let next_ch = xml.as_bytes().get(after_prefix).copied();
        if !matches!(next_ch, Some(b'>') | Some(b' ') | Some(b'\n') | Some(b'\t')) {
            pos = after_prefix;
            continue;
        }
        if let Some(end_rel) = xml[after_prefix..].find(&close_tag) {
            let end = after_prefix + end_rel + close_tag.len();
            out.push(&xml[start..end]);
            pos = end;
        } else {
            break;
        }
    }
    out
}

pub fn parse_musicxml_for_eval(xml: &str) -> EvalScore {
    let mut parts = Vec::new();
    for (p_idx, part_xml) in find_all_blocks(xml, "part").into_iter().enumerate() {
        let id = part_xml
            .split("id=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("P{}", p_idx + 1));

        let mut divisions: u32 = 48;
        let mut cur_clef = EvalClef::default();
        let mut cur_key: i8 = 0;
        let mut cur_time: (u8, u8) = (4, 4);
        let mut measures = Vec::new();

        for (m_idx, m_xml) in find_all_blocks(part_xml, "measure").into_iter().enumerate() {
            for attr_xml in find_all_blocks(m_xml, "attributes") {
                if let Some(d_str) = extract_tag_text(attr_xml, "divisions") {
                    if let Ok(d) = d_str.parse::<u32>() {
                        if d > 0 {
                            divisions = d;
                        }
                    }
                }
                if let Some(k_block) = find_all_blocks(attr_xml, "key").into_iter().next() {
                    if let Some(f_str) = extract_tag_text(k_block, "fifths") {
                        if let Ok(f) = f_str.parse::<i8>() {
                            cur_key = f;
                        }
                    }
                }
                if let Some(t_block) = find_all_blocks(attr_xml, "time").into_iter().next() {
                    let beats = extract_tag_text(t_block, "beats")
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(cur_time.0);
                    let beat_type = extract_tag_text(t_block, "beat-type")
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(cur_time.1);
                    cur_time = (beats, beat_type);
                }
                if let Some(c_block) = find_all_blocks(attr_xml, "clef").into_iter().next() {
                    let sign = extract_tag_text(c_block, "sign")
                        .unwrap_or("G")
                        .to_string();
                    let line = extract_tag_text(c_block, "line")
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(if sign == "F" { 4 } else { 2 });
                    let octave_change = extract_tag_text(c_block, "clef-octave-change")
                        .and_then(|s| s.parse::<i8>().ok())
                        .unwrap_or(0);
                    cur_clef = EvalClef {
                        sign,
                        line,
                        octave_change,
                    };
                }
            }

            let mut events = Vec::new();
            for n_xml in find_all_blocks(m_xml, "note") {
                if n_xml.contains("<grace") {
                    continue;
                }
                let is_rest = n_xml.contains("<rest");
                let is_chord = n_xml.contains("<chord");
                let raw_dur = extract_tag_text(n_xml, "duration")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(divisions);
                let ticks = ((raw_dur as u64 * 48 + (divisions as u64 / 2))
                    / (divisions.max(1) as u64)) as u32;

                let (step, alter, octave) = if is_rest {
                    ('R', 0, 0)
                } else {
                    let step = extract_tag_text(n_xml, "step")
                        .and_then(|s| s.chars().next())
                        .unwrap_or('C');
                    let alter = extract_tag_text(n_xml, "alter")
                        .and_then(|s| s.parse::<i8>().ok())
                        .unwrap_or(0);
                    let octave = extract_tag_text(n_xml, "octave")
                        .and_then(|s| s.parse::<i8>().ok())
                        .unwrap_or(4);
                    (step, alter, octave)
                };

                let tie_start = n_xml.contains("<tie type=\"start\"")
                    || n_xml.contains("<tied type=\"start\"");
                let tie_stop =
                    n_xml.contains("<tie type=\"stop\"") || n_xml.contains("<tied type=\"stop\"");

                events.push(EvalEvent {
                    is_rest,
                    is_chord,
                    step,
                    alter,
                    octave,
                    ticks,
                    tie_start,
                    tie_stop,
                });
            }

            measures.push(EvalMeasure {
                number: m_idx + 1,
                clef: cur_clef.clone(),
                key_fifths: cur_key,
                time_sig: cur_time,
                events,
            });
        }

        parts.push(EvalPart { id, measures });
    }
    EvalScore { parts }
}

/// Alignement optimal (programmation dynamique type Needleman-Wunsch) entre la séquence de notes
/// attendues et reconnues d'une mesure afin qu'une note insérée/omise ne décale pas le reste.
fn align_measure_notes(expected: &[&EvalEvent], actual: &[&EvalEvent]) -> Vec<(usize, usize)> {
    let n = expected.len();
    let m = actual.len();
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let mut dp = vec![vec![0i32; m + 1]; n + 1];
    for i in 1..=n {
        for j in 1..=m {
            let e = expected[i - 1];
            let a = actual[j - 1];
            let match_score = if e.pitch_matches_exact(a) && e.ticks == a.ticks {
                12
            } else if e.pitch_matches_exact(a) {
                8
            } else if e.pitch_matches_diatonic(a) && e.ticks == a.ticks {
                7
            } else if e.pitch_matches_diatonic(a) {
                5
            } else if e.ticks == a.ticks {
                3
            } else {
                1
            };
            dp[i][j] = (dp[i - 1][j - 1] + match_score)
                .max(dp[i - 1][j])
                .max(dp[i][j - 1]);
        }
    }

    let mut pairs = Vec::new();
    let mut i = n;
    let mut j = m;
    while i > 0 && j > 0 {
        let e = expected[i - 1];
        let a = actual[j - 1];
        let match_score = if e.pitch_matches_exact(a) && e.ticks == a.ticks {
            12
        } else if e.pitch_matches_exact(a) {
            8
        } else if e.pitch_matches_diatonic(a) && e.ticks == a.ticks {
            7
        } else if e.pitch_matches_diatonic(a) {
            5
        } else if e.ticks == a.ticks {
            3
        } else {
            1
        };
        if dp[i][j] == dp[i - 1][j - 1] + match_score {
            pairs.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    pairs.reverse();
    pairs
}

pub fn evaluate_musicxml_against_reference(
    label: &str,
    expected_xml: &str,
    actual_xml: &str,
) -> OmrEvalReport {
    let exp = parse_musicxml_for_eval(expected_xml);
    let act = parse_musicxml_for_eval(actual_xml);

    let expected_voices = exp.parts.len();
    let actual_voices = act.parts.len();
    let expected_measures_total: usize = exp.parts.iter().map(|p| p.measures.len()).sum();
    let actual_measures_total: usize = act.parts.iter().map(|p| p.measures.len()).sum();

    let mut clef_ok = 0usize;
    let mut key_ok = 0usize;
    let mut time_ok = 0usize;
    let mut cells_total = 0usize;

    let mut exp_notes_total = 0usize;
    let mut act_notes_total = 0usize;
    let mut aligned_notes_total = 0usize;
    let mut pitch_exact_ok = 0usize;
    let mut pitch_diatonic_ok = 0usize;
    let mut accidental_ok = 0usize;
    let mut rhythm_ok = 0usize;

    let mut exp_ties_total = 0usize;
    let mut act_ties_total = 0usize;
    let mut tie_matches = 0usize;

    let mut errors = Vec::new();

    for (p_idx, exp_part) in exp.parts.iter().enumerate() {
        let act_part = act.parts.get(p_idx);
        for (m_idx, exp_m) in exp_part.measures.iter().enumerate() {
            cells_total += 1;
            let exp_notes: Vec<&EvalEvent> = exp_m.events.iter().filter(|e| !e.is_rest).collect();
            exp_notes_total += exp_notes.len();
            for &en in &exp_notes {
                if en.tie_start {
                    exp_ties_total += 1;
                }
            }

            let Some(act_m) = act_part.and_then(|p| p.measures.get(m_idx)) else {
                errors.push(MeasureErrorDetail {
                    part_idx: p_idx + 1,
                    measure_num: exp_m.number,
                    category: "missing_measure".to_string(),
                    expected: format!("{} notes", exp_notes.len()),
                    actual: "(mesure absente)".to_string(),
                });
                continue;
            };

            if act_m.clef == exp_m.clef {
                clef_ok += 1;
            } else {
                errors.push(MeasureErrorDetail {
                    part_idx: p_idx + 1,
                    measure_num: exp_m.number,
                    category: "clef".to_string(),
                    expected: format!(
                        "{}{}({})",
                        exp_m.clef.sign, exp_m.clef.line, exp_m.clef.octave_change
                    ),
                    actual: format!(
                        "{}{}({})",
                        act_m.clef.sign, act_m.clef.line, act_m.clef.octave_change
                    ),
                });
            }

            if act_m.key_fifths == exp_m.key_fifths {
                key_ok += 1;
            } else {
                errors.push(MeasureErrorDetail {
                    part_idx: p_idx + 1,
                    measure_num: exp_m.number,
                    category: "key".to_string(),
                    expected: format!("fifths={}", exp_m.key_fifths),
                    actual: format!("fifths={}", act_m.key_fifths),
                });
            }

            if act_m.time_sig == exp_m.time_sig {
                time_ok += 1;
            } else {
                errors.push(MeasureErrorDetail {
                    part_idx: p_idx + 1,
                    measure_num: exp_m.number,
                    category: "time".to_string(),
                    expected: format!("{}/{}", exp_m.time_sig.0, exp_m.time_sig.1),
                    actual: format!("{}/{}", act_m.time_sig.0, act_m.time_sig.1),
                });
            }

            let act_notes: Vec<&EvalEvent> = act_m.events.iter().filter(|e| !e.is_rest).collect();
            act_notes_total += act_notes.len();
            for &an in &act_notes {
                if an.tie_start {
                    act_ties_total += 1;
                }
            }

            let pairs = align_measure_notes(&exp_notes, &act_notes);
            aligned_notes_total += pairs.len();

            let mut measure_has_note_err = exp_notes.len() != act_notes.len();
            for &(ei, ai) in &pairs {
                let en = exp_notes[ei];
                let an = act_notes[ai];
                if en.pitch_matches_exact(an) {
                    pitch_exact_ok += 1;
                } else {
                    measure_has_note_err = true;
                }
                if en.pitch_matches_diatonic(an) {
                    pitch_diatonic_ok += 1;
                    if en.alter == an.alter {
                        accidental_ok += 1;
                    }
                }
                if en.ticks == an.ticks {
                    rhythm_ok += 1;
                } else {
                    measure_has_note_err = true;
                }
                if en.tie_start && an.tie_start {
                    tie_matches += 1;
                }
            }

            if measure_has_note_err {
                let exp_str: Vec<String> = exp_notes.iter().map(|e| e.pitch_label()).collect();
                let act_str: Vec<String> = act_notes.iter().map(|e| e.pitch_label()).collect();
                errors.push(MeasureErrorDetail {
                    part_idx: p_idx + 1,
                    measure_num: exp_m.number,
                    category: "notes".to_string(),
                    expected: exp_str.join(" "),
                    actual: act_str.join(" "),
                });
            }
        }
    }

    let pct = |num: usize, den: usize| -> f64 {
        if den == 0 {
            100.0
        } else {
            (num as f64) * 100.0 / (den as f64)
        }
    };
    let f1 = |tp: usize, p_cnt: usize, r_cnt: usize| -> f64 {
        if p_cnt + r_cnt == 0 {
            100.0
        } else {
            (2.0 * tp as f64) * 100.0 / ((p_cnt + r_cnt) as f64)
        }
    };

    let clef_acc_pct = pct(clef_ok, cells_total);
    let key_acc_pct = pct(key_ok, cells_total);
    let time_acc_pct = pct(time_ok, cells_total);
    let note_f1_pct = f1(aligned_notes_total, act_notes_total, exp_notes_total);
    let pitch_exact_pct = pct(pitch_exact_ok, exp_notes_total);
    let pitch_diatonic_pct = pct(pitch_diatonic_ok, exp_notes_total);
    let accidental_acc_pct = pct(accidental_ok, pitch_diatonic_ok);
    let rhythm_exact_pct = pct(rhythm_ok, exp_notes_total);
    let tie_f1_pct = f1(tie_matches, act_ties_total, exp_ties_total);

    let attr_score = (clef_acc_pct + key_acc_pct + time_acc_pct) / 3.0;
    let composite_score =
        attr_score * 0.15 + pitch_exact_pct * 0.45 + rhythm_exact_pct * 0.30 + tie_f1_pct * 0.10;

    OmrEvalReport {
        label: label.to_string(),
        expected_voices,
        actual_voices,
        expected_measures_total,
        actual_measures_total,
        clef_acc_pct,
        key_acc_pct,
        time_acc_pct,
        expected_notes: exp_notes_total,
        actual_notes: act_notes_total,
        note_f1_pct,
        pitch_exact_pct,
        pitch_diatonic_pct,
        accidental_acc_pct,
        rhythm_exact_pct,
        tie_f1_pct,
        composite_score,
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use crate::omr::{
        rasterize_and_analyze_pdf_bytes_configured, LocalOnnxOmrBackend, OmrBackend,
    };
    use crate::models::{MixMode, PartConfig};
    use crate::audio::AudioEngine;

    #[test]
    fn identical_musicxml_scores_100_percent() {
        let sample = r#"<score-partwise><part id="P1">
          <measure number="1">
            <attributes><divisions>48</divisions><key><fifths>3</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>
            <note><pitch><step>C</step><alter>1</alter><octave>5</octave></pitch><duration>96</duration><tie type="start"/><type>half</type></note>
            <note><pitch><step>C</step><alter>1</alter><octave>5</octave></pitch><duration>96</duration><tie type="stop"/><type>half</type></note>
          </measure>
        </part></score-partwise>"#;

        let report = evaluate_musicxml_against_reference("self", sample, sample);
        assert!((report.composite_score - 100.0).abs() < 1e-6);
        assert!(report.errors.is_empty());
    }

    #[test]
    #[ignore]
    fn benchmark_choral_stress_suite_clean_and_scanned() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let ref_xml_path = root.join("benchmarks/choral_stress_test.musicxml");
        let clean_pdf_path = root.join("benchmarks/choral_stress_test_clean.pdf");
        let scanned_pdf_path = root.join("benchmarks/choral_stress_test_scanned.pdf");
        let models_dir = PathBuf::from(
            "/Users/regis.facchinetti/Library/Application Support/fr.choralreader.app/models/homr",
        );

        let ref_xml = fs::read_to_string(&ref_xml_path).expect("read reference musicxml");

        for (label, pdf_path) in [
            ("CLEAN_VECTOR_300DPI", clean_pdf_path),
            ("SCANNED_TILTED_300DPI", scanned_pdf_path),
        ] {
            let pdf_bytes = fs::read(&pdf_path).expect("read benchmark PDF");
            let t0 = Instant::now();
            let pages = rasterize_and_analyze_pdf_bytes_configured(&pdf_bytes, 300, 8, &mut |_| {})
                .expect("rasterize");
            for p in &pages {
                println!(
                    "  [{label}] Page {} ({}x{}): staves={}, systems={:?}",
                    p.page_number, p.width, p.height, p.staves.len(), p.systems
                );
            }
            let parts: Vec<PartConfig> = (0..4)
                .map(|idx| PartConfig {
                    part_id: format!("P{}", idx + 1),
                    label: format!("Voix {}", idx + 1),
                    midi_channel: AudioEngine::assign_midi_channel(idx),
                    gm_program: 0,
                    octave_offset: 0,
                    mix_mode: MixMode::Normal,
                    volume: 1.0,
                })
                .collect();

            let backend = LocalOnnxOmrBackend::with_threading(models_dir.clone(), 4, 1);
            let out = backend
                .recognize("Benchmark", &pages, &parts, &mut |_| {})
                .expect("recognize");
            let elapsed = t0.elapsed().as_secs_f64();

            let report = evaluate_musicxml_against_reference(label, &ref_xml, &out.musicxml);
            println!("{report}  Temps       : {elapsed:.2} s (pages={}, staves={})", pages.len(), pages.iter().map(|p| p.staves.len()).sum::<usize>());
            println!("  Détail des erreurs ({} entrées) :", report.errors.len());
            for err in report.errors.iter().take(40) {
                println!(
                    "    P{} M{:02} [{}]: attendu='{}' | obtenu='{}'",
                    err.part_idx, err.measure_num, err.category, err.expected, err.actual
                );
            }
            println!();
        }
    }
}
