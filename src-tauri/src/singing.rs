//! POC : chant synthétisé avec les paroles (moteur DiffSinger, modèles ONNX d'une voix OpenUtau).
//!
//! Chaîne : partie MusicXML (notes + paroles) → sons prononcés (règles du français) → durées des
//! sons (modèle `dur`) → courbe de hauteur (modèle `pitch`) → souffle / tension (modèle `variance`)
//! → spectre (modèle `acoustic`) → onde sonore (vocodeur). Le rendu se fait phrase par phrase
//! (une phrase = notes entre deux silences).

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::Tensor;

pub const SAMPLE_RATE: u32 = 44_100;
const HOP: usize = 512;

fn fps() -> f64 {
    SAMPLE_RATE as f64 / HOP as f64
}

// ---------------------------------------------------------------------------------------------
// Partie MusicXML → notes chantées
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct SungNote {
    /// `None` = silence.
    pub midi: Option<f32>,
    pub start_sec: f64,
    pub dur_sec: f64,
    /// Syllabe portée par la note (`None` = note liée / mélisme de la syllabe précédente).
    pub lyric: Option<(String, String)>,
    /// Arrivée d'une liaison de prolongation : la note prolonge la précédente (aucune attaque).
    pub tied: bool,
}

fn tag_text<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let i = s.find(&open)? + open.len();
    let j = s[i..].find(&format!("</{tag}>"))? + i;
    Some(&s[i..j])
}

pub fn blocks<'a>(s: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut pos = 0;
    while let Some(i) = s[pos..].find(&open) {
        let start = pos + i;
        let after = &s[start + open.len()..];
        // `<note>` mais pas `<notehead>` / `<notations>`.
        if !after.starts_with('>') && !after.starts_with(' ') && !after.starts_with('/') {
            pos = start + open.len();
            continue;
        }
        if after.starts_with("/>") || s[start..].find('>').map(|g| s[start..start + g].ends_with('/')).unwrap_or(false) {
            let end = start + s[start..].find('>').unwrap() + 1;
            out.push(&s[start..end]);
            pos = end;
            continue;
        }
        match s[start..].find(&close) {
            Some(j) => {
                let end = start + j + close.len();
                out.push(&s[start..end]);
                pos = end;
            }
            None => break,
        }
    }
    out
}

fn step_semitone(step: &str) -> Option<i32> {
    Some(match step {
        "C" => 0,
        "D" => 2,
        "E" => 4,
        "F" => 5,
        "G" => 7,
        "A" => 9,
        "B" => 11,
        _ => return None,
    })
}

/// Lit une partie (voix principale uniquement) des mesures `[0, max_measures)`.
pub fn extract_part_notes(xml: &str, part_id: &str, bpm: f64, max_measures: usize) -> Vec<SungNote> {
    let marker = format!("<part id=\"{part_id}\"");
    let Some(pstart) = xml.find(&marker) else { return Vec::new() };
    let pend = xml[pstart..].find("</part>").map(|j| pstart + j).unwrap_or(xml.len());
    let part = &xml[pstart..pend];

    let sec_per_quarter = 60.0 / bpm;
    let mut divisions = 1.0f64;
    let mut measure_start = 0.0f64; // en noires
    let mut main_voice: Option<String> = None;
    let mut notes: Vec<SungNote> = Vec::new();

    for (mi, measure) in blocks(part, "measure").into_iter().enumerate() {
        if mi >= max_measures {
            break;
        }
        if let Some(d) = tag_text(measure, "divisions").and_then(|d| d.trim().parse::<f64>().ok()) {
            divisions = d;
        }
        let mut cursor = 0.0f64; // en noires, relatif à la mesure
        let mut measure_len = 0.0f64;
        // Parcours séquentiel des éléments qui font avancer le temps.
        let mut pos = 0;
        loop {
            let next_note = measure[pos..].find("<note").map(|i| (pos + i, "note"));
            let next_back = measure[pos..].find("<backup").map(|i| (pos + i, "backup"));
            let next_fwd = measure[pos..].find("<forward").map(|i| (pos + i, "forward"));
            let Some((at, kind)) = [next_note, next_back, next_fwd].into_iter().flatten().min_by_key(|(i, _)| *i) else {
                break;
            };
            let close = format!("</{kind}>");
            let Some(j) = measure[at..].find(&close) else { break };
            let el = &measure[at..at + j + close.len()];
            pos = at + j + close.len();
            if kind == "note" && el.starts_with("<notehead") {
                continue;
            }
            let dur_q = tag_text(el, "duration").and_then(|d| d.trim().parse::<f64>().ok()).unwrap_or(0.0) / divisions;
            match kind {
                "backup" => cursor -= dur_q,
                "forward" => {
                    cursor += dur_q;
                    measure_len = measure_len.max(cursor);
                }
                _ => {
                    if el.contains("<grace") {
                        continue;
                    }
                    let voice = tag_text(el, "voice").unwrap_or("1").trim().to_string();
                    let is_chord = el.contains("<chord");
                    if is_chord {
                        continue;
                    }
                    let mv = main_voice.get_or_insert_with(|| voice.clone()).clone();
                    if voice != mv {
                        cursor += dur_q;
                        measure_len = measure_len.max(cursor);
                        continue;
                    }
                    let start_sec = (measure_start + cursor) * sec_per_quarter;
                    let dur_sec = dur_q * sec_per_quarter;
                    let midi = if el.contains("<rest") {
                        None
                    } else {
                        let step = tag_text(el, "step").and_then(step_semitone);
                        let octave = tag_text(el, "octave").and_then(|o| o.trim().parse::<i32>().ok());
                        let alter = tag_text(el, "alter").and_then(|a| a.trim().parse::<f32>().ok()).unwrap_or(0.0);
                        match (step, octave) {
                            (Some(s), Some(o)) => Some(((o + 1) * 12 + s) as f32 + alter),
                            _ => None,
                        }
                    };
                    let tie_stop = el.contains("<tie type=\"stop\"");
                    let lyric = if midi.is_some() && !tie_stop {
                        let lyrics = blocks(el, "lyric");
                        let chosen = lyrics
                            .iter()
                            .find(|l| l.contains("number=\"1\""))
                            .or_else(|| lyrics.first());
                        chosen.and_then(|l| {
                            let text = tag_text(l, "text")?.trim().to_string();
                            if text.is_empty() {
                                return None;
                            }
                            let syl = tag_text(l, "syllabic").unwrap_or("single").trim().to_string();
                            Some((xml_unescape(&text), syl))
                        })
                    } else {
                        None
                    };
                    notes.push(SungNote { midi, start_sec, dur_sec, lyric, tied: tie_stop && midi.is_some() });
                    cursor += dur_q;
                    measure_len = measure_len.max(cursor);
                }
            }
        }
        measure_start += measure_len;
    }
    notes
}

/// Note lue dans une portée, toutes voix confondues (accords compris), en noires.
#[derive(Debug, Clone)]
struct PartAtom {
    measure: usize,
    voice: String,
    start_q: f64,
    dur_q: f64,
    midi: Option<f32>,
    lyric: Option<(String, String)>,
    tie_stop: bool,
    chord: bool,
}

/// Lit toutes les notes d'une partie (toutes les voix et les notes d'accord). Renvoie aussi le
/// début et la longueur de chaque mesure (en noires).
fn part_atoms(xml: &str, part_id: &str, max_measures: usize) -> (Vec<PartAtom>, Vec<(f64, f64)>) {
    let marker = format!("<part id=\"{part_id}\"");
    let Some(pstart) = xml.find(&marker) else { return (Vec::new(), Vec::new()) };
    let pend = xml[pstart..].find("</part>").map(|j| pstart + j).unwrap_or(xml.len());
    let part = &xml[pstart..pend];
    let mut divisions = 1.0f64;
    let mut measure_start = 0.0f64;
    let mut atoms = Vec::new();
    let mut bounds = Vec::new();
    for (mi, measure) in blocks(part, "measure").into_iter().enumerate() {
        if mi >= max_measures {
            break;
        }
        if let Some(d) = tag_text(measure, "divisions").and_then(|d| d.trim().parse::<f64>().ok()) {
            divisions = d;
        }
        let mut cursor = 0.0f64;
        let mut measure_len = 0.0f64;
        let mut last_start = 0.0f64;
        let mut pos = 0;
        loop {
            let next_note = measure[pos..].find("<note").map(|i| (pos + i, "note"));
            let next_back = measure[pos..].find("<backup").map(|i| (pos + i, "backup"));
            let next_fwd = measure[pos..].find("<forward").map(|i| (pos + i, "forward"));
            let Some((at, kind)) = [next_note, next_back, next_fwd].into_iter().flatten().min_by_key(|(i, _)| *i) else {
                break;
            };
            let close = format!("</{kind}>");
            let Some(j) = measure[at..].find(&close) else { break };
            let el = &measure[at..at + j + close.len()];
            pos = at + j + close.len();
            if kind == "note" && el.starts_with("<notehead") {
                continue;
            }
            let dur_q = tag_text(el, "duration").and_then(|d| d.trim().parse::<f64>().ok()).unwrap_or(0.0) / divisions;
            match kind {
                "backup" => cursor -= dur_q,
                "forward" => {
                    cursor += dur_q;
                    measure_len = measure_len.max(cursor);
                }
                _ => {
                    if el.contains("<grace") {
                        continue;
                    }
                    let chord = el.contains("<chord");
                    let start = if chord { last_start } else { cursor };
                    let midi = if el.contains("<rest") {
                        None
                    } else {
                        let step = tag_text(el, "step").and_then(step_semitone);
                        let octave = tag_text(el, "octave").and_then(|o| o.trim().parse::<i32>().ok());
                        let alter = tag_text(el, "alter").and_then(|a| a.trim().parse::<f32>().ok()).unwrap_or(0.0);
                        match (step, octave) {
                            (Some(s), Some(o)) => Some(((o + 1) * 12 + s) as f32 + alter),
                            _ => None,
                        }
                    };
                    let tie_stop = el.contains("<tie type=\"stop\"");
                    let lyric = if midi.is_some() && !tie_stop {
                        let lyrics = blocks(el, "lyric");
                        let chosen = lyrics.iter().find(|l| l.contains("number=\"1\"")).or_else(|| lyrics.first());
                        chosen.and_then(|l| {
                            let text = tag_text(l, "text")?.trim().to_string();
                            if text.is_empty() {
                                return None;
                            }
                            let syl = tag_text(l, "syllabic").unwrap_or("single").trim().to_string();
                            Some((xml_unescape(&text), syl))
                        })
                    } else {
                        None
                    };
                    atoms.push(PartAtom {
                        measure: mi,
                        voice: tag_text(el, "voice").unwrap_or("1").trim().to_string(),
                        start_q: measure_start + start,
                        dur_q,
                        midi,
                        lyric,
                        tie_stop,
                        chord,
                    });
                    if !chord {
                        last_start = cursor;
                        cursor += dur_q;
                        measure_len = measure_len.max(cursor);
                    }
                }
            }
        }
        bounds.push((measure_start, measure_len));
        measure_start += measure_len;
    }
    (atoms, bounds)
}

/// Note d'une ligne en cours de construction (en noires).
#[derive(Debug, Clone)]
struct LineSeg {
    start_q: f64,
    dur_q: f64,
    top: f32,
    bottom: f32,
    lyric: Option<(String, String)>,
    tie_stop: bool,
}

/// Notes chantées d'une voix dans une mesure : une par attaque, accord réduit à sa note la plus
/// haute et la plus basse ; les silences ne sont pas gardés (ce sont les trous entre les notes).
fn voice_segments(atoms: &[&PartAtom]) -> Vec<LineSeg> {
    let mut segs: Vec<LineSeg> = Vec::new();
    for a in atoms {
        let Some(m) = a.midi else { continue };
        match segs.iter_mut().find(|s| (s.start_q - a.start_q).abs() < 1e-6) {
            Some(s) => {
                s.top = s.top.max(m);
                s.bottom = s.bottom.min(m);
                if s.lyric.is_none() {
                    s.lyric = a.lyric.clone();
                }
            }
            None => segs.push(LineSeg {
                start_q: a.start_q,
                dur_q: a.dur_q,
                top: m,
                bottom: m,
                lyric: a.lyric.clone(),
                tie_stop: a.tie_stop,
            }),
        }
    }
    segs.sort_by(|a, b| a.start_q.total_cmp(&b.start_q));
    segs
}

/// Une ligne : les notes de `primary`, et pendant ses silences celles de `secondary` qui y
/// commencent (coupées au retour de `primary`) : là où un seul chanteur a une note, l'autre la
/// chante aussi.
fn merge_line(primary: &[LineSeg], secondary: &[LineSeg], upper: bool, measure_end: f64) -> Vec<(LineSeg, f32)> {
    let pitch = |s: &LineSeg| if upper { s.top } else { s.bottom };
    let mut out: Vec<(LineSeg, f32)> = primary.iter().map(|s| (s.clone(), pitch(s))).collect();
    let covered = |t: f64| primary.iter().any(|p| t >= p.start_q - 1e-6 && t < p.start_q + p.dur_q - 1e-6);
    for s in secondary {
        if covered(s.start_q) {
            continue;
        }
        let next_primary = primary.iter().map(|p| p.start_q).filter(|&t| t > s.start_q + 1e-6).fold(measure_end, f64::min);
        let mut seg = s.clone();
        seg.dur_q = seg.dur_q.min(next_primary - s.start_q).max(0.0);
        if seg.dur_q > 1e-6 {
            out.push((seg, pitch(s)));
        }
    }
    out.sort_by(|a, b| a.0.start_q.total_cmp(&b.0.start_q));
    out
}

/// Lignes chantées d'une partie. Une seule ligne si la portée ne porte qu'une note à la fois ;
/// sinon (accords, deux voix) deux lignes : celle du haut et celle du bas. Là où la portée n'a
/// qu'une note, les deux lignes la chantent. Une note de la ligne du bas sans parole reprend
/// celle de la ligne du haut attaquée au même instant.
pub fn extract_part_lines(xml: &str, part_id: &str, bpm: f64, max_measures: usize) -> Vec<Vec<SungNote>> {
    let (atoms, bounds) = part_atoms(xml, part_id, max_measures);
    let Some(main_voice) = atoms.iter().find(|a| !a.chord).map(|a| a.voice.clone()) else {
        return vec![extract_part_notes(xml, part_id, bpm, max_measures)];
    };
    let second_voice = atoms.iter().find(|a| a.voice != main_voice && a.midi.is_some()).map(|a| a.voice.clone());
    let doubled = atoms.iter().any(|a| a.chord && a.midi.is_some() && a.voice == main_voice)
        || second_voice.is_some();
    if !doubled {
        return vec![extract_part_notes(xml, part_id, bpm, max_measures)];
    }
    let sec = 60.0 / bpm;
    let mut lines: [Vec<SungNote>; 2] = [Vec::new(), Vec::new()];
    for (mi, &(m_start, m_len)) in bounds.iter().enumerate() {
        let m_end = m_start + m_len;
        let of = |v: &str| -> Vec<&PartAtom> { atoms.iter().filter(|a| a.measure == mi && a.voice == v).collect() };
        let a = voice_segments(&of(&main_voice));
        let b = second_voice.as_deref().map(|v| voice_segments(&of(v))).filter(|b| !b.is_empty());
        let b = b.unwrap_or_else(|| a.clone());
        let upper = merge_line(&a, &b, true, m_end);
        let mut lower = merge_line(&b, &a, false, m_end);
        for (seg, _) in lower.iter_mut() {
            if seg.lyric.is_none() && !seg.tie_stop {
                seg.lyric = a.iter().find(|u| (u.start_q - seg.start_q).abs() < 1e-6).and_then(|u| u.lyric.clone());
            }
        }
        for (line, segs) in lines.iter_mut().zip([upper, lower]) {
            for (seg, midi) in segs {
                let start = seg.start_q * sec;
                // Une note d'accord plus longue que les suivantes (note tenue sous une mélodie) est
                // coupée à l'attaque suivante : la ligne ne doit jamais se chevaucher, sinon tout
                // ce qui suit serait chanté en retard.
                while let Some(last) = line.last_mut() {
                    if last.start_sec + last.dur_sec <= start + 1e-6 {
                        break;
                    }
                    if start - last.start_sec > 1e-6 {
                        last.dur_sec = start - last.start_sec;
                        break;
                    }
                    line.pop();
                }
                let end_prev = line.last().map(|n: &SungNote| n.start_sec + n.dur_sec).unwrap_or(0.0);
                if start > end_prev + 1e-6 {
                    line.push(SungNote { midi: None, start_sec: end_prev, dur_sec: start - end_prev, lyric: None, tied: false });
                }
                line.push(SungNote { midi: Some(midi), start_sec: start, dur_sec: seg.dur_q * sec, lyric: seg.lyric, tied: seg.tie_stop });
            }
        }
    }
    lines.into_iter().collect()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace('’', "'")
}

// ---------------------------------------------------------------------------------------------
// Français → sons prononcés (jeu de sons « Millefeuille » de la voix)
// ---------------------------------------------------------------------------------------------

/// Voyelles du jeu de sons français de la voix. Correspondances vérifiées par les sons partagés
/// avec d'autres langues dans `phonemes.json` : `eh` = é (ja/e), `ae` = è (en/eh), `ee` = e muet
/// (en/ax), `oh` = o fermé (ja/o), `oo` = o ouvert (pt/oh), `uh` = u (zh/v), `oe` = eu.
pub const FR_VOWELS: &[&str] = &["ah", "eh", "ae", "ee", "ih", "oo", "oh", "ou", "oe", "uh", "en", "in", "on"];

fn is_fr_vowel_ph(p: &str) -> bool {
    FR_VOWELS.contains(&p)
}

fn is_vowel_letter(c: char) -> bool {
    "aàâäeéèêëiîïoôöuùûüyœæ".contains(c)
}

/// Convertit un mot français en sons, chaque son étant associé à l'indice de la lettre qui le
/// produit (pour répartir ensuite les sons entre les syllabes du mot).
pub fn g2p_fr_word(word: &str) -> Vec<(String, usize)> {
    let w: Vec<char> = word.to_lowercase().chars().collect();
    let n = w.len();
    let at = |i: usize| -> char { if i < n { w[i] } else { '\0' } };
    let is_v = |i: usize| -> bool { i < n && is_vowel_letter(w[i]) };
    let starts = |i: usize, s: &str| -> bool {
        let cs: Vec<char> = s.chars().collect();
        i + cs.len() <= n && w[i..i + cs.len()] == cs[..]
    };
    // Fin de mot « effective » : seules des lettres muettes suivent.
    let only_silent_after = |i: usize| -> bool {
        let rest: String = w[i.min(n)..].iter().collect();
        rest.is_empty() || ["s", "e", "es", "t", "ts", "d", "ds", "x", "z", "ent"].contains(&rest.as_str())
    };
    let letters = w.iter().filter(|c| c.is_alphabetic()).count();
    let mut out: Vec<(String, usize)> = Vec::new();
    let push = |p: &str, i: usize, out: &mut Vec<(String, usize)>| out.push((p.to_string(), i));

    // Petits mots fréquents.
    let whole: String = w.iter().collect();
    match whole.as_str() {
        "et" => return vec![("eh".into(), 0)],
        "les" | "des" | "mes" | "tes" | "ses" | "ces" => {
            return vec![(match whole.chars().next().unwrap() { 'l' => "l", 'd' => "d", 'm' => "m", 't' => "t", 's' => "s", _ => "s" }.into(), 0), ("eh".into(), 1)]
        }
        "est" => return vec![("ae".into(), 0)],
        "un" => return vec![("in".into(), 0)],
        "oui" => return vec![("w".into(), 0), ("ih".into(), 2)],
        "monsieur" => return vec![("m".into(), 0), ("ee".into(), 1), ("s".into(), 3), ("y".into(), 4), ("oe".into(), 5)],
        _ => {}
    }

    let nasal_ok = |i: usize| -> bool {
        // `i` = indice du n/m : nasal si suivi d'une consonne (autre que n/m) ou de la fin.
        let c = at(i);
        (c == 'n' || c == 'm') && !is_v(i + 1) && at(i + 1) != 'n' && at(i + 1) != 'm' && at(i + 1) != 'h'
    };

    let mut i = 0;
    while i < n {
        let c = w[i];
        if !c.is_alphabetic() {
            i += 1;
            continue;
        }
        // --- voyelles ---
        if starts(i, "eau") {
            push("oh", i, &mut out);
            i += 3;
            continue;
        }
        if starts(i, "ain") || starts(i, "aim") || starts(i, "ein") || starts(i, "eim") {
            if nasal_ok(i + 2) {
                push("in", i, &mut out);
                i += 3;
                continue;
            }
        }
        if (starts(i, "ail") || starts(i, "eil")) && (i + 3 == n || starts(i + 3, "le") || starts(i + 3, "l")) {
            push(if c == 'a' { "ah" } else { "ae" }, i, &mut out);
            push("y", i + 1, &mut out);
            i += if starts(i + 3, "le") { 5 } else if starts(i + 3, "l") { 4 } else { 3 };
            continue;
        }
        if starts(i, "ai") || starts(i, "aî") || starts(i, "ei") || starts(i, "ay") && !is_v(i + 2) {
            push("ae", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "au") {
            push("oh", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "oin") && nasal_ok(i + 2) {
            push("w", i, &mut out);
            push("in", i, &mut out);
            i += 3;
            continue;
        }
        if starts(i, "oi") || starts(i, "oî") {
            push("w", i, &mut out);
            push("ah", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "oy") {
            push("w", i, &mut out);
            push("ah", i, &mut out);
            push("y", i + 1, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "ou") || starts(i, "où") || starts(i, "oû") {
            if is_v(i + 2) {
                push("w", i, &mut out);
            } else {
                push("ou", i, &mut out);
            }
            i += 2;
            continue;
        }
        if starts(i, "œu") || starts(i, "eu") || starts(i, "eû") {
            push("oe", i, &mut out);
            i += 2;
            continue;
        }
        if c == 'œ' {
            push("oe", i, &mut out);
            i += 1;
            continue;
        }
        // Nasales.
        if (c == 'a' || c == 'e') && nasal_ok(i + 1) {
            // « -ien » → y in
            if c == 'e' && i > 0 && at(i - 1) == 'i' && at(i + 1) == 'n' {
                push("in", i, &mut out);
            } else if c == 'e' && at(i + 1) == 'n' && at(i + 2) == 't' && i + 3 == n && letters > 4 && i >= 2 && !is_v(i - 1) && whole.ends_with("ent") && !whole.ends_with("ment") {
                // Terminaison verbale « -ent » muette (ils chantent).
                i += 3;
                continue;
            } else {
                push("en", i, &mut out);
            }
            i += 2;
            continue;
        }
        if (c == 'i' || c == 'y' || c == 'u') && nasal_ok(i + 1) {
            push("in", i, &mut out);
            i += 2;
            continue;
        }
        if c == 'o' && nasal_ok(i + 1) {
            push("on", i, &mut out);
            i += 2;
            continue;
        }
        if c == 'i' && starts(i, "ill") && !(starts(i, "ille") && ["ville", "mille", "tranquille"].iter().any(|x| whole.contains(x))) {
            if i > 0 && is_v(i - 1) {
                push("y", i, &mut out);
            } else {
                push("ih", i, &mut out);
                push("y", i + 1, &mut out);
            }
            i += 3;
            continue;
        }
        match c {
            'a' | 'à' | 'â' | 'ä' => {
                push("ah", i, &mut out);
                i += 1;
                continue;
            }
            'é' => {
                push("eh", i, &mut out);
                i += 1;
                continue;
            }
            'è' | 'ê' | 'ë' => {
                push("ae", i, &mut out);
                i += 1;
                continue;
            }
            'i' | 'î' | 'ï' | 'y' => {
                // Semi-voyelle devant une voyelle (pied, lion) ; « y » initial devant voyelle.
                if is_v(i + 1) && (i > 0 || c == 'y') && !matches!(at(i + 1), 'e' if i + 2 == n) {
                    push("y", i, &mut out);
                } else {
                    push("ih", i, &mut out);
                }
                i += 1;
                continue;
            }
            'o' | 'ö' => {
                // o fermé en fin de mot prononcée (mot, gros) ou devant « se ».
                if only_silent_after(i + 1) || starts(i + 1, "se") {
                    push("oh", i, &mut out);
                } else {
                    push("oo", i, &mut out);
                }
                i += 1;
                continue;
            }
            'ô' => {
                push("oh", i, &mut out);
                i += 1;
                continue;
            }
            'u' | 'ù' | 'û' | 'ü' => {
                if is_v(i + 1) && i > 0 && !matches!(at(i - 1), 'q' | 'g') {
                    push("uy", i, &mut out);
                } else {
                    push("uh", i, &mut out);
                }
                i += 1;
                continue;
            }
            'e' => {
                let rest: String = w[i + 1..].iter().collect();
                // -er / -ez / -et finaux.
                if (rest == "r" || rest == "rs") && letters > 3 {
                    if i > 0 && at(i - 1) == 'i' {
                        // déjà « y » ; on garde « ae »
                    }
                    push("eh", i, &mut out);
                    i = n;
                    continue;
                }
                if rest == "z" {
                    push("eh", i, &mut out);
                    i = n;
                    continue;
                }
                if rest == "t" || rest == "ts" {
                    push("ae", i, &mut out);
                    i = n;
                    continue;
                }
                // e final (ou -es final) : muet sauf dans les monosyllabes (je, le, de…).
                if rest.is_empty() || rest == "s" {
                    if letters <= 3 && !out.iter().any(|(p, _)| is_fr_vowel_ph(p)) {
                        push("ee", i, &mut out);
                    }
                    i = n;
                    continue;
                }
                // e suivi de deux consonnes (hors consonne + r/l) ou de x, ou d'une consonne finale prononcée → è.
                let c1 = at(i + 1);
                let c2 = at(i + 2);
                let cons = |ch: char| ch.is_alphabetic() && !is_vowel_letter(ch);
                if c1 == 'x' || (cons(c1) && cons(c2) && !(matches!(c2, 'r' | 'l') && c1 != c2) && !starts(i + 1, "ch") && !starts(i + 1, "ph") && !starts(i + 1, "th") && !starts(i + 1, "gn"))
                    || (cons(c1) && i + 2 == n && matches!(c1, 'c' | 'f' | 'l' | 'r'))
                {
                    push("ae", i, &mut out);
                } else {
                    push("ee", i, &mut out);
                }
                i += 1;
                continue;
            }
            _ => {}
        }
        // --- consonnes ---
        if starts(i, "ch") {
            push("sh", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "ph") {
            push("f", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "th") {
            push("t", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "gn") {
            push("n", i, &mut out);
            push("y", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "qu") {
            push("k", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "gu") && matches!(at(i + 2), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') {
            push("g", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "ge") && matches!(at(i + 2), 'a' | 'o' | 'u' | 'â' | 'ô') {
            push("j", i, &mut out);
            i += 2;
            continue;
        }
        if starts(i, "sc") && matches!(at(i + 2), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') {
            push("s", i, &mut out);
            i += 2;
            continue;
        }
        // Consonne finale muette.
        let final_pos = i + 1 == n || (i + 2 == n && at(i + 1) == 's');
        if final_pos && matches!(c, 's' | 't' | 'd' | 'x' | 'z' | 'p' | 'g') && letters > 1 {
            i = n;
            continue;
        }
        // Consonnes doublées → une seule.
        let doubled = at(i + 1) == c && c != 'c';
        let step = if doubled { 2 } else { 1 };
        let ph: Option<&str> = match c {
            'b' => Some("b"),
            'c' => Some(if matches!(at(i + 1), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') { "s" } else { "k" }),
            'ç' => Some("s"),
            'd' => Some("d"),
            'f' => Some("f"),
            'g' => Some(if matches!(at(i + 1), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') { "j" } else { "g" }),
            'h' => None,
            'j' => Some("j"),
            'k' => Some("k"),
            'l' => Some("l"),
            'm' => Some("m"),
            'n' => Some("n"),
            'p' => Some("p"),
            'q' => Some("k"),
            'r' => Some("rx"),
            's' => Some(if !doubled && i > 0 && is_v(i - 1) && is_v(i + 1) { "z" } else { "s" }),
            't' => Some("t"),
            'v' => Some("v"),
            'w' => Some("w"),
            'x' => {
                push("k", i, &mut out);
                Some("s")
            }
            'z' => Some("z"),
            _ => None,
        };
        if let Some(p) = ph {
            // Consonne doublée : rattachée à la 2e lettre (attaque de la syllabe suivante).
            push(p, i + step - 1, &mut out);
        }
        i += step;
    }
    out
}

/// Sons d'une suite de syllabes formant un mot (textes des syllabes, dans l'ordre).
/// Chaque syllabe reçoit exactement une voyelle chantée au moins (un « e » muet sur sa propre
/// note est chanté « eu »).
pub fn g2p_fr_syllables(syllables: &[String]) -> Vec<Vec<String>> {
    // Apostrophes : « j'suis » → « j » + « suis » dans la même syllabe.
    let word: String = syllables.concat();
    let mut bounds = Vec::new();
    let mut acc = 0;
    for s in syllables {
        acc += s.chars().count();
        bounds.push(acc);
    }
    let lower: Vec<char> = word.chars().collect();
    let mut phs: Vec<(String, usize)> = Vec::new();
    let mut seg_start = 0;
    for (k, ch) in lower.iter().enumerate().chain(std::iter::once((lower.len(), &'\''))) {
        if *ch == '\'' || *ch == ' ' || *ch == '-' {
            let seg: String = lower[seg_start..k].iter().collect();
            if !seg.is_empty() {
                let mut sub = g2p_fr_word(&seg);
                // Élision isolée (l', d', j', qu') : consonne seule.
                if sub.is_empty() || (seg.chars().count() <= 2 && *ch == '\'' && k < lower.len()) {
                    sub = g2p_fr_word(&seg).into_iter().filter(|(p, _)| !is_fr_vowel_ph(p)).collect();
                    if sub.is_empty() {
                        if let Some((p, _)) = g2p_fr_word(&format!("{seg}a")).first() {
                            sub.push((p.clone(), 0));
                        }
                    }
                }
                phs.extend(sub.into_iter().map(|(p, i)| (p, i + seg_start)));
            }
            seg_start = k + 1;
        }
    }
    let mut per: Vec<Vec<String>> = vec![Vec::new(); syllables.len()];
    for (p, idx) in phs {
        let s = bounds.iter().position(|&b| idx < b).unwrap_or(syllables.len() - 1);
        per[s].push(p);
    }
    for syl in per.iter_mut() {
        if !syl.iter().any(|p| is_fr_vowel_ph(p)) {
            // Semi-voyelle seule → voyelle ; sinon « e » chanté.
            if let Some(last) = syl.iter_mut().rev().find(|p| matches!(p.as_str(), "y" | "w" | "uy")) {
                *last = match last.as_str() {
                    "y" => "ih",
                    "w" => "ou",
                    _ => "uh",
                }
                .to_string();
            } else {
                syl.push("ee".to_string());
            }
        }
    }
    per
}

// ---------------------------------------------------------------------------------------------
// Anglais → sons prononcés (dictionnaire CMU, notation ARPAbet de la voix)
// ---------------------------------------------------------------------------------------------

pub const EN_VOWELS: &[&str] = &[
    "aa", "ae", "ah", "ao", "aw", "ax", "ay", "eh", "er", "ey", "ih", "iy", "ow", "oy", "uh", "uw",
];

pub fn is_vowel_ph(lang: &str, p: &str) -> bool {
    match lang {
        "en" => EN_VOWELS.contains(&p),
        _ => is_fr_vowel_ph(p),
    }
}

/// Dictionnaire de prononciation anglais : mot → sons (sans accents toniques).
pub type EnDict = HashMap<String, Vec<String>>;

pub fn load_cmudict(path: &Path) -> Result<EnDict, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut d = EnDict::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut it = line.split_whitespace();
        let Some(word) = it.next() else { continue };
        if word.contains('(') {
            continue; // variantes : on garde la première prononciation
        }
        let phs: Vec<String> = it
            .map(|p| {
                let base: String = p.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase();
                // AH non accentué = voyelle neutre.
                if base == "ah" && p.ends_with('0') { "ax".to_string() } else { base }
            })
            .collect();
        d.insert(word.to_string(), phs);
    }
    Ok(d)
}

/// Règles de secours pour les mots absents du dictionnaire (onomatopées, mots mal lus).
fn g2p_en_rules(word: &str) -> Vec<String> {
    let mut w: Vec<char> = Vec::new();
    for c in word.chars() {
        if w.len() >= 2 && w[w.len() - 1] == c && w[w.len() - 2] == c {
            continue; // « heyyy » → « heyy »
        }
        w.push(c);
    }
    let n = w.len();
    let st = |i: usize, s: &str| -> bool {
        let cs: Vec<char> = s.chars().collect();
        i + cs.len() <= n && w[i..i + cs.len()] == cs[..]
    };
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    let rules: &[(&str, &[&str])] = &[
        ("igh", &["ay"]), ("tch", &["ch"]), ("th", &["th"]), ("sh", &["sh"]), ("ch", &["ch"]),
        ("ng", &["ng"]), ("ph", &["f"]), ("ck", &["k"]), ("wh", &["w"]), ("qu", &["k", "w"]),
        ("oo", &["uw"]), ("ee", &["iy"]), ("ea", &["iy"]), ("ai", &["ey"]), ("ay", &["ey"]),
        ("ey", &["ey"]), ("oa", &["ow"]), ("ow", &["ow"]), ("ou", &["aw"]), ("oi", &["oy"]),
        ("oy", &["oy"]), ("au", &["ao"]), ("aw", &["ao"]), ("er", &["er"]), ("ir", &["er"]),
        ("ur", &["er"]), ("ar", &["aa", "r"]), ("or", &["ao", "r"]), ("ah", &["aa"]), ("oh", &["ow"]),
    ];
    'outer: while i < n {
        for (g, phs) in rules {
            if st(i, g) {
                out.extend(phs.iter().map(|p| p.to_string()));
                i += g.chars().count();
                continue 'outer;
            }
        }
        let c = w[i];
        let last = i + 1 == n;
        let p: &[&str] = match c {
            'a' => &["ae"],
            'e' => if last && !out.is_empty() { &[] } else { &["eh"] },
            'i' => &["ih"],
            'o' => if last { &["ow"] } else { &["aa"] },
            'u' => &["ah"],
            'y' => if i == 0 { &["y"] } else { &["iy"] },
            'c' => if matches!(w.get(i + 1), Some('e' | 'i' | 'y')) { &["s"] } else { &["k"] },
            'g' => &["g"],
            'j' => &["jh"],
            'x' => &["k", "s"],
            'q' => &["k"],
            'h' => &["hh"],
            'b' | 'd' | 'f' | 'k' | 'l' | 'm' | 'n' | 'p' | 'r' | 's' | 't' | 'v' | 'w' | 'z' => {
                out.push(c.to_string());
                i += if w.get(i + 1) == Some(&c) { 2 } else { 1 };
                continue;
            }
            _ => &[],
        };
        out.extend(p.iter().map(|x| x.to_string()));
        i += 1;
    }
    out
}

fn en_word_phonemes(word: &str, dict: &EnDict) -> Vec<String> {
    let w: String = word.to_lowercase().chars().filter(|c| c.is_ascii_alphabetic() || *c == '\'').collect();
    let w = w.trim_matches('\'').to_string();
    if w.is_empty() {
        return Vec::new();
    }
    if let Some(p) = dict.get(&w) {
        return p.clone();
    }
    // « changin' » → « changing »
    if let Some(stem) = word.to_lowercase().strip_suffix("in'") {
        if let Some(p) = dict.get(&format!("{stem}ing")) {
            let mut p = p.clone();
            if p.last().map(|x| x == "ng").unwrap_or(false) {
                *p.last_mut().unwrap() = "n".into();
            }
            return p;
        }
    }
    let plain = w.replace('\'', "");
    if let Some(p) = dict.get(&plain) {
        return p.clone();
    }
    g2p_en_rules(&plain)
}

/// Sons par syllabe pour un mot anglais réparti sur plusieurs notes. Une syllabe sans voyelle
/// (mot qui a moins de voyelles que de notes) reste vide : sa note prolonge la précédente.
pub fn g2p_en_syllables(syllables: &[String], dict: &EnDict) -> Vec<Vec<String>> {
    let word: String = syllables.concat();
    let phs = en_word_phonemes(&word, dict);
    let n = syllables.len();
    let mut per: Vec<Vec<String>> = vec![Vec::new(); n];
    if phs.is_empty() {
        per[0].push("uw".into());
        return per;
    }
    let vowel_idx: Vec<usize> = phs.iter().enumerate().filter(|(_, p)| is_vowel_ph("en", p)).map(|(i, _)| i).collect();
    if vowel_idx.is_empty() {
        per[0] = phs;
        per[0].push("ax".into());
        return per;
    }
    // Syllabe k ← voyelle k (les voyelles en trop vont à la dernière syllabe).
    let mut syl_of_ph = vec![0usize; phs.len()];
    let mut k = 0usize;
    for (i, _) in phs.iter().enumerate() {
        if let Some(vk) = vowel_idx.iter().position(|&v| v == i) {
            k = vk.min(n - 1);
        } else if let Some(next_v) = vowel_idx.iter().position(|&v| v > i) {
            // Consonne : attaque de la voyelle suivante si elle ouvre une nouvelle syllabe.
            let target = next_v.min(n - 1);
            if target > k || i < vowel_idx[0] {
                k = target;
            }
        }
        syl_of_ph[i] = k;
    }
    for (p, s) in phs.into_iter().zip(syl_of_ph) {
        per[s].push(p);
    }
    per
}

/// Recolle les mots coupés sans trait d'union par la lecture des paroles (« re | mem | ber ») :
/// des syllabes isolées consécutives sont réunies quand le mot entier est connu du dictionnaire
/// et qu'au moins un morceau ne l'est pas.
pub fn repair_split_words(groups: &[(usize, usize)], texts: &[String], dict: &EnDict) -> Vec<(usize, usize)> {
    let known = |w: &str| dict.contains_key(&w.to_lowercase());
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut g = 0;
    while g < groups.len() {
        let mut merged = false;
        for len in [3usize, 2] {
            if g + len > groups.len() {
                continue;
            }
            let span = &groups[g..g + len];
            let pieces: Vec<String> = span.iter().map(|&(a, b)| texts[a..=b].concat()).collect();
            if pieces.iter().any(|p| p.is_empty()) {
                continue;
            }
            let word = pieces.concat();
            if known(&word) && pieces.iter().any(|p| !known(p)) {
                out.push((span[0].0, span[len - 1].1));
                g += len;
                merged = true;
                break;
            }
        }
        if !merged {
            out.push(groups[g]);
            g += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Voix DiffSinger
// ---------------------------------------------------------------------------------------------

/// Configuration d'un `dsconfig.yaml` / `vocoder.yaml` : clés de premier niveau et listes simples
/// (assez pour les voix OpenUtau ; les sous-tables sont ignorées).
#[derive(Debug, Default, Clone)]
pub struct DsConfig {
    pub dir: PathBuf,
    pub values: HashMap<String, String>,
    pub lists: HashMap<String, Vec<String>>,
}

fn yaml_unquote(v: &str) -> String {
    v.trim().trim_matches('"').trim_matches('\'').to_string()
}

impl DsConfig {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self::parse(&text, path.parent().unwrap_or(Path::new("."))))
    }

    pub fn parse(text: &str, dir: &Path) -> Self {
        let mut cfg = DsConfig { dir: dir.to_path_buf(), ..Default::default() };
        let mut cur_list: Option<String> = None;
        for line in text.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let top = !line.starts_with(' ') && !line.starts_with('\t');
            if let Some(item) = t.strip_prefix("- ") {
                if let Some(k) = &cur_list {
                    cfg.lists.entry(k.clone()).or_default().push(yaml_unquote(item));
                }
                continue;
            }
            if top {
                if let Some((k, v)) = t.split_once(':') {
                    let (k, v) = (k.trim().to_string(), v.trim());
                    if v.is_empty() {
                        cur_list = Some(k);
                    } else {
                        cur_list = None;
                        cfg.values.insert(k, yaml_unquote(v));
                    }
                }
            } else if !t.starts_with('-') {
                // Sous-table : la liste en cours ne la concerne pas.
                cur_list = None;
            }
        }
        cfg
    }

    pub fn path(&self, key: &str) -> Option<PathBuf> {
        self.values.get(key).map(|v| self.dir.join(v))
    }

    pub fn f32(&self, key: &str) -> Option<f32> {
        self.values.get(key).and_then(|v| v.parse().ok())
    }

    /// Plongement du locuteur dont le nom se termine par `color` (premier sinon).
    fn speaker_embedding(&self, color: Option<&str>) -> Result<Vec<f32>, String> {
        let speakers = self.lists.get("speakers").cloned().unwrap_or_default();
        let chosen = color
            .and_then(|c| speakers.iter().find(|s| s.ends_with(c)))
            .or_else(|| speakers.first())
            .ok_or_else(|| format!("{} : aucun locuteur", self.dir.display()))?;
        read_emb(&self.dir.join(format!("{chosen}.emb")))
    }
}

/// Jeu de sons d'un modèle (chaque modèle d'une voix peut avoir sa propre numérotation).
struct PhonemeSpace {
    phonemes: HashMap<String, i64>,
    languages: HashMap<String, i64>,
}

impl PhonemeSpace {
    fn load(cfg: &DsConfig) -> Result<Self, String> {
        let phonemes = read_json_map(&cfg.path("phonemes").ok_or("phonemes manquant")?)?;
        let languages = match cfg.path("languages") {
            Some(p) => read_json_map(&p)?,
            None => HashMap::new(),
        };
        Ok(Self { phonemes, languages })
    }

    fn tokens(&self, lang: &str, phs: &[String]) -> Result<(Vec<i64>, Vec<i64>), String> {
        let lang_id = self.languages.get(lang).copied().unwrap_or(0);
        let mut t = Vec::with_capacity(phs.len());
        let mut l = Vec::with_capacity(phs.len());
        for ph in phs {
            if let Some(&id) = self.phonemes.get(&format!("{lang}/{ph}")) {
                t.push(id);
                l.push(lang_id);
            } else if let Some(&id) = self.phonemes.get(ph.as_str()) {
                t.push(id);
                l.push(0);
            } else {
                return Err(format!("son inconnu de la voix : {lang}/{ph}"));
            }
        }
        Ok((t, l))
    }
}

struct Stage {
    space: PhonemeSpace,
    linguistic: Session,
    model: Session,
    emb: Vec<f32>,
}

impl Stage {
    fn load(cfg: &DsConfig, model_key: &str, color: Option<&str>, threads: usize) -> Result<Self, String> {
        Ok(Self {
            space: PhonemeSpace::load(cfg)?,
            linguistic: load_session(&cfg.path("linguistic").ok_or("linguistic manquant")?, threads)?,
            model: load_session(&cfg.path(model_key).ok_or_else(|| format!("{model_key} manquant"))?, threads)?,
            emb: cfg.speaker_embedding(color)?,
        })
    }
}

/// Une voix DiffSinger (format OpenUtau) : CHiAKi, ou une voix du pack UTAU France (TIGER,
/// Canary) qui partage un moteur commun `0_CORE`.
pub struct Voicebank {
    pub name: String,
    dur: Stage,
    pitch: Stage,
    variance: Option<Stage>,
    acoustic_space: PhonemeSpace,
    acoustic: Session,
    emb_acoustic: Vec<f32>,
    vocoder: Session,
    hidden: i64,
    pub max_depth: f32,
    /// Timbre : 0 = naturel ; > 0 = plus grave (réglage « genre » de la voix).
    pub gender: f32,
    /// Stabilité de la hauteur après le modèle (0 = telle quelle, 1 = notes écrites).
    pub steadiness: f32,
    /// Expressivité demandée au modèle de hauteur (0 = chant droit et juste, 1 = expressif).
    pub expressiveness: f32,
}

/// Timbre selon le nom du pupitre : soprano / alto → femme ; ténor, baryton, basse → homme.
pub fn gender_for_part_label(label: &str) -> f32 {
    let l = label.to_lowercase();
    if ["ténor", "tenor", "tén", "ten.", "t."].iter().any(|k| l.contains(k)) {
        0.8
    } else if ["baryton", "bariton", "basse", "bass", "b."].iter().any(|k| l.contains(k)) {
        1.0
    } else {
        0.0
    }
}

/// Nom du pupitre (`<part-name>`) d'une partie MusicXML.
pub fn part_label(xml: &str, part_id: &str) -> String {
    let marker = format!("<score-part id=\"{part_id}\"");
    xml.find(&marker)
        .and_then(|i| tag_text(&xml[i..], "part-name"))
        .map(xml_unescape)
        .unwrap_or_default()
}

fn read_emb(p: &Path) -> Result<Vec<f32>, String> {
    let b = fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

fn read_json_map(p: &Path) -> Result<HashMap<String, i64>, String> {
    let s = fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
}

/// Nombre de cœurs par défaut pour une voix seule.
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8)
}

fn load_session(p: &Path, threads: usize) -> Result<Session, String> {
    let env = crate::homr_onnx::get_ort_env()?;
    let threads = threads.max(1);
    Session::builder(&env)
        .map_err(|e| e.to_string())?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| e.to_string())?
        .with_intra_threads(threads)
        .map_err(|e| e.to_string())?
        // Calcul sur processeur : l'accélérateur macOS (CoreML) refuse certains tenseurs vides.
        .with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU)
        .map_err(|e| e.to_string())?
        .commit_from_file(p)
        .map_err(|e| format!("{}: {e}", p.display()))
}

type Inputs = Vec<(Cow<'static, str>, SessionInputValue<'static>)>;

fn t_i64(shape: Vec<i64>, data: Vec<i64>) -> SessionInputValue<'static> {
    SessionInputValue::from(Tensor::from_array((shape, data)).unwrap())
}
fn t_f32(shape: Vec<i64>, data: Vec<f32>) -> SessionInputValue<'static> {
    SessionInputValue::from(Tensor::from_array((shape, data)).unwrap())
}
fn t_bool(shape: Vec<i64>, data: Vec<bool>) -> SessionInputValue<'static> {
    SessionInputValue::from(Tensor::from_array((shape, data)).unwrap())
}

fn repeat_emb(emb: &[f32], n: usize) -> Vec<f32> {
    let mut v = Vec::with_capacity(emb.len() * n);
    for _ in 0..n {
        v.extend_from_slice(emb);
    }
    v
}

/// Une syllabe chantée : ses sons et les notes qu'elle couvre (plusieurs en cas de mélisme).
#[derive(Debug, Clone)]
pub struct Syllable {
    pub phonemes: Vec<String>,
    pub notes: Vec<(f32, usize)>, // (hauteur midi, durée en trames)
}

/// Phrase = suite de syllabes sans silence, précédée d'une marge (pour les consonnes d'attaque).
#[derive(Debug, Clone)]
pub struct Phrase {
    pub start_frame: usize, // trame de début de la marge dans la sortie
    pub head_frames: usize,
    pub tail_frames: usize,
    pub syllables: Vec<Syllable>,
    /// Inspiration audible avant la phrase (après un silence suffisant).
    pub breath: bool,
}

pub fn build_phrases(notes: &[SungNote], lang: &str, en_dict: &EnDict) -> Vec<Phrase> {
    let f = fps();
    let frame_of = |t: f64| -> usize { (t * f).round() as usize };
    let head_sec = 0.5;
    let head_frames = frame_of(head_sec);
    let tail_frames = frame_of(0.15);

    // 1) syllabes (texte, notes) groupées en phrases.
    struct RawSyl {
        text: String,
        syllabic: String,
        notes: Vec<(f32, f64, f64)>,
    }
    let mut phrases_raw: Vec<Vec<RawSyl>> = Vec::new();
    let mut cur: Vec<RawSyl> = Vec::new();
    for n in notes {
        match n.midi {
            None => {
                if !cur.is_empty() {
                    phrases_raw.push(std::mem::take(&mut cur));
                }
            }
            Some(m) => match &n.lyric {
                Some((text, syl)) => {
                    let syllabic = if text.ends_with('-') && matches!(syl.as_str(), "single" | "end") {
                        if syl == "single" { "begin".to_string() } else { "middle".to_string() }
                    } else {
                        syl.clone()
                    };
                    cur.push(RawSyl { text: text.clone(), syllabic, notes: vec![(m, n.start_sec, n.dur_sec)] })
                }
                None => {
                    if let Some(last) = cur.last_mut() {
                        // Note liée à la précédente (même dans la mesure suivante) : elle la prolonge,
                        // sans nouvelle attaque.
                        match last.notes.last_mut() {
                            Some(prev)
                                if n.tied
                                    && (prev.0 - m).abs() < 0.01
                                    && (prev.1 + prev.2 - n.start_sec).abs() < 1e-3 =>
                            {
                                prev.2 = n.start_sec + n.dur_sec - prev.1;
                            }
                            _ => last.notes.push((m, n.start_sec, n.dur_sec)),
                        }
                    } else {
                        // Note sans parole en début de phrase : « ou ».
                        let text = if lang == "en" { "oo" } else { "ou" };
                        cur.push(RawSyl { text: text.into(), syllabic: "single".into(), notes: vec![(m, n.start_sec, n.dur_sec)] });
                    }
                }
            },
        }
    }
    if !cur.is_empty() {
        phrases_raw.push(cur);
    }

    let clean = |t: &str| -> String {
        t.replace('ﬁ', "fi").replace('ﬂ', "fl").replace('-', "").trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_string()
    };
    let mut out = Vec::new();
    let mut prev_end = f64::NEG_INFINITY;
    for raw in phrases_raw {
        // 2) mots (groupes de syllabes) puis sons par syllabe.
        let mut groups: Vec<(usize, usize)> = Vec::new();
        let mut k = 0;
        while k < raw.len() {
            let mut j = k;
            if matches!(raw[k].syllabic.as_str(), "begin" | "middle") {
                while j + 1 < raw.len() && !matches!(raw[j].syllabic.as_str(), "end" | "single") {
                    j += 1;
                    if matches!(raw[j].syllabic.as_str(), "begin" | "single") {
                        j -= 1;
                        break;
                    }
                }
            }
            groups.push((k, j));
            k = j + 1;
        }
        if lang == "en" && !en_dict.is_empty() {
            groups = repair_split_words(&groups, &raw.iter().map(|r| clean(&r.text)).collect::<Vec<_>>(), en_dict);
        }
        let mut syl_phs: Vec<Vec<String>> = Vec::new();
        for &(k, j) in &groups {
            let texts: Vec<String> = raw[k..=j].iter().map(|r| clean(&r.text)).collect();
            let per = match lang {
                "en" => g2p_en_syllables(&texts, en_dict),
                _ => g2p_fr_syllables(&texts),
            };
            syl_phs.extend(per);
        }
        // 3) trames (bornes calculées sur les temps absolus pour rester alignées).
        let t0 = raw[0].notes[0].1;
        let start_frame = frame_of(t0).saturating_sub(head_frames);
        let mut syllables: Vec<Syllable> = Vec::new();
        for (r, phs) in raw.iter().zip(syl_phs) {
            let notes: Vec<(f32, usize)> = r
                .notes
                .iter()
                .map(|&(m, s, d)| (m, frame_of(s + d).saturating_sub(frame_of(s)).max(1)))
                .collect();
            match syllables.last_mut() {
                // Syllabe sans son propre : sa note prolonge la syllabe précédente.
                Some(prev) if phs.is_empty() => prev.notes.extend::<Vec<(f32, usize)>>(notes),
                _ => syllables.push(Syllable {
                    phonemes: if phs.is_empty() { vec![if lang == "en" { "uw".into() } else { "ou".into() }] } else { phs },
                    notes,
                }),
            }
        }
        let breath = t0 - prev_end >= 0.35;
        let last = raw.last().and_then(|r| r.notes.last()).copied().unwrap_or((0.0, t0, 0.0));
        prev_end = last.1 + last.2;
        out.push(Phrase { start_frame, head_frames: frame_of(t0) - start_frame, tail_frames, syllables, breath });
    }
    out
}

enum OutVal {
    F(Vec<f32>),
    B(Vec<bool>),
}

/// Exécute un modèle en ne lui donnant que les entrées qu'il déclare.
fn run_named(s: &mut Session, cands: Vec<(&'static str, SessionInputValue<'static>)>) -> Result<HashMap<String, OutVal>, String> {
    let names: Vec<String> = s.inputs().iter().map(|i| i.name().to_string()).collect();
    for n in &names {
        if !cands.iter().any(|(c, _)| c == n) {
            return Err(format!("entrée non fournie au modèle : {n}"));
        }
    }
    let inputs: Inputs = cands.into_iter().filter(|(c, _)| names.iter().any(|n| n == c)).map(|(c, v)| (Cow::from(c), v)).collect();
    let o = s.run(SessionInputs::from(inputs)).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for (name, v) in o.iter() {
        if let Ok((_, d)) = v.try_extract_tensor::<f32>() {
            out.insert(name.to_string(), OutVal::F(d.to_vec()));
        } else if let Ok((_, d)) = v.try_extract_tensor::<bool>() {
            out.insert(name.to_string(), OutVal::B(d.to_vec()));
        }
    }
    Ok(out)
}

fn take_f(m: &mut HashMap<String, OutVal>, k: &str) -> Result<Vec<f32>, String> {
    match m.remove(k) {
        Some(OutVal::F(v)) => Ok(v),
        _ => Err(format!("sortie manquante : {k}")),
    }
}
fn take_b(m: &mut HashMap<String, OutVal>, k: &str) -> Result<Vec<bool>, String> {
    match m.remove(k) {
        Some(OutVal::B(v)) => Ok(v),
        _ => Err(format!("sortie manquante : {k}")),
    }
}

/// Vocodeur d'une voix ; si le fichier attendu manque (pack UTAU France sans « potluck »), on
/// prend celui du moteur commun `0_CORE/dsvocoder/tgm`, puis tout vocodeur disponible.
fn resolve_vocoder(dir: &Path, root: &DsConfig) -> Result<PathBuf, String> {
    let vdir = dir.join(root.values.get("vocoder").map(String::as_str).unwrap_or("dsvocoder"));
    if let Ok(vcfg) = DsConfig::load(&vdir.join("vocoder.yaml")) {
        if let Some(p) = vcfg.path("model").filter(|p| p.is_file()) {
            return Ok(p);
        }
    }
    let mut candidates = Vec::new();
    if let Some(parent) = dir.parent() {
        candidates.push(parent.join("0_CORE/dsvocoder/tgm"));
        candidates.push(parent.join("0_CORE/dsvocoder/nsf"));
    }
    candidates.push(vdir);
    for c in candidates {
        if let Ok(rd) = fs::read_dir(&c) {
            if let Some(p) = rd.flatten().map(|e| e.path()).find(|p| p.extension().and_then(|x| x.to_str()) == Some("onnx")) {
                return Ok(p);
            }
        }
    }
    Err(format!("{} : vocodeur introuvable", dir.display()))
}

impl Voicebank {
    /// Charge la voix du dossier `dir` ; `color` choisit un timbre (« tiger_fresh », « canary_arc »).
    pub fn load(dir: &Path, color: Option<&str>) -> Result<Self, String> {
        Self::load_with_threads(dir, color, default_threads())
    }

    /// Comme `load`, chaque calcul de la voix étant réparti sur `threads` cœurs.
    pub fn load_with_threads(dir: &Path, color: Option<&str>, threads: usize) -> Result<Self, String> {
        let root = DsConfig::load(&dir.join("dsconfig.yaml"))?;
        let dur = Stage::load(&DsConfig::load(&dir.join("dsdur/dsconfig.yaml"))?, "dur", color, threads)?;
        let pitch = Stage::load(&DsConfig::load(&dir.join("dspitch/dsconfig.yaml"))?, "pitch", color, threads)?;
        let variance = match DsConfig::load(&dir.join("dsvariance/dsconfig.yaml")) {
            Ok(cfg) => Some(Stage::load(&cfg, "variance", color, threads)?),
            Err(_) => None,
        };
        let emb_acoustic = root.speaker_embedding(color)?;
        let name = DsConfig::load(&dir.join("character.yaml"))
            .ok()
            .and_then(|c| c.values.get("name").cloned())
            .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        Ok(Self {
            name,
            hidden: emb_acoustic.len() as i64,
            acoustic_space: PhonemeSpace::load(&root)?,
            acoustic: load_session(&root.path("acoustic").ok_or("acoustic manquant")?, threads)?,
            vocoder: load_session(&resolve_vocoder(dir, &root)?, threads)?,
            max_depth: root.f32("max_depth").unwrap_or(1.0),
            emb_acoustic,
            dur,
            pitch,
            variance,
            gender: 0.0,
            steadiness: 0.5,
            expressiveness: 0.0,
        })
    }

    /// Rend une phrase ; renvoie les échantillons (44,1 kHz) à partir de `phrase.start_frame`.
    pub fn render_phrase(&mut self, phrase: &Phrase, lang: &str, steps: (i64, i64, i64)) -> Result<Vec<f32>, String> {
        // --- séquence de sons et découpage en « mots » DiffSinger (voyelle + consonnes suivantes) ---
        let mut phs: Vec<String> = vec![if phrase.breath { "AP".into() } else { "SP".into() }];
        let mut ph_midi: Vec<i64> = Vec::new();
        let mut word_div: Vec<i64> = Vec::new();
        let mut word_dur: Vec<i64> = Vec::new();
        let first_midi = phrase.syllables[0].notes[0].0;
        let mut cur_count = 1i64;
        ph_midi.push(first_midi.round() as i64);
        let mut cur_dur = phrase.head_frames as i64;
        for syl in &phrase.syllables {
            let midi = syl.notes[0].0.round() as i64;
            let vpos = syl.phonemes.iter().position(|p| is_vowel_ph(lang, p)).unwrap_or(0);
            for p in &syl.phonemes[..vpos] {
                phs.push(p.clone());
                ph_midi.push(midi);
                cur_count += 1;
            }
            word_div.push(cur_count);
            word_dur.push(cur_dur);
            cur_count = 0;
            cur_dur = syl.notes.iter().map(|n| n.1 as i64).sum();
            for p in &syl.phonemes[vpos..] {
                phs.push(p.clone());
                ph_midi.push(midi);
                cur_count += 1;
            }
        }
        phs.push("SP".into());
        ph_midi.push(*ph_midi.last().unwrap());
        word_div.push(cur_count);
        word_dur.push(cur_dur);
        word_div.push(1);
        word_dur.push(phrase.tail_frames as i64);

        let n_tok = phs.len();
        let nt = n_tok as i64;
        let nw = word_div.len() as i64;
        let h = self.hidden;

        // --- durées ---
        let (tok_d, lang_d) = self.dur.space.tokens(lang, &phs)?;
        let mut o = run_named(
            &mut self.dur.linguistic,
            vec![
                ("tokens", t_i64(vec![1, nt], tok_d)),
                ("languages", t_i64(vec![1, nt], lang_d)),
                ("word_div", t_i64(vec![1, nw], word_div.clone())),
                ("word_dur", t_i64(vec![1, nw], word_dur.clone())),
            ],
        )?;
        let enc = take_f(&mut o, "encoder_out")?;
        let masks = take_b(&mut o, "x_masks")?;
        let mut o = run_named(
            &mut self.dur.model,
            vec![
                ("encoder_out", t_f32(vec![1, nt, h], enc)),
                ("x_masks", t_bool(vec![1, nt], masks)),
                ("ph_midi", t_i64(vec![1, nt], ph_midi.clone())),
                ("spk_embed", t_f32(vec![1, nt, h], repeat_emb(&self.dur.emb, n_tok))),
            ],
        )?;
        let pred = take_f(&mut o, "ph_dur_pred")?;
        // Dans chaque mot : la voyelle (1er son) commence sur la note ; les consonnes qui suivent
        // (attaque de la syllabe suivante) gardent leur durée prédite, plafonnée à 50 % du mot.
        let mut ph_dur_f: Vec<f64> = vec![0.0; n_tok];
        let mut idx = 0usize;
        for (w, (&cnt, &dur)) in word_div.iter().zip(&word_dur).enumerate() {
            let cnt = cnt as usize;
            let dur = dur as f64;
            let cons: f64 = (1..cnt).map(|k| pred[idx + k].max(1.0) as f64).sum();
            let cap = if w == 0 { dur * 0.9 } else { dur * 0.5 };
            let scale = if cons > cap && cons > 0.0 { cap / cons } else { 1.0 };
            let mut used = 0.0;
            for k in 1..cnt {
                ph_dur_f[idx + k] = pred[idx + k].max(1.0) as f64 * scale;
                used += ph_dur_f[idx + k];
            }
            ph_dur_f[idx] = dur - used;
            idx += cnt;
        }
        let mut ph_dur: Vec<i64> = Vec::with_capacity(n_tok);
        let (mut acc, mut prev) = (0.0, 0i64);
        for d in &ph_dur_f {
            acc += d;
            let r = acc.round() as i64;
            ph_dur.push((r - prev).max(0));
            prev = r;
        }
        let n_frames: usize = ph_dur.iter().sum::<i64>() as usize;
        let nf = n_frames as i64;

        // --- notes pour la hauteur (marges avant/après = silences) ---
        let mut note_midi: Vec<f32> = vec![first_midi];
        let mut note_dur: Vec<i64> = vec![phrase.head_frames as i64];
        let mut note_rest: Vec<bool> = vec![true];
        for syl in &phrase.syllables {
            for &(m, d) in &syl.notes {
                note_midi.push(m);
                note_dur.push(d as i64);
                note_rest.push(false);
            }
        }
        note_midi.push(*note_midi.last().unwrap());
        note_dur.push(phrase.tail_frames as i64);
        note_rest.push(true);
        let nn = note_midi.len() as i64;
        let mut base_pitch = Vec::with_capacity(n_frames);
        for (&m, &d) in note_midi.iter().zip(&note_dur) {
            for _ in 0..d {
                base_pitch.push(m);
            }
        }
        base_pitch.resize(n_frames, *note_midi.last().unwrap());

        let (tok_p, lang_p) = self.pitch.space.tokens(lang, &phs)?;
        let mut o = run_named(
            &mut self.pitch.linguistic,
            vec![
                ("tokens", t_i64(vec![1, nt], tok_p)),
                ("languages", t_i64(vec![1, nt], lang_p)),
                ("ph_dur", t_i64(vec![1, nt], ph_dur.clone())),
            ],
        )?;
        let enc_p = take_f(&mut o, "encoder_out")?;
        let mut o = run_named(
            &mut self.pitch.model,
            vec![
                ("encoder_out", t_f32(vec![1, nt, h], enc_p)),
                ("ph_dur", t_i64(vec![1, nt], ph_dur.clone())),
                ("note_midi", t_f32(vec![1, nn], note_midi.clone())),
                ("note_rest", t_bool(vec![1, nn], note_rest)),
                ("note_dur", t_i64(vec![1, nn], note_dur.clone())),
                ("pitch", t_f32(vec![1, nf], base_pitch)),
                ("expr", t_f32(vec![1, nf], vec![self.expressiveness; n_frames])),
                ("retake", t_bool(vec![1, nf], vec![true; n_frames])),
                ("spk_embed", t_f32(vec![1, nf, h], repeat_emb(&self.pitch.emb, n_frames))),
                ("steps", t_i64(vec![], vec![steps.2])),
            ],
        )?;
        let pitch_pred = take_f(&mut o, "pitch_pred")?;
        let pitch_midi = steady_pitch(&recenter_pitch(&pitch_pred, &note_midi, &note_dur), &note_midi, &note_dur, self.steadiness);

        // --- souffle / tension (si la voix les prédit) ---
        let (breath, tension) = match self.variance.as_mut() {
            Some(v) => {
                let (tok_v, lang_v) = v.space.tokens(lang, &phs)?;
                let mut o = run_named(
                    &mut v.linguistic,
                    vec![
                        ("tokens", t_i64(vec![1, nt], tok_v)),
                        ("languages", t_i64(vec![1, nt], lang_v)),
                        ("ph_dur", t_i64(vec![1, nt], ph_dur.clone())),
                    ],
                )?;
                let enc_v = take_f(&mut o, "encoder_out")?;
                let mut o = run_named(
                    &mut v.model,
                    vec![
                        ("encoder_out", t_f32(vec![1, nt, h], enc_v)),
                        ("ph_dur", t_i64(vec![1, nt], ph_dur.clone())),
                        ("pitch", t_f32(vec![1, nf], pitch_midi.clone())),
                        ("breathiness", t_f32(vec![1, nf], vec![0.0; n_frames])),
                        ("tension", t_f32(vec![1, nf], vec![0.0; n_frames])),
                        ("retake", t_bool(vec![1, nf, 2], vec![true; n_frames * 2])),
                        ("spk_embed", t_f32(vec![1, nf, h], repeat_emb(&v.emb, n_frames))),
                        ("steps", t_i64(vec![], vec![steps.1])),
                    ],
                )?;
                (take_f(&mut o, "breathiness_pred")?, take_f(&mut o, "tension_pred")?)
            }
            None => (vec![0.0; n_frames], vec![0.0; n_frames]),
        };

        // --- spectre puis onde ---
        let f0: Vec<f32> = pitch_midi.iter().map(|m| 440.0 * 2f32.powf((m - 69.0) / 12.0)).collect();
        let (tok_a, lang_a) = self.acoustic_space.tokens(lang, &phs)?;
        let mut o = run_named(
            &mut self.acoustic,
            vec![
                ("tokens", t_i64(vec![1, nt], tok_a)),
                ("languages", t_i64(vec![1, nt], lang_a)),
                ("durations", t_i64(vec![1, nt], ph_dur)),
                ("f0", t_f32(vec![1, nf], f0.clone())),
                ("tension", t_f32(vec![1, nf], tension)),
                ("breathiness", t_f32(vec![1, nf], breath)),
                ("voicing", t_f32(vec![1, nf], vec![0.0; n_frames])),
                ("energy", t_f32(vec![1, nf], vec![0.0; n_frames])),
                ("gender", t_f32(vec![1, nf], vec![self.gender; n_frames])),
                ("velocity", t_f32(vec![1, nf], vec![1.0; n_frames])),
                ("spk_embed", t_f32(vec![1, nf, h], repeat_emb(&self.emb_acoustic, n_frames))),
                ("depth", t_f32(vec![], vec![self.max_depth])),
                ("steps", t_i64(vec![], vec![steps.0])),
            ],
        )?;
        let mel = take_f(&mut o, "mel")?;
        let mut o = run_named(
            &mut self.vocoder,
            vec![("mel", t_f32(vec![1, nf, 128], mel)), ("f0", t_f32(vec![1, nf], f0))],
        )?;
        take_f(&mut o, "waveform")
    }
}

/// Recale la courbe de hauteur prédite sur les notes écrites : pour chaque note, l'écart médian
/// (sur le cœur de la note) est retiré, puis les décalages sont lissés aux transitions. Le
/// vibrato et les liaisons restent ceux de la voix ; seule la justesse moyenne est corrigée (le
/// modèle chante trop haut sous sa tessiture, p. ex. une basse sous do 3).
pub fn recenter_pitch(pred: &[f32], note_midi: &[f32], note_dur: &[i64]) -> Vec<f32> {
    let n = pred.len();
    let mut offset = vec![0.0f32; n];
    let mut start = 0usize;
    for (&m, &d) in note_midi.iter().zip(note_dur) {
        let d = d.max(0) as usize;
        let end = (start + d).min(n);
        if end > start {
            // Cœur de la note : on ignore le premier et le dernier quart (transitions).
            let a = start + (end - start) / 4;
            let b = (end - (end - start) / 4).max(a + 1).min(end);
            let mut devs: Vec<f32> = pred[a..b].iter().map(|p| p - m).collect();
            devs.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let med = devs[devs.len() / 2];
            for o in &mut offset[start..end] {
                *o = med;
            }
        }
        start = end;
    }
    // Lissage (moyenne glissante sur ±4 trames ≈ ±46 ms).
    let r = 4usize;
    (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
            let o = offset[a..b].iter().sum::<f32>() / (b - a) as f32;
            pred[i] - o
        })
        .collect()
}

/// Rapproche la courbe de hauteur des notes écrites : cible = notes en escalier adoucies aux
/// transitions (glissé d'environ 60 ms), puis seule une fraction `1 - steadiness` des écarts du
/// modèle (vibrato, dérives) est conservée.
pub fn steady_pitch(pred: &[f32], note_midi: &[f32], note_dur: &[i64], steadiness: f32) -> Vec<f32> {
    let n = pred.len();
    let mut step = Vec::with_capacity(n);
    for (&m, &d) in note_midi.iter().zip(note_dur) {
        for _ in 0..d.max(0) {
            step.push(m);
        }
    }
    step.resize(n, *note_midi.last().unwrap_or(&60.0));
    let r = 3usize;
    let k = steadiness.clamp(0.0, 1.0);
    (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
            let target = step[a..b].iter().sum::<f32>() / (b - a) as f32;
            target + (pred[i] - target) * (1.0 - k)
        })
        .collect()
}

pub fn write_wav(path: &Path, samples: &[f32]) -> Result<(), String> {
    let mut b = Vec::with_capacity(44 + samples.len() * 2);
    let data_len = (samples.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    b.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    fs::write(path, b).map_err(|e| e.to_string())
}

/// Rend une partie entière (mesures `[0, max_measures)`) dans un tampon mono 44,1 kHz.
/// Ajoute le rendu d'une phrase à sa place dans la piste (fondu court aux bords, sans clic).
pub fn mix_phrase_into(out: &mut Vec<f32>, ph: &Phrase, wave: &[f32]) {
    let start = ph.start_frame * HOP;
    if out.len() < start + wave.len() {
        out.resize(start + wave.len(), 0.0);
    }
    let fade = 256.min(wave.len() / 2);
    for (k, s) in wave.iter().enumerate() {
        let g = if k < fade {
            k as f32 / fade as f32
        } else if k + fade > wave.len() {
            (wave.len() - k) as f32 / fade as f32
        } else {
            1.0
        };
        out[start + k] += s * g;
    }
}

/// Rend une partie entière dans un tampon mono 44,1 kHz.
pub fn render_part(vb: &mut Voicebank, notes: &[SungNote], lang: &str, en_dict: &EnDict, steps: (i64, i64, i64)) -> Result<Vec<f32>, String> {
    let mut out: Vec<f32> = Vec::new();
    for ph in &build_phrases(notes, lang, en_dict) {
        let wave = vb.render_phrase(ph, lang, steps)?;
        mix_phrase_into(&mut out, ph, &wave);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hauteur (Hz) par autocorrélation normalisée sur une fenêtre centrée en `c`.
    fn estimate_f0(x: &[f32], c: usize, win: usize) -> Option<f64> {
        if c < win / 2 || c + win / 2 >= x.len() {
            return None;
        }
        let w = &x[c - win / 2..c + win / 2];
        let (min_lag, max_lag) = ((SAMPLE_RATE / 1000) as usize, (SAMPLE_RATE / 70) as usize);
        let half = win - max_lag;
        let corr = |lag: usize| -> f64 {
            let (mut num, mut e1, mut e2) = (0.0f64, 0.0f64, 0.0f64);
            for k in 0..half {
                let a = w[k] as f64;
                let b = w[k + lag] as f64;
                num += a * b;
                e1 += a * a;
                e2 += b * b;
            }
            num / (e1 * e2).sqrt().max(1e-12)
        };
        let vals: Vec<f64> = (min_lag..=max_lag).map(corr).collect();
        let best = vals.iter().cloned().fold(f64::MIN, f64::max);
        if best < 0.5 {
            return None;
        }
        // Premier pic proche du maximum (évite les erreurs d'octave vers le grave).
        let k = (1..vals.len() - 1).find(|&k| vals[k] >= 0.9 * best && vals[k] >= vals[k - 1] && vals[k] >= vals[k + 1])?;
        let (a, b, c2) = (vals[k - 1], vals[k], vals[k + 1]);
        let shift = 0.5 * (a - c2) / (a - 2.0 * b + c2).min(-1e-12);
        Some(SAMPLE_RATE as f64 / (min_lag as f64 + k as f64 + shift))
    }

    fn syl(words: &[&str]) -> Vec<Vec<String>> {
        g2p_fr_syllables(&words.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn french_words_become_singable_sounds() {
        assert_eq!(syl(&["je"]), vec![vec!["j", "ee"]]);
        assert_eq!(syl(&["suis"]), vec![vec!["s", "uy", "ih"]]);
        assert_eq!(syl(&["un"]), vec![vec!["in"]]);
        assert_eq!(syl(&["hom", "me"]), vec![vec!["oo"], vec!["m", "ee"]]);
        assert_eq!(syl(&["pois", "son"]), vec![vec!["p", "w", "ah"], vec!["s", "on"]]);
        assert_eq!(syl(&["sin", "ge"]), vec![vec!["s", "in"], vec!["j", "ee"]]);
        assert_eq!(syl(&["rond"]), vec![vec!["rx", "on"]]);
        assert_eq!(syl(&["mai", "son"]), vec![vec!["m", "ae"], vec!["z", "on"]]);
        assert_eq!(syl(&["j'suis"]), vec![vec!["j", "s", "uy", "ih"]]);
        assert_eq!(syl(&["ques", "tion"]), vec![vec!["k", "ae", "s"], vec!["t", "y", "on"]]);
        assert_eq!(syl(&["voi", "ture"]), vec![vec!["v", "w", "ah"], vec!["t", "uh", "rx"]]);
    }

    #[test]
    fn pitch_is_recentred_on_written_notes_keeping_vibrato() {
        // Note 1 : 40 trames chantées 0,7 demi-ton trop haut avec un vibrato ±0,2.
        let pred: Vec<f32> = (0..80)
            .map(|i| if i < 40 { 40.7 + 0.2 * (i as f32 * 0.8).sin() } else { 45.0 })
            .collect();
        let out = recenter_pitch(&pred, &[40.0, 45.0], &[40, 40]);
        let mean: f32 = out[10..30].iter().sum::<f32>() / 20.0;
        assert!((mean - 40.0).abs() < 0.1, "{mean}");
        // Le vibrato est conservé.
        let span = out[10..30].iter().cloned().fold(f32::MIN, f32::max) - out[10..30].iter().cloned().fold(f32::MAX, f32::min);
        assert!(span > 0.3);
        assert!((out[60] - 45.0).abs() < 1e-4);
    }

    #[test]
    fn stereo_mix_pans_and_normalises() {
        let mix = mix_stereo(&[(vec![1.0, 1.0], -1.0), (vec![0.5], 1.0)]);
        assert_eq!(mix.len(), 4);
        assert!((mix[0] - 0.9).abs() < 1e-4); // gauche = piste 1 seule, crête 0,9
        assert!(mix[1] > 0.0 && mix[1] < mix[0]); // droite = piste 2
        assert!(mix[3].abs() < 1e-4); // 2e échantillon : piste 1 à gauche seulement
    }

    #[test]
    fn words_split_by_the_lyrics_reader_are_glued_back() {
        let mut d = EnDict::new();
        for w in ["remember", "re", "the", "night"] {
            d.insert(w.into(), vec!["x".into()]);
        }
        let t = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // « re | mem | ber | the » → « remember » + « the ».
        let g = repair_split_words(&[(0, 0), (1, 1), (2, 2), (3, 3)], &t(&["re", "mem", "ber", "the"]), &d);
        assert_eq!(g, vec![(0, 2), (3, 3)]);
        // Mots déjà connus : inchangés.
        let g = repair_split_words(&[(0, 0), (1, 1)], &t(&["the", "night"]), &d);
        assert_eq!(g, vec![(0, 0), (1, 1)]);
    }

    #[test]
    fn steady_pitch_keeps_only_a_fraction_of_the_wobble() {
        let pred: Vec<f32> = (0..60).map(|i| 60.0 + 0.5 * (i as f32 * 0.7).sin()).collect();
        let out = steady_pitch(&pred, &[60.0], &[60], 0.8);
        let max_dev = out.iter().map(|p| (p - 60.0).abs()).fold(0.0f32, f32::max);
        assert!(max_dev <= 0.11, "{max_dev}");
        assert_eq!(steady_pitch(&pred, &[60.0], &[60], 0.0), pred);
    }

    #[test]
    fn voice_follows_the_section_name() {
        assert_eq!(gender_for_part_label("Soprano"), 0.0);
        assert_eq!(gender_for_part_label("Alto 1"), 0.0);
        assert!(gender_for_part_label("Ténor") > 0.0);
        assert_eq!(gender_for_part_label("Baryton"), 1.0);
        assert_eq!(gender_for_part_label("Basse"), 1.0);
        assert_eq!(part_label(r#"<score-part id="P2"><part-name>Alto</part-name></score-part>"#, "P2"), "Alto");
    }

    #[test]
    fn english_words_are_split_over_their_notes() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut d = EnDict::new();
        d.insert("remember".into(), vec!["r", "ih", "m", "eh", "m", "b", "er"].into_iter().map(String::from).collect());
        d.insert("changing".into(), vec!["ch", "ey", "n", "jh", "ih", "ng"].into_iter().map(String::from).collect());
        assert_eq!(
            g2p_en_syllables(&s(&["re", "mem", "ber"]), &d),
            vec![s(&["r", "ih"]), s(&["m", "eh"]), s(&["m", "b", "er"])]
        );
        // Moins de voyelles que de notes : la note en trop prolonge la syllabe précédente.
        d.insert("love".into(), s(&["l", "ah", "v"]));
        assert_eq!(g2p_en_syllables(&s(&["lo", "ve"]), &d), vec![s(&["l", "ah", "v"]), Vec::<String>::new()]);
        // « changin' » → prononciation de « changing » avec « n » final.
        assert_eq!(g2p_en_syllables(&s(&["chan", "gin'"]), &d), vec![s(&["ch", "ey"]), s(&["n", "jh", "ih", "n"])]);
    }

    /// Diagnostic manuel : lignes chantées de chaque pupitre d'un MusicXML (`DIVISI_XML=…`).
    #[test]
    #[ignore]
    fn probe_divisi_lines() {
        let xml = std::fs::read_to_string(std::env::var("DIVISI_XML").unwrap()).unwrap();
        for id in ["P1", "P2", "P3", "P4", "P5"] {
            let lines = extract_part_lines(&xml, id, 60.0, usize::MAX);
            let counts: Vec<usize> = lines.iter().map(|l| l.iter().filter(|n| n.midi.is_some()).count()).collect();
            let differ = if lines.len() == 2 {
                lines[0].iter().filter(|a| a.midi.is_some() && !lines[1].iter().any(|b| b.midi == a.midi && (b.start_sec - a.start_sec).abs() < 1e-6)).count()
            } else {
                0
            };
            println!("{id} : {} ligne(s), notes {:?}, notes différentes en haut {}", lines.len(), counts, differ);
            let one_end = extract_part_notes(&xml, id, 60.0, usize::MAX).last().map(|n| n.start_sec + n.dur_sec).unwrap_or(0.0);
            for l in &lines {
                let overlaps = l.windows(2).filter(|w| w[0].start_sec + w[0].dur_sec > w[1].start_sec + 1e-6).count();
                println!("   chevauchements {overlaps}, fin {:.2} (ligne seule {:.2})", l.last().map(|n| n.start_sec + n.dur_sec).unwrap_or(0.0), one_end);
            }
        }
    }

    #[test]
    fn divisi_part_is_sung_as_two_lines() {
        let n = |step: &str, oct: u8, dur: u8, extra: &str| {
            format!("<note>{extra}<pitch><step>{step}</step><octave>{oct}</octave></pitch><duration>{dur}</duration><voice>1</voice></note>")
        };
        let lyr = |t: &str| format!("<lyric number=\"1\"><syllabic>single</syllabic><text>{t}</text></lyric>");
        // Accord do-mi (« la ») puis sol seul (« li ») : deux lignes, le sol chanté par les deux.
        let chord = format!(
            r#"<part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes>{}{}{}</measure></part>"#,
            n("C", 5, 1, "").replace("</note>", &format!("{}</note>", lyr("la"))),
            n("E", 5, 1, "<chord/>"),
            n("G", 4, 1, "").replace("</note>", &format!("{}</note>", lyr("li"))),
        );
        let lines = extract_part_lines(&chord, "P1", 60.0, 10);
        assert_eq!(lines.len(), 2);
        let pitches = |l: &Vec<SungNote>| l.iter().filter_map(|x| x.midi).collect::<Vec<_>>();
        assert_eq!(pitches(&lines[0]), vec![76.0, 67.0]);
        assert_eq!(pitches(&lines[1]), vec![72.0, 67.0]);
        assert_eq!(lines[1][0].lyric.as_ref().map(|l| l.0.as_str()), Some("la"));

        // Deux voix : la (« do ») puis silence en voix 1 ; fa puis ré en voix 2. La voix 1 reprend
        // le ré pendant son silence ; le fa de la voix 2 prend la parole « do ».
        let v2 = |step: &str, oct: u8| {
            format!("<note><pitch><step>{step}</step><octave>{oct}</octave></pitch><duration>1</duration><voice>2</voice></note>")
        };
        let two = format!(
            r#"<part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes>{}<note><rest/><duration>1</duration><voice>1</voice></note><backup><duration>2</duration></backup>{}{}</measure></part>"#,
            n("A", 4, 1, "").replace("</note>", &format!("{}</note>", lyr("do"))),
            v2("F", 4),
            v2("D", 4),
        );
        let lines = extract_part_lines(&two, "P1", 60.0, 10);
        assert_eq!(pitches(&lines[0]), vec![69.0, 62.0]);
        assert_eq!(pitches(&lines[1]), vec![65.0, 62.0]);
        assert_eq!(lines[1][0].lyric.as_ref().map(|l| l.0.as_str()), Some("do"));
        assert!((lines[0][1].start_sec - 1.0).abs() < 1e-9);

        // Note d'accord tenue plus longtemps que la mélodie (la. puis sol sol la, avec un ré tenu
        // toute la mesure) : coupée à l'attaque suivante, aucune ligne ne se chevauche et la
        // mesure garde sa longueur.
        let held = format!(
            r#"<part id="P1"><measure number="1"><attributes><divisions>2</divisions></attributes>{}{}{}{}{}</measure><measure number="2">{}</measure></part>"#,
            n("A", 4, 3, ""),
            n("D", 4, 8, "<chord/>"),
            n("G", 4, 1, ""),
            n("G", 4, 2, ""),
            n("A", 4, 2, ""),
            n("C", 5, 8, ""),
        );
        for line in extract_part_lines(&held, "P1", 60.0, 10) {
            assert!(line.windows(2).all(|w| w[0].start_sec + w[0].dur_sec <= w[1].start_sec + 1e-9));
            let last = line.last().unwrap();
            assert!((last.start_sec - 4.0).abs() < 1e-9, "{line:?}");
            assert!((line[0].dur_sec - 1.5).abs() < 1e-9);
        }

        // Une note à la fois : une seule ligne, comme avant.
        let single = format!(
            r#"<part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes>{}{}</measure></part>"#,
            n("C", 5, 1, ""),
            n("D", 5, 1, ""),
        );
        assert_eq!(extract_part_lines(&single, "P1", 60.0, 10).len(), 1);
    }

    #[test]
    fn tied_note_across_barline_is_sung_as_one_note() {
        let xml = r#"<score-partwise><part-list><score-part id="P1"><part-name>S</part-name></score-part></part-list><part id="P1">
<measure number="1"><attributes><divisions>1</divisions></attributes>
<note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><voice>1</voice><type>half</type><lyric><syllabic>single</syllabic><text>la</text></lyric></note>
<note><pitch><step>D</step><octave>4</octave></pitch><duration>2</duration><tie type="start"/><voice>1</voice><type>half</type><lyric><syllabic>single</syllabic><text>mi</text></lyric></note></measure>
<measure number="2"><note><pitch><step>D</step><octave>4</octave></pitch><duration>2</duration><tie type="stop"/><voice>1</voice><type>half</type></note>
<note><pitch><step>E</step><octave>4</octave></pitch><duration>2</duration><voice>1</voice><type>half</type><lyric><syllabic>single</syllabic><text>do</text></lyric></note></measure></part></score-partwise>"#;
        let notes = extract_part_notes(xml, "P1", 60.0, usize::MAX);
        assert!(notes[2].tied);
        let phrases = build_phrases(&notes, "fr", &EnDict::new());
        let syls: Vec<&Syllable> = phrases.iter().flat_map(|p| p.syllables.iter()).collect();
        assert_eq!(syls.len(), 3);
        // « mi » : une seule note, tenue 2 + 2 temps (4 s à 60 à la noire).
        assert_eq!(syls[1].notes.len(), 1, "la note liée doit prolonger la précédente : {:?}", syls[1].notes);
        let frames = syls[1].notes[0].1 as f64 / fps();
        assert!((frames - 4.0).abs() < 0.05, "durée tenue : {frames}");
    }

    #[test]
    fn part_notes_keep_lyrics_and_melismas() {
        let xml = r#"<part id="P1"><measure number="1"><attributes><divisions>2</divisions></attributes>
<note><pitch><step>A</step><octave>4</octave></pitch><duration>2</duration><voice>1</voice><lyric number="1"><syllabic>begin</syllabic><text>hom</text></lyric></note>
<note><pitch><step>B</step><alter>-1</alter><octave>4</octave></pitch><duration>2</duration><voice>1</voice></note>
<note><rest/><duration>2</duration><voice>1</voice></note>
<backup><duration>6</duration></backup>
<note><pitch><step>C</step><octave>3</octave></pitch><duration>6</duration><voice>2</voice></note>
<note><pitch><step>C</step><octave>5</octave></pitch><duration>2</duration><voice>1</voice><lyric number="1"><syllabic>end</syllabic><text>me</text></lyric></note>
</measure></part>"#;
        let notes = extract_part_notes(xml, "P1", 60.0, 10);
        assert_eq!(notes.len(), 4);
        assert_eq!(notes[0].midi, Some(69.0));
        assert_eq!(notes[1].midi, Some(70.0));
        assert!(notes[1].lyric.is_none());
        assert_eq!(notes[2].midi, None);
        assert_eq!(notes[3].midi, Some(72.0));
        assert!((notes[3].start_sec - 3.0).abs() < 1e-9);
        assert_eq!(notes[3].lyric.as_ref().unwrap().0, "me");
    }

    /// Justesse d'un rendu : (% du temps des notes à ±20 cents, % des notes tenues à ±50 cents
    /// au milieu). `offset` = décalage (s) du début de la partition dans le fichier.
    fn pitch_report(wave: &[f32], notes: &[SungNote], offset: f64) -> (f64, f64) {
        let (mut ok_t, mut all_t) = (0usize, 0usize);
        let (mut ok_n, mut all_n) = (0usize, 0usize);
        for n in notes.iter().filter(|n| n.midi.is_some() && n.dur_sec >= 0.25) {
            let m = n.midi.unwrap() as f64;
            let cents = |t: f64, win: usize| {
                estimate_f0(wave, ((t + offset) * SAMPLE_RATE as f64) as usize, win).map(|f| (69.0 + 12.0 * (f / 440.0).log2() - m) * 100.0)
            };
            let mut t = n.start_sec + 0.08;
            while t < n.start_sec + n.dur_sec - 0.05 {
                if let Some(c) = cents(t, 2048) {
                    all_t += 1;
                    ok_t += (c.abs() <= 20.0) as usize;
                }
                t += 0.02;
            }
            if n.dur_sec >= 0.3 {
                if let Some(c) = cents(n.start_sec + n.dur_sec * 0.6, 4096) {
                    all_n += 1;
                    ok_n += (c.abs() < 50.0) as usize;
                }
            }
        }
        (100.0 * ok_t as f64 / all_t.max(1) as f64, 100.0 * ok_n as f64 / all_n.max(1) as f64)
    }

    /// `SINGING_XML`, `SINGING_PART`, `SINGING_BPM`, `SINGING_WAV` (liste séparée par des virgules),
    /// `SINGING_OFFSET` (s).
    #[test]
    #[ignore]
    fn measure_wav_pitch() {
        let xml = fs::read_to_string(std::env::var("SINGING_XML").expect("SINGING_XML")).unwrap();
        let part = std::env::var("SINGING_PART").unwrap_or_else(|_| "P1".into());
        let bpm: f64 = std::env::var("SINGING_BPM").ok().and_then(|v| v.parse().ok()).unwrap_or(90.0);
        let offset: f64 = std::env::var("SINGING_OFFSET").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let notes = extract_part_notes(&xml, &part, bpm, usize::MAX);
        for w in std::env::var("SINGING_WAV").expect("SINGING_WAV").split(',') {
            let wave = read_wav_mono(Path::new(w)).unwrap();
            let (t, n) = pitch_report(&wave, &notes, offset);
            println!("{:>5.1} % du temps à ±20 c | {:>5.1} % des notes à ±50 c | {}", t, n, Path::new(w).file_name().unwrap().to_string_lossy());
        }
    }

    /// Banc d'essai : `SINGING_VB_DIR`, `SINGING_XML`, `SINGING_PART`, `SINGING_BPM`,
    /// `SINGING_MEASURES`, `SINGING_OUT`.
    #[test]
    #[ignore]
    fn render_part_to_wav() {
        let vb_dir = PathBuf::from(std::env::var("SINGING_VB_DIR").expect("SINGING_VB_DIR"));
        let xml = fs::read_to_string(std::env::var("SINGING_XML").expect("SINGING_XML")).unwrap();
        let part = std::env::var("SINGING_PART").unwrap_or_else(|_| "P1".into());
        let bpm: f64 = std::env::var("SINGING_BPM").ok().and_then(|v| v.parse().ok()).unwrap_or(90.0);
        let measures: usize = std::env::var("SINGING_MEASURES").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
        let out = PathBuf::from(std::env::var("SINGING_OUT").unwrap_or_else(|_| "chant.wav".into()));

        let lang = std::env::var("SINGING_LANG").unwrap_or_else(|_| "fr".into());
        let en_dict = match std::env::var("SINGING_CMUDICT") {
            Ok(p) => load_cmudict(Path::new(&p)).unwrap(),
            Err(_) => EnDict::new(),
        };
        let mut notes = extract_part_notes(&xml, &part, bpm, measures);
        // Partie sans paroles : chantée sur « lou » / « loo ».
        if notes.iter().all(|n| n.lyric.is_none()) {
            let syl = if lang == "en" { "loo" } else { "lou" };
            for n in notes.iter_mut().filter(|n| n.midi.is_some()) {
                n.lyric = Some((syl.to_string(), "single".to_string()));
            }
        }
        let phrases = build_phrases(&notes, &lang, &en_dict);
        for p in &phrases {
            let line: Vec<String> = p.syllables.iter().map(|s| s.phonemes.join(" ")).collect();
            println!("[{:.2}s] {}", p.start_frame as f64 / fps(), line.join(" | "));
        }
        let t = std::time::Instant::now();
        let mut vb = Voicebank::load(&vb_dir, std::env::var("SINGING_COLOR").ok().as_deref()).unwrap();
        let label = part_label(&xml, &part);
        vb.gender = std::env::var("SINGING_GENDER").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| gender_for_part_label(&label));
        if let Some(k) = std::env::var("SINGING_STEADY").ok().and_then(|v| v.parse().ok()) {
            vb.steadiness = k;
        }
        if let Some(e) = std::env::var("SINGING_EXPR").ok().and_then(|v| v.parse().ok()) {
            vb.expressiveness = e;
        }
        println!("pupitre « {label} » → timbre {}", if vb.gender > 0.0 { format!("homme ({:.1})", vb.gender) } else { "femme".into() });
        println!("chargement : {:.1}s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        let wave = render_part(&mut vb, &notes, &lang, &en_dict, (20, 40, 10)).unwrap();
        println!(
            "rendu : {:.1}s pour {:.1}s de chant",
            t.elapsed().as_secs_f32(),
            wave.len() as f32 / SAMPLE_RATE as f32
        );
        write_wav(&out, &wave).unwrap();

        // Contrôle de justesse : hauteur mesurée au milieu des notes tenues vs note écrite.
        let mut devs: Vec<f64> = Vec::new();
        for n in notes.iter().filter(|n| n.midi.is_some() && n.dur_sec >= 0.3) {
            let c = ((n.start_sec + n.dur_sec * 0.6) * SAMPLE_RATE as f64) as usize;
            if let Some(f) = estimate_f0(&wave, c, 4096) {
                let m = 69.0 + 12.0 * (f / 440.0).log2();
                devs.push((m - n.midi.unwrap() as f64) * 100.0);
            }
        }
        let lo = notes.iter().filter_map(|n| n.midi).fold(f32::MAX, f32::min);
        let hi = notes.iter().filter_map(|n| n.midi).fold(f32::MIN, f32::max);
        let octave_err = devs.iter().filter(|d| (d.abs() - 1200.0).abs() < 100.0).count();
        let mut sorted = devs.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("tessiture midi {lo}–{hi} ; écarts (cents) : {:?} ; erreurs d'octave {octave_err}", sorted.iter().map(|d| d.round() as i64).collect::<Vec<_>>());
        let (mut ok_t, mut all_t) = (0usize, 0usize);
        for n in notes.iter().filter(|n| n.midi.is_some() && n.dur_sec >= 0.25) {
            let (a, b) = (n.start_sec + 0.08, n.start_sec + n.dur_sec - 0.05);
            let mut t = a;
            while t < b {
                if let Some(f) = estimate_f0(&wave, (t * SAMPLE_RATE as f64) as usize, 2048) {
                    all_t += 1;
                    let c = (69.0 + 12.0 * (f / 440.0).log2() - n.midi.unwrap() as f64) * 100.0;
                    if c.abs() <= 20.0 {
                        ok_t += 1;
                    }
                }
                t += 0.02;
            }
        }
        println!("stabilité : {:.0} % du temps des notes à moins de 20 cents", 100.0 * ok_t as f64 / all_t.max(1) as f64);
        devs.sort_by(|a, b| a.abs().partial_cmp(&b.abs()).unwrap());
        let within = devs.iter().filter(|d| d.abs() < 50.0).count();
        println!(
            "justesse : {}/{} notes tenues à moins d'un quart de ton ; écart médian {:.0} cents",
            within,
            devs.len(),
            devs.get(devs.len() / 2).copied().unwrap_or(0.0).abs()
        );
        println!("écrit : {}", out.display());
    }
}

/// Mixe des pistes mono en stéréo (panoramique par piste, -1 = gauche … 1 = droite) et ramène la
/// crête à 0,9. Renvoie les échantillons entrelacés G/D.
pub fn mix_stereo(tracks: &[(Vec<f32>, f32)]) -> Vec<f32> {
    let len = tracks.iter().map(|(t, _)| t.len()).max().unwrap_or(0);
    let mut out = vec![0.0f32; len * 2];
    for (t, pan) in tracks {
        let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        let (gl, gr) = (a.cos(), a.sin());
        for (i, s) in t.iter().enumerate() {
            out[2 * i] += s * gl;
            out[2 * i + 1] += s * gr;
        }
    }
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 0.0 {
        let g = 0.9 / peak;
        out.iter_mut().for_each(|s| *s *= g);
    }
    out
}

pub fn write_wav_stereo(path: &Path, interleaved: &[f32]) -> Result<(), String> {
    let mut b = Vec::with_capacity(44 + interleaved.len() * 2);
    let data_len = (interleaved.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    b.extend_from_slice(&(SAMPLE_RATE * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in interleaved {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    fs::write(path, b).map_err(|e| e.to_string())
}

#[cfg(test)]
mod choir_mix {
    use super::*;

    /// Banc d'essai : toutes les parties d'un MusicXML chantées et mixées.
    /// `SINGING_VB_DIR`, `SINGING_XML`, `SINGING_BPM`, `SINGING_LANG`, `SINGING_CMUDICT`,
    /// `SINGING_MEASURES` (défaut : tout), `SINGING_OUT` (préfixe des fichiers).
    #[test]
    #[ignore]
    fn render_choir_mix() {
        let vb_dir = PathBuf::from(std::env::var("SINGING_VB_DIR").expect("SINGING_VB_DIR"));
        let xml = fs::read_to_string(std::env::var("SINGING_XML").expect("SINGING_XML")).unwrap();
        let bpm: f64 = std::env::var("SINGING_BPM").ok().and_then(|v| v.parse().ok()).unwrap_or(90.0);
        let measures: usize = std::env::var("SINGING_MEASURES").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
        let prefix = std::env::var("SINGING_OUT").unwrap_or_else(|_| "choeur".into());
        let lang = std::env::var("SINGING_LANG").unwrap_or_else(|_| "fr".into());
        let en_dict = match std::env::var("SINGING_CMUDICT") {
            Ok(p) => load_cmudict(Path::new(&p)).unwrap(),
            Err(_) => EnDict::new(),
        };
        let mut vb = Voicebank::load(&vb_dir, std::env::var("SINGING_COLOR").ok().as_deref()).unwrap();
        let ids: Vec<String> = blocks(&xml, "score-part")
            .iter()
            .filter_map(|b| {
                let i = b.find("id=\"")? + 4;
                Some(b[i..i + b[i..].find('"')?].to_string())
            })
            .collect();
        let n = ids.len().max(1);
        let mut tracks = Vec::new();
        let total = std::time::Instant::now();
        for (k, id) in ids.iter().enumerate() {
            let label = part_label(&xml, id);
            let mut notes = extract_part_notes(&xml, id, bpm, measures);
            if notes.iter().all(|x| x.lyric.is_none()) {
                let syl = if lang == "en" { "loo" } else { "lou" };
                for x in notes.iter_mut().filter(|x| x.midi.is_some()) {
                    x.lyric = Some((syl.to_string(), "single".to_string()));
                }
            }
            vb.gender = gender_for_part_label(&label);
            let t = std::time::Instant::now();
            let wave = render_part(&mut vb, &notes, &lang, &en_dict, (20, 40, 10)).unwrap();
            println!(
                "{label} ({}) : {:.0}s de chant en {:.0}s",
                if vb.gender > 0.0 { "homme" } else { "femme" },
                wave.len() as f32 / SAMPLE_RATE as f32,
                t.elapsed().as_secs_f32()
            );
            let stem = format!("{prefix}-{}.wav", label.to_lowercase().replace(' ', "-"));
            write_wav(Path::new(&stem), &wave).unwrap();
            // Panoramique doux : premier pupitre à gauche, dernier à droite.
            let pan = if n > 1 { -0.5 + k as f32 / (n - 1) as f32 } else { 0.0 };
            tracks.push((wave, pan));
        }
        let mix = mix_stereo(&tracks);
        let out = format!("{prefix}-choeur.wav");
        write_wav_stereo(Path::new(&out), &mix).unwrap();
        println!("mixage : {out} ({:.0}s, calcul total {:.0}s)", mix.len() as f32 / 2.0 / SAMPLE_RATE as f32, total.elapsed().as_secs_f32());
    }
}

/// Partition au format `ustx SCORE.json` d'OpenUtau.Cli pour une partie : un mot par note de
/// début de mot ; les mots de plusieurs syllabes reçoivent leurs sons syllabe par syllabe
/// (`texte[s o n s]`), les mélismes et notes liées deviennent `+`.
pub fn openutau_score_json(notes: &[SungNote], bpm: f64, lang: &str, en_dict: &EnDict, singer: &str, phonemizer: &str, genc: f32, name: &str) -> serde_json::Value {
    let ticks = |sec: f64| -> i64 { (sec * bpm / 60.0 * 480.0).round() as i64 };
    let start = 1920i64;
    // Regroupe les syllabes en mots (même logique que build_phrases), sur toute la partie.
    let sung: Vec<usize> = notes.iter().enumerate().filter(|(_, n)| n.midi.is_some()).map(|(i, _)| i).collect();
    let mut lyric_of: HashMap<usize, String> = HashMap::new();
    let lyr_idx: Vec<usize> = sung.iter().copied().filter(|&i| notes[i].lyric.is_some()).collect();
    let texts: Vec<String> = lyr_idx
        .iter()
        .map(|&i| notes[i].lyric.as_ref().unwrap().0.replace('ﬁ', "fi").replace('ﬂ', "fl").replace('-', "").trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_string())
        .collect();
    let syl: Vec<String> = lyr_idx.iter().map(|&i| notes[i].lyric.as_ref().unwrap().1.clone()).collect();
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut k = 0;
    while k < lyr_idx.len() {
        let mut j = k;
        if matches!(syl[k].as_str(), "begin" | "middle") || notes[lyr_idx[k]].lyric.as_ref().unwrap().0.ends_with('-') {
            while j + 1 < lyr_idx.len() && !matches!(syl[j + 1].as_str(), "begin" | "single") {
                j += 1;
                if syl[j] == "end" {
                    break;
                }
            }
        }
        groups.push((k, j));
        k = j + 1;
    }
    if lang == "en" && !en_dict.is_empty() {
        groups = repair_split_words(&groups, &texts, en_dict);
    }
    for &(a, b) in &groups {
        let word: String = texts[a..=b].concat();
        if a == b {
            lyric_of.insert(lyr_idx[a], if word.is_empty() { "oo".into() } else { word });
        } else {
            let per = g2p_en_syllables(&texts[a..=b].to_vec(), en_dict);
            for (n, phs) in (a..=b).zip(per) {
                let l = if phs.is_empty() { "+".to_string() } else { format!("{}[{}]", texts[n], phs.join(" ")) };
                lyric_of.insert(lyr_idx[n], l);
            }
        }
    }
    let mut out_notes = Vec::new();
    let mut prev_end: Option<i64> = None;
    for &i in &sung {
        let n = &notes[i];
        // « + » seulement si la note touche la précédente (sinon début de phrase : « oo »).
        let touches = prev_end == Some(ticks(n.start_sec));
        prev_end = Some(ticks(n.start_sec + n.dur_sec));
        let lyric = match lyric_of.get(&i) {
            Some(l) if l == "+" && !touches => "oo".to_string(),
            Some(l) => l.clone(),
            None if touches => "+".to_string(),
            None => "oo".to_string(),
        };
        out_notes.push(serde_json::json!({
            "lyric": lyric,
            "tone": n.midi.unwrap().round() as i64,
            "duration": ticks(n.start_sec + n.dur_sec) - ticks(n.start_sec),
            "position": start + ticks(n.start_sec),
        }));
    }
    let mut score = serde_json::json!({
        "name": name, "bpm": bpm, "time_signature": [4, 4], "start": start,
        "singer": singer, "phonemizer": phonemizer, "notes": out_notes,
    });
    if genc != 0.0 {
        score["curves"] = serde_json::json!({ "genc": genc });
    }
    score
}

#[cfg(test)]
mod openutau_export {
    use super::*;

    /// `SINGING_XML`, `SINGING_BPM`, `SINGING_CMUDICT`, `SINGING_OUT` (préfixe des .json).
    #[test]
    #[ignore]
    fn export_openutau_scores() {
        let xml = fs::read_to_string(std::env::var("SINGING_XML").expect("SINGING_XML")).unwrap();
        let bpm: f64 = std::env::var("SINGING_BPM").ok().and_then(|v| v.parse().ok()).unwrap_or(90.0);
        let prefix = std::env::var("SINGING_OUT").unwrap_or_else(|_| "score".into());
        let en_dict = load_cmudict(Path::new(&std::env::var("SINGING_CMUDICT").expect("SINGING_CMUDICT"))).unwrap();
        for b in blocks(&xml, "score-part") {
            let Some(i) = b.find("id=\"").map(|i| i + 4) else { continue };
            let id = &b[i..i + b[i..].find('"').unwrap()];
            let label = part_label(&xml, id);
            let mut notes = extract_part_notes(&xml, id, bpm, usize::MAX);
            if notes.iter().all(|x| x.lyric.is_none()) {
                for x in notes.iter_mut().filter(|x| x.midi.is_some()) {
                    x.lyric = Some(("loo".into(), "single".into()));
                }
            }
            let genc = gender_for_part_label(&label) * 100.0;
            let json = openutau_score_json(&notes, bpm, "en", &en_dict, "Chiaki", "OpenUtau.Core.DiffSinger.DiffSingerEnglishPhonemizer", genc, &label);
            let path = format!("{prefix}-{}.json", label.to_lowercase().replace(' ', "-"));
            fs::write(&path, serde_json::to_string_pretty(&json).unwrap()).unwrap();
            println!("{label} : {} notes, genc {genc} → {path}", json["notes"].as_array().unwrap().len());
        }
    }
}

/// Lit un WAV PCM 16 bits mono (ou la voie gauche d'un stéréo).
pub fn read_wav_mono(path: &Path) -> Result<Vec<f32>, String> {
    let b = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut pos = 12;
    let mut channels = 1usize;
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let len = u32::from_le_bytes([b[pos + 4], b[pos + 5], b[pos + 6], b[pos + 7]]) as usize;
        let body = &b[pos + 8..(pos + 8 + len).min(b.len())];
        if id == b"fmt " {
            channels = u16::from_le_bytes([body[2], body[3]]) as usize;
        } else if id == b"data" {
            return Ok(body
                .chunks_exact(2 * channels)
                .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
                .collect());
        }
        pos += 8 + len + (len & 1);
    }
    Err("WAV sans données".into())
}

#[cfg(test)]
mod wav_mix {
    use super::*;

    /// `MIX_IN` = fichiers WAV mono séparés par des virgules (ordre = gauche → droite), `MIX_OUT`.
    #[test]
    #[ignore]
    fn mix_wav_files() {
        let ins: Vec<String> = std::env::var("MIX_IN").expect("MIX_IN").split(',').map(String::from).collect();
        let n = ins.len().max(1);
        let tracks: Vec<(Vec<f32>, f32)> = ins
            .iter()
            .enumerate()
            .map(|(k, p)| (read_wav_mono(Path::new(p)).unwrap(), if n > 1 { -0.5 + k as f32 / (n - 1) as f32 } else { 0.0 }))
            .collect();
        let out = std::env::var("MIX_OUT").expect("MIX_OUT");
        write_wav_stereo(Path::new(&out), &mix_stereo(&tracks)).unwrap();
        println!("mixage : {out}");
    }
}

#[cfg(test)]
mod vowel_probe {
    use super::*;

    /// Enveloppe LPC (ordre 12, signal ramené à 11 025 Hz) → deux premiers formants.
    fn formants(x: &[f32]) -> (f64, f64) {
        let y: Vec<f64> = x.chunks_exact(4).map(|c| c.iter().map(|&v| v as f64).sum::<f64>() / 4.0).collect();
        let sr = SAMPLE_RATE as f64 / 4.0;
        let n = y.len();
        let w: Vec<f64> = (0..n)
            .map(|i| {
                let pre = if i > 0 { y[i] - 0.63 * y[i - 1] } else { y[i] };
                pre * (0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos())
            })
            .collect();
        let p = 12;
        let r: Vec<f64> = (0..=p).map(|l| (0..n - l).map(|i| w[i] * w[i + l]).sum()).collect();
        // Levinson-Durbin.
        let mut a = vec![0.0f64; p + 1];
        a[0] = 1.0;
        let mut e = r[0];
        for i in 1..=p {
            let mut acc = r[i];
            for j in 1..i {
                acc += a[j] * r[i - j];
            }
            let k = -acc / e;
            let prev = a.clone();
            for j in 1..i {
                a[j] = prev[j] + k * prev[i - j];
            }
            a[i] = k;
            e *= 1.0 - k * k;
        }
        let spec = |f: f64| -> f64 {
            let wv = 2.0 * std::f64::consts::PI * f / sr;
            let (mut re, mut im) = (0.0, 0.0);
            for (k, ak) in a.iter().enumerate() {
                re += ak * (wv * k as f64).cos();
                im -= ak * (wv * k as f64).sin();
            }
            1.0 / (re * re + im * im)
        };
        let fs: Vec<f64> = (150..4000).step_by(10).map(|f| f as f64).collect();
        let v: Vec<f64> = fs.iter().map(|&f| spec(f)).collect();
        let peaks: Vec<f64> = (1..v.len() - 1).filter(|&k| v[k] > v[k - 1] && v[k] > v[k + 1]).map(|k| fs[k]).collect();
        (peaks.first().copied().unwrap_or(0.0), peaks.get(1).copied().unwrap_or(0.0))
    }

    #[test]
    #[ignore]
    fn probe_french_vowels() {
        let vb_dir = PathBuf::from(std::env::var("SINGING_VB_DIR").expect("SINGING_VB_DIR"));
        let mut vb = Voicebank::load(&vb_dir, std::env::var("SINGING_COLOR").ok().as_deref()).unwrap();
        for v in FR_VOWELS {
            let phrase = Phrase {
                start_frame: 0,
                head_frames: 20,
                tail_frames: 10,
                syllables: vec![Syllable { phonemes: vec![v.to_string()], notes: vec![(55.0, 120)] }],
                breath: false,
            };
            let wave = vb.render_phrase(&phrase, "fr", (20, 40, 10)).unwrap();
            let mid = (20 + 60) * HOP;
            let (f1, f2) = formants(&wave[mid - 2048..mid + 2048]);
            println!("{v:>3}  F1 {f1:>5.0}  F2 {f2:>5.0}");
        }
    }
}

#[cfg(test)]
mod model_probe {
    use ort::session::Session;

    /// `PROBE_ONNX` = liste de fichiers .onnx séparés par des virgules.
    #[test]
    #[ignore]
    fn probe_any_models() {
        let env = crate::homr_onnx::get_ort_env().unwrap();
        for f in std::env::var("PROBE_ONNX").unwrap().split(',') {
            let s = Session::builder(&env).unwrap().commit_from_file(f).unwrap();
            println!("=== {f}");
            for i in s.inputs() {
                println!("  in  {} : {:?}", i.name(), i.dtype());
            }
            for o in s.outputs() {
                println!("  out {} : {:?}", o.name(), o.dtype());
            }
        }
    }
}
