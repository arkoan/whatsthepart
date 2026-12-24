//! Paroles : extraction depuis la couche texte vectorielle des PDF numériques et placement
//! syllabe par syllabe sous les notes du MusicXML reconnu.
//!
//! Principes :
//! - **Aucun dictionnaire** : le texte est repris tel qu'imprimé. Seuls les tirets de coupe
//!   (`glo- ri- a`, ou dessinés en trait comme dans MuseScore) et les traits de prolongation
//!   (`a___`) sont convertis en `<syllabic>` / `<extend/>`. Apostrophes, élisions (`‿`),
//!   ponctuation et traits d'union internes (`peut-être`) sont conservés à l'identique.
//! - **Placement géométrique** : chaque syllabe est associée à la tête de note la plus proche
//!   (alignement monotone par programmation dynamique), d'après la position réelle des têtes
//!   détectées sur le raster, avec repli sur une estimation rythmique de l'espacement.

use std::collections::HashMap;

use crate::models::{OmrMeasureLocation, OmrMeasureMap};
use crate::omr::{
    detect_filled_noteheads_in_span, detect_hollow_half_noteheads_in_span,
    detect_whole_noteheads_in_span, extract_stream_text_spans, DetectedStaff, RasterizedPage,
};

/// Mot de texte de la page (hors polices musicales), en pixels raster.
#[derive(Debug, Clone)]
pub struct PageTextToken {
    pub text: String,
    /// Bord gauche du mot.
    pub x: f32,
    pub width: f32,
    /// Ligne de base.
    pub baseline: f32,
    /// Corps de la police.
    pub font_px: f32,
    pub is_italic: bool,
    /// Mot lu sur une image scannée (et non extrait du texte du PDF).
    pub from_scan: bool,
}

/// Bilan de l'import des paroles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LyricsImportReport {
    pub syllables_placed: usize,
    pub parts_with_lyrics: usize,
    pub max_verses: u8,
}

/// Extrait les mots positionnés de la couche texte d'une page PDF, convertis en pixels raster.
pub fn extract_page_text_tokens(
    page: &hayro::hayro_syntax::page::Page<'_>,
    img_width: u32,
    img_height: u32,
) -> Vec<PageTextToken> {
    let (page_w, page_h) = page.base_dimensions();
    if page_w <= 1.0 || page_h <= 1.0 || img_width == 0 || img_height == 0 {
        return Vec::new();
    }
    let mut spans = Vec::new();
    if let Some(stream) = page.page_stream() {
        extract_stream_text_spans(
            stream,
            page.resources(),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            page_h,
            0,
            &mut spans,
        );
    }
    let sx = img_width as f32 / page_w;
    let sy = img_height as f32 / page_h;
    let mut tokens = Vec::new();
    for sp in spans.iter().filter(|sp| !sp.is_music_font) {
        for piece in &sp.pieces {
            // Les glyphes SMuFL (zone privée Unicode) sont des symboles musicaux, jamais des paroles.
            let text: String = piece
                .text
                .chars()
                .filter(|c| !(0xE000..=0xF8FF).contains(&(*c as u32)))
                .collect();
            if text.trim().is_empty() {
                continue;
            }
            tokens.push(PageTextToken {
                text,
                x: piece.x * sx,
                width: piece.width * sx,
                baseline: sp.y_from_top * sy,
                font_px: sp.font_size * sy,
                is_italic: sp.is_italic,
                from_scan: false,
            });
        }
    }
    tokens
}

// ============================================================================
// Syllabes et lignes de paroles sous une portée
// ============================================================================

#[derive(Debug, Clone)]
struct Syllable {
    text: String,
    left: f32,
    width: f32,
    hyphen_after: bool,
    extend: bool,
}

impl Syllable {
    fn right(&self) -> f32 {
        self.left + self.width
    }
    fn center(&self) -> f32 {
        self.left + self.width * 0.5
    }
}

#[derive(Debug, Clone)]
struct LyricLine {
    baseline: f32,
    font_px: f32,
    syllables: Vec<Syllable>,
}

fn is_hyphen_char(c: char) -> bool {
    matches!(c, '-' | '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}')
}

fn is_extender_char(c: char) -> bool {
    matches!(c, '_' | '\u{2017}' | '\u{FF3F}')
}

/// Indications d'interprétation courantes, écartées uniquement lorsqu'elles sont en italique
/// (les paroles sont normalement en romain ; cela n'enlève jamais un mot chanté en romain).
fn is_italic_direction(text: &str) -> bool {
    const DIRECTIONS: [&str; 28] = [
        "rit", "ritard", "ritardando", "rall", "rallentando", "accel", "accelerando", "cresc",
        "crescendo", "decresc", "decrescendo", "dim", "diminuendo", "poco", "molto", "sub", "subito", "solo", "soli", "tutti", "div", "unis", "sempre", "simile",
        "morendo", "smorz", "espr", "rubato",
    ];
    let norm: String = text
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    !norm.is_empty() && DIRECTIONS.contains(&norm.as_str())
}

fn is_verse_number(text: &str) -> bool {
    let core = text.trim_end_matches(['.', ')']);
    !core.is_empty() && core.len() <= 2 && core.chars().all(|c| c.is_ascii_digit()) && core != "0"
}

/// Retire `n` caractères au début et `m` à la fin d'un mot en ajustant proportionnellement sa géométrie.
fn trim_token_geometry(left: f32, width: f32, total_chars: usize, lead: usize, trail: usize) -> (f32, f32) {
    if total_chars == 0 {
        return (left, width);
    }
    let per = width / total_chars as f32;
    let kept = total_chars.saturating_sub(lead + trail).max(1);
    (left + per * lead as f32, per * kept as f32)
}

/// Convertit les mots d'une ligne en syllabes (tirets / prolongations → indicateurs).
fn tokens_to_syllables(tokens: &[&PageTextToken]) -> Vec<Syllable> {
    let mut out: Vec<Syllable> = Vec::new();
    for tok in tokens {
        let text = tok.text.trim();
        if text.is_empty() {
            continue;
        }
        if text.chars().all(is_hyphen_char) {
            if let Some(prev) = out.last_mut() {
                prev.hyphen_after = true;
            }
            continue;
        }
        if text.chars().all(is_extender_char) {
            if let Some(prev) = out.last_mut() {
                prev.extend = true;
            }
            continue;
        }
        let chars: Vec<char> = text.chars().collect();
        let lead = chars.iter().take_while(|c| is_hyphen_char(**c)).count();
        if lead > 0 {
            if let Some(prev) = out.last_mut() {
                prev.hyphen_after = true;
            }
        }
        let mut end = chars.len();
        let mut extend = false;
        let mut hyphen_after = false;
        // Suffixes `___` puis `-` (dans n'importe quel ordre, ex. `glo-` ou `a__`).
        loop {
            if end > lead && is_extender_char(chars[end - 1]) {
                extend = true;
                end -= 1;
            } else if end > lead + 1 && is_hyphen_char(chars[end - 1]) {
                hyphen_after = true;
                end -= 1;
            } else {
                break;
            }
        }
        if end <= lead {
            continue;
        }
        // Sur un scan, la lecture colle souvent deux syllabes autour de leur tiret (« may-be ») :
        // on les sépare, chacune à sa place approximative. Dans un PDF texte, un mot à tiret
        // collé (« peut-être ») reste un seul mot.
        let per = tok.width / chars.len() as f32;
        let mut start = lead;
        let mut pieces: Vec<(usize, usize)> = Vec::new();
        if tok.from_scan {
            for i in lead + 1..end.saturating_sub(1) {
                if is_hyphen_char(chars[i]) && !is_hyphen_char(chars[i - 1]) && !is_hyphen_char(chars[i + 1]) {
                    pieces.push((start, i));
                    start = i + 1;
                }
            }
        }
        pieces.push((start, end));
        let last = pieces.len() - 1;
        for (pi, (a, b)) in pieces.into_iter().enumerate() {
            let core: String = chars[a..b].iter().collect();
            let (left, width) = if last == 0 {
                trim_token_geometry(tok.x, tok.width, chars.len(), lead, chars.len() - end)
            } else {
                (tok.x + per * a as f32, per * (b - a) as f32)
            };
            out.push(Syllable {
                text: core,
                left,
                width,
                hyphen_after: if pi == last { hyphen_after } else { true },
                extend: pi == last && extend,
            });
        }
    }
    out
}

/// Profil d'encre d'une zone : vrai si elle ne contient que des traits horizontaux fins
/// (tiret ou prolongation) dont au moins un d'une longueur comprise dans `[min_len, max_len]`.
#[allow(clippy::too_many_arguments)]
fn zone_has_thin_horizontal_stroke(
    gray: &[u8],
    w: u32,
    h: u32,
    x_from: f32,
    x_to: f32,
    y_from: f32,
    y_to: f32,
    min_len: f32,
    max_len: f32,
    max_thickness: f32,
    must_start_before: Option<f32>,
) -> bool {
    let x0 = x_from.max(0.0).round() as i32;
    let x1 = x_to.min(w as f32 - 1.0).round() as i32;
    let y0 = y_from.max(0.0).round() as i32;
    let y1 = y_to.min(h as f32 - 1.0).round() as i32;
    if x1 - x0 < 2 || y1 < y0 {
        return false;
    }
    let dark = |x: i32, y: i32| gray[(y as usize) * (w as usize) + x as usize] < 140;
    let mut best_run = 0i32;
    let mut run = 0i32;
    let mut run_start = x0;
    let mut best_start = x0;
    for x in x0..=x1 {
        let mut ink_rows = 0i32;
        for y in y0..=y1 {
            if dark(x, y) {
                ink_rows += 1;
            }
        }
        if ink_rows as f32 > max_thickness {
            // Bord de glyphe, hampe ou tête de note : interrompt le trait sans invalider la zone
            // (un tiret très court peut presque toucher les syllabes voisines).
            run = 0;
            continue;
        }
        if ink_rows > 0 {
            if run == 0 {
                run_start = x;
            }
            run += 1;
            if run > best_run {
                best_run = run;
                best_start = run_start;
            }
        } else {
            run = 0;
        }
    }
    let len = best_run as f32;
    if len < min_len || len > max_len {
        return false;
    }
    match must_start_before {
        Some(limit) => (best_start as f32) <= limit,
        None => true,
    }
}

/// Complète les tirets / prolongations dessinés en traits (non présents dans le texte).
fn detect_drawn_hyphens_and_extenders(
    line: &mut LyricLine,
    gray: &[u8],
    w: u32,
    h: u32,
    staff_x_max: f32,
    detect_hyphens: bool,
) {
    let fs = line.font_px.max(4.0);
    let base = line.baseline;
    let n = line.syllables.len();
    for i in 0..n {
        let x_end = line.syllables[i].right();
        let x_next = if i + 1 < n {
            line.syllables[i + 1].left
        } else {
            staff_x_max
        };
        if detect_hyphens && !line.syllables[i].hyphen_after && i + 1 < n {
            let gap = x_next - x_end;
            if gap > 0.12 * fs
                && zone_has_thin_horizontal_stroke(
                    gray,
                    w,
                    h,
                    x_end + 0.02 * fs,
                    x_next - 0.02 * fs,
                    base - 0.5 * fs,
                    base - 0.12 * fs,
                    0.12 * fs,
                    1.2 * fs,
                    0.16 * fs + 1.0,
                    None,
                )
            {
                line.syllables[i].hyphen_after = true;
            }
        }
        if !line.syllables[i].extend && !line.syllables[i].hyphen_after {
            let gap = x_next - x_end;
            if gap > 1.0 * fs
                && zone_has_thin_horizontal_stroke(
                    gray,
                    w,
                    h,
                    x_end + 0.05 * fs,
                    x_next - 0.15 * fs,
                    base - 0.1 * fs,
                    base + 0.22 * fs,
                    0.9 * fs,
                    f32::MAX,
                    0.16 * fs + 1.0,
                    Some(x_end + 0.9 * fs),
                )
            {
                line.syllables[i].extend = true;
            }
        }
    }
}

/// Recolle les lettres posées une à une par certains logiciels (chaque glyphe positionné
/// séparément) : deux fragments qui se touchent (écart < 0,1 em, bien moins qu'une espace)
/// appartiennent au même mot. Tokens supposés triés par abscisse.
fn merge_adjacent_glyph_tokens(tokens: &[&PageTextToken]) -> Vec<PageTextToken> {
    let mut out: Vec<PageTextToken> = Vec::new();
    // Vrai si le dernier fragment de `out` est fait de lettres posées une à une.
    let mut last_is_glyph_run = false;
    for tok in tokens {
        let is_single_glyph = tok.text.chars().count() == 1;
        if let Some(prev) = out.last_mut() {
            let fs = prev.font_px.max(tok.font_px).max(1.0);
            let gap = tok.x - (prev.x + prev.width);
            // Deux mots complets ne sont jamais recollés : seules les lettres isolées le sont.
            if is_single_glyph && last_is_glyph_run && gap <= 0.1 * fs && gap >= -0.35 * fs {
                prev.text.push_str(&tok.text);
                let right = (prev.x + prev.width).max(tok.x + tok.width);
                prev.width = right - prev.x;
                continue;
            }
        }
        out.push((*tok).clone());
        last_is_glyph_run = is_single_glyph;
    }
    out
}

/// Regroupe le texte situé sous une portée en lignes candidates (de haut en bas) ; une seule
/// sera retenue comme ligne de paroles par `apply_pdf_lyrics_to_musicxml`.
fn collect_staff_lyric_lines(
    tokens: &[PageTextToken],
    staff: &DetectedStaff,
    next_staff_top: Option<u32>,
    gray: &[u8],
    w: u32,
    h: u32,
) -> Vec<LyricLine> {
    let unit = staff.unit_size();
    let y_lo = staff.y_bottom as f32 + 1.0 * unit;
    let y_hi = match next_staff_top {
        Some(next_top) => {
            let gap = next_top as f32 - staff.y_bottom as f32;
            // Réserve le haut de la portée suivante à ses propres indications (nuances, « Solo »…).
            let reserve = if gap > 8.0 * unit { 1.8 * unit } else { 0.3 * unit };
            (staff.y_bottom as f32 + 13.0 * unit).min(next_top as f32 - reserve)
        }
        // Dernière portée de la page : bande resserrée pour ne pas atteindre le bas de page
        // (copyright, mentions de téléchargement, numéros de page…).
        None => staff.y_bottom as f32 + 8.0 * unit,
    };
    let x_lo = staff.x_min as f32 - unit;
    let x_hi = staff.x_max as f32 + unit;

    let mut cand: Vec<&PageTextToken> = tokens
        .iter()
        .filter(|t| {
            t.baseline >= y_lo
                && t.baseline <= y_hi
                && t.x >= x_lo
                && t.x + t.width <= x_hi + 2.0 * unit
                && t.font_px >= 0.8 * unit
                // Sur un scan, la hauteur lue englobe jambages et accents : marge plus large.
                && t.font_px <= if t.from_scan { 5.0 } else { 4.2 } * unit
                && !(t.is_italic && is_italic_direction(&t.text))
        })
        .collect();
    if cand.is_empty() {
        return Vec::new();
    }
    cand.sort_by(|a, b| a.baseline.total_cmp(&b.baseline).then(a.x.total_cmp(&b.x)));

    // Regroupement par ligne de base.
    let mut groups: Vec<Vec<&PageTextToken>> = Vec::new();
    for t in cand {
        if let Some(g) = groups.last_mut() {
            let ref_base = g.iter().map(|x| x.baseline).sum::<f32>() / g.len() as f32;
            if (t.baseline - ref_base).abs() <= 0.35 * t.font_px.max(unit) {
                g.push(t);
                continue;
            }
        }
        groups.push(vec![t]);
    }

    let mut lines = Vec::new();
    for mut g in groups {
        g.sort_by(|a, b| a.x.total_cmp(&b.x));
        // Un numéro de couplet en tête de ligne (« 1. ») n'est pas une syllabe.
        if g.len() > 1 && is_verse_number(&g[0].text) {
            g.remove(0);
        }
        // Une ligne de nombres seuls (numéros de mesure, doigtés) n'est pas une ligne de paroles.
        if g.iter().all(|t| t.text.chars().all(|c| c.is_ascii_digit() || c == '.')) {
            continue;
        }
        let merged = merge_adjacent_glyph_tokens(&g);
        let merged_refs: Vec<&PageTextToken> = merged.iter().collect();
        let syllables = tokens_to_syllables(&merged_refs);
        if syllables.is_empty() {
            continue;
        }
        let font_px = g.iter().map(|t| t.font_px).sum::<f32>() / g.len() as f32;
        let baseline = g.iter().map(|t| t.baseline).sum::<f32>() / g.len() as f32;
        let mut line = LyricLine {
            baseline,
            font_px,
            syllables,
        };
        // Sur un scan, seuls les tirets lus comptent : hampes et points entre les mots
        // tromperaient la détection des tirets dessinés. Les prolongations (longs traits) restent.
        let from_scan = g.iter().all(|t| t.from_scan);
        detect_drawn_hyphens_and_extenders(&mut line, gray, w, h, staff.x_max as f32, !from_scan);
        lines.push(line);
    }
    lines
}

// ============================================================================
// Lecture légère du MusicXML généré (notes par mesure)
// ============================================================================

#[derive(Debug, Clone)]
struct XmlNote {
    /// Position (octets) de la balise fermante `</note>` : la parole est insérée juste avant.
    close_pos: usize,
    is_rest: bool,
    is_chord: bool,
    is_grace: bool,
    is_tie_continuation: bool,
    duration: u32,
    /// Hauteur en degrés diatoniques (octave × 7 + degré), si la note en a une.
    diatonic: Option<i32>,
}

#[derive(Debug, Clone, Default)]
struct XmlMeasure {
    notes: Vec<XmlNote>,
    has_time: bool,
    key_fifths: i8,
}

fn find_tag_open(xml: &str, tag: &str, from: usize, limit: usize) -> Option<usize> {
    let pat = format!("<{tag}");
    let mut pos = from;
    while pos < limit {
        let rel = xml[pos..limit].find(&pat)?;
        let at = pos + rel;
        let next = xml.as_bytes().get(at + pat.len()).copied();
        if matches!(next, Some(b'>') | Some(b' ') | Some(b'/') | Some(b'\n') | Some(b'\t')) {
            return Some(at);
        }
        pos = at + pat.len();
    }
    None
}

fn parse_part_measures(xml: &str, part_id: &str) -> Vec<XmlMeasure> {
    let part_pat = format!("<part id=\"{part_id}\"");
    let Some(part_start) = xml.find(&part_pat) else {
        return Vec::new();
    };
    let part_end = xml[part_start..]
        .find("</part>")
        .map(|r| part_start + r)
        .unwrap_or(xml.len());

    let mut measures = Vec::new();
    let mut fifths: i8 = 0;
    let mut pos = part_start;
    while let Some(m_start) = find_tag_open(xml, "measure", pos, part_end) {
        let m_end = xml[m_start..part_end]
            .find("</measure>")
            .map(|r| m_start + r)
            .unwrap_or(part_end);
        let block = &xml[m_start..m_end];
        if let Some(f_at) = block.find("<fifths>") {
            let rest = &block[f_at + "<fifths>".len()..];
            if let Some(end) = rest.find('<') {
                fifths = rest[..end].trim().parse().unwrap_or(fifths);
            }
        }
        let mut measure = XmlMeasure {
            notes: Vec::new(),
            has_time: find_tag_open(block, "time", 0, block.len()).is_some(),
            key_fifths: fifths,
        };
        let mut npos = m_start;
        while let Some(n_start) = find_tag_open(xml, "note", npos, m_end) {
            let Some(rel_close) = xml[n_start..m_end].find("</note>") else {
                break;
            };
            let close_pos = n_start + rel_close;
            let nb = &xml[n_start..close_pos];
            let duration = nb
                .find("<duration>")
                .and_then(|d| {
                    let rest = &nb[d + "<duration>".len()..];
                    rest.find('<').and_then(|e| rest[..e].trim().parse::<u32>().ok())
                })
                .unwrap_or(0);
            let tag_text = |tag: &str| {
                let open = format!("<{tag}>");
                nb.find(&open).and_then(|d| {
                    let rest = &nb[d + open.len()..];
                    rest.find('<').map(|e| rest[..e].trim().to_string())
                })
            };
            let diatonic = match (tag_text("step"), tag_text("octave").and_then(|o| o.parse::<i32>().ok())) {
                (Some(step), Some(oct)) => "CDEFGAB".find(step.as_str()).map(|d| oct * 7 + d as i32),
                _ => None,
            };
            measure.notes.push(XmlNote {
                diatonic,
                close_pos,
                is_rest: nb.contains("<rest"),
                is_chord: nb.contains("<chord"),
                is_grace: nb.contains("<grace"),
                is_tie_continuation: nb.contains("<tie type=\"stop\""),
                duration,
            });
            npos = close_pos + "</note>".len();
        }
        measures.push(measure);
        pos = m_end + "</measure>".len();
    }
    measures
}

// ============================================================================
// Position horizontale des notes d'une portée
// ============================================================================

/// Événement rythmique d'une portée (accords réduits à leur première note).
#[derive(Debug, Clone)]
struct StaffSlot {
    measure_ordinal: usize,
    note_index: usize,
    is_rest: bool,
    accepts_lyric: bool,
    x: f32,
}

/// Alignement monotone (ordre préservé) de `m` sources sur `k` cibles : chaque source est
/// appariée à une cible distincte ou ignorée (pénalité), les cibles non utilisées sont gratuites.
/// `cost(i, j)` renvoie `None` si l'appariement est impossible.
fn monotone_align_by(
    m: usize,
    k: usize,
    cost: impl Fn(usize, usize) -> Option<f32>,
    skip_source_penalty: f32,
) -> Vec<Option<usize>> {
    let inf = f32::MAX / 4.0;
    let mut dp = vec![vec![inf; k + 1]; m + 1];
    // 1 = cible ignorée, 2 = appariement, 3 = source ignorée
    let mut back = vec![vec![1u8; k + 1]; m + 1];
    dp[0].fill(0.0);
    for i in 1..=m {
        dp[i][0] = dp[i - 1][0] + skip_source_penalty;
        back[i][0] = 3;
        for j in 1..=k {
            let mut best = dp[i][j - 1];
            let mut how = 1u8;
            if let Some(c) = cost(i - 1, j - 1) {
                if dp[i - 1][j - 1] + c < best {
                    best = dp[i - 1][j - 1] + c;
                    how = 2;
                }
            }
            if dp[i - 1][j] + skip_source_penalty < best {
                best = dp[i - 1][j] + skip_source_penalty;
                how = 3;
            }
            dp[i][j] = best;
            back[i][j] = how;
        }
    }
    let mut out = vec![None; m];
    let (mut i, mut j) = (m, k);
    while i > 0 {
        match back[i][j] {
            2 => {
                out[i - 1] = Some(j - 1);
                i -= 1;
                j -= 1;
            }
            3 => i -= 1,
            _ => j -= 1,
        }
    }
    out
}

#[cfg(test)]
fn monotone_align(
    sources: &[f32],
    targets: &[f32],
    max_cost: f32,
    skip_source_penalty: f32,
) -> Vec<Option<usize>> {
    monotone_align_by(
        sources.len(),
        targets.len(),
        |i, j| {
            let d = (sources[i] - targets[j]).abs();
            (d <= max_cost).then_some(d)
        },
        skip_source_penalty,
    )
}

/// Degré diatonique de la ligne du bas de la portée pour une clef (`clef_G2`, `clef_F4`…).
fn clef_bottom_line_diatonic(clef: &str) -> i32 {
    let base = if clef.starts_with("clef_F") {
        2 * 7 + 4 // sol 2
    } else if clef.starts_with("clef_C4") {
        3 * 7 + 1 // ré 3
    } else if clef.starts_with("clef_C") {
        3 * 7 + 3 // fa 3
    } else {
        4 * 7 + 2 // mi 4
    };
    if clef.contains("8vb") {
        base - 7
    } else if clef.contains("8va") {
        base + 7
    } else {
        base
    }
}

/// Associe les notes imprimées d'une mesure (abscisses estimées d'après le rythme) aux têtes
/// détectées sur l'image. L'estimation rythmique est souvent décalée et trop étirée (elle répartit
/// aussi les silences), et la détection voit de fausses têtes (altérations de l'armure, silences) :
/// on cherche donc la transformation `x ≈ a + b·estimation` qui fait tomber le plus de notes
/// sur des têtes, puis on apparie dans l'ordre. Renvoie `(a, b, appariement)`.
fn fit_printed_to_heads(
    est: &[f32],
    heads: &[f32],
    suspect: &[bool],
    pitch_cost: &dyn Fn(usize, usize) -> f32,
    unit: f32,
) -> (f32, f32, Vec<Option<usize>>) {
    if est.is_empty() || heads.is_empty() {
        return (0.0, 1.0, vec![None; est.len()]);
    }
    // L'estimation rythmique étant approximative, la position compte peu dès qu'elle reste
    // plausible ; la hauteur de la tête départage.
    let tol = 4.0 * unit;
    let skip = 2.0 * unit;
    let suspect_cost = 1.5 * unit;
    let mean_est = est.iter().sum::<f32>() / est.len() as f32;
    let evaluate = |a: f32, b: f32| -> (f32, Vec<Option<usize>>) {
        let cost = |i: usize, j: usize| {
            let d = (a + b * est[i] - heads[j]).abs();
            (d <= tol).then_some(0.3 * d + pitch_cost(i, j) + if suspect[j] { suspect_cost } else { 0.0 })
        };
        let m = monotone_align_by(est.len(), heads.len(), &cost, skip);
        let mut total = 0.0;
        for (i, o) in m.iter().enumerate() {
            total += match o {
                Some(j) => cost(i, *j).unwrap_or(skip),
                None => skip,
            };
        }
        // Préférence légère pour la transformation la plus proche de l'estimation.
        total += 0.1 * (a + b * mean_est - mean_est).abs() + 2.0 * unit * (b - 1.0).abs();
        (total, m)
    };
    let mut best = (f32::MAX, 0.0f32, 1.0f32, Vec::new());
    let mut consider = |a: f32, b: f32| {
        let (c, m) = evaluate(a, b);
        if c < best.0 {
            best = (c, a, b, m);
        }
    };
    consider(0.0, 1.0);
    // Simple décalage : une note posée sur une tête.
    for &e in est {
        for &h in heads {
            consider(h - e, 1.0);
        }
    }
    // Décalage + étirement : une des premières et une des dernières notes posées sur des têtes.
    let n = est.len();
    if n >= 2 {
        let firsts = 0..n.min(3);
        for i1 in firsts {
            for i2 in n.saturating_sub(3).max(i1 + 1)..n {
                let de = est[i2] - est[i1];
                if de < 0.5 * unit {
                    continue;
                }
                for j1 in 0..heads.len() {
                    for j2 in j1 + 1..heads.len() {
                        let b = (heads[j2] - heads[j1]) / de;
                        if !(0.55..=1.8).contains(&b) {
                            continue;
                        }
                        consider(heads[j1] - b * est[i1], b);
                    }
                }
            }
        }
    }
    (best.1, best.2, best.3)
}

/// Construit les événements d'une portée avec leur abscisse : têtes de notes réellement
/// détectées sur le raster, sinon estimation proportionnelle à un espacement rythmique.
fn build_staff_slots(
    page: &RasterizedPage,
    staff: &DetectedStaff,
    locs: &[&OmrMeasureLocation],
    measures: &[XmlMeasure],
) -> Vec<StaffSlot> {
    let unit = staff.unit_size();
    let pw = page.width as f32;
    let mut slots = Vec::new();
    for loc in locs {
        let Some(measure) = measures.get(loc.measure_number.saturating_sub(1)) else {
            continue;
        };
        let x0 = loc.x0_norm * pw;
        let x1 = loc.x1_norm * pw;
        let header_u = if loc.measure_in_staff == 0 {
            4.4 + (measure.key_fifths.unsigned_abs() as f32) * 1.05
                + if measure.has_time { 3.3 } else { 0.0 }
        } else if measure.has_time {
            0.6 + 3.2
        } else {
            0.6
        };
        let xs = x0 + header_u * unit;
        let xe = (x1 - 0.8 * unit).max(xs + unit);

        // Événements rythmiques de la mesure.
        let events: Vec<(usize, &XmlNote)> = measure
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.is_chord && !n.is_grace)
            .collect();
        if events.is_empty() {
            continue;
        }
        let min_dur = events
            .iter()
            .map(|(_, n)| n.duration.max(1))
            .min()
            .unwrap_or(1) as f32;
        let weights: Vec<f32> = events
            .iter()
            .map(|(_, n)| 1.0 + 0.7 * ((n.duration.max(1) as f32) / min_dur).log2().max(0.0))
            .collect();
        let total: f32 = weights.iter().sum::<f32>().max(1e-3);
        let mut cum = 0.0f32;
        let mut estimates = Vec::with_capacity(events.len());
        for wgt in &weights {
            estimates.push(xs + 0.4 * unit + (xe - xs) * cum / total);
            cum += wgt;
        }

        // Têtes de notes réellement imprimées (pleines, blanches, rondes).
        let span_x0 = (xs - 0.4 * unit).max(0.0) as u32;
        let span_x1 = (x1 - 0.4 * unit).max(span_x0 as f32 + 1.0) as u32;
        let filled =
            detect_filled_noteheads_in_span(&page.gray, page.width, page.height, staff, span_x0, span_x1);
        let hollow = detect_hollow_half_noteheads_in_span(
            &page.gray,
            page.width,
            page.height,
            staff,
            span_x0,
            span_x1,
            &filled,
        );
        let mut excluded = filled.clone();
        excluded.extend_from_slice(&hollow);
        let whole = detect_whole_noteheads_in_span(
            &page.gray,
            page.width,
            page.height,
            staff,
            span_x0,
            span_x1,
            &excluded,
        );
        let mut head_pts: Vec<(f32, f32)> =
            filled.iter().chain(hollow.iter()).chain(whole.iter()).copied().collect();
        head_pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Fusionne les têtes empilées d'un accord (on garde toutes leurs hauteurs).
        let mut heads: Vec<f32> = Vec::new();
        let mut head_steps: Vec<Vec<f32>> = Vec::new();
        for (hx, hy) in head_pts {
            // Position sur la portée en demi-interlignes, 0 = ligne du bas.
            let step = (staff.y_bottom as f32 - hy) / (0.5 * unit);
            match heads.last() {
                Some(&last) if (hx - last).abs() < 0.7 * unit => head_steps.last_mut().unwrap().push(step),
                _ => {
                    heads.push(hx);
                    head_steps.push(vec![step]);
                }
            }
        }

        let printed: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, (_, n))| !n.is_rest)
            .map(|(k, _)| k)
            .collect();
        // Têtes suspectes : dans la 1re mesure d'une portée, juste après l'armure, une altération
        // de l'armure est souvent prise pour une tête de note.
        let suspect: Vec<bool> = heads
            .iter()
            .map(|&hx| loc.measure_in_staff == 0 && measure.key_fifths != 0 && hx < xs + 1.5 * unit)
            .collect();
        let printed_est: Vec<f32> = printed.iter().map(|&k| estimates[k]).collect();
        // Hauteur attendue de chaque note imprimée sur la portée, d'après la clef.
        let bottom_line = clef_bottom_line_diatonic(&loc.clef);
        let expected_steps: Vec<Option<f32>> = printed
            .iter()
            .map(|&k| events[k].1.diatonic.map(|d| (d - bottom_line) as f32))
            .collect();
        // Une tête trop loin de la hauteur écrite (un silence, une altération…) coûte plus cher.
        let pitch_cost = |i: usize, j: usize| -> f32 {
            let Some(exp) = expected_steps[i] else { return 0.0 };
            let gap = head_steps[j].iter().map(|s| (s - exp).abs()).fold(f32::MAX, f32::min);
            (unit * (gap - 0.75).max(0.0)).min(4.0 * unit)
        };
        let (a, b, matches) = fit_printed_to_heads(&printed_est, &heads, &suspect, &pitch_cost, unit);
        if std::env::var("LYRICS_DEBUG").is_ok() {
            eprintln!("  m{} est={:?} attendu={:?} têtes={:?} => a={a:.0} b={b:.2} {:?}", loc.measure_number,
                printed_est.iter().map(|v| *v as i32).collect::<Vec<_>>(),
                expected_steps.iter().map(|v| v.map(|x| x as i32)).collect::<Vec<_>>(),
                heads.iter().zip(&head_steps).map(|(x, st)| format!("{}:{:?}", *x as i32, st.iter().map(|v| v.round() as i32).collect::<Vec<_>>())).collect::<Vec<_>>(), matches);
        }
        let mut xs_final: Vec<f32> = estimates.iter().map(|&e| a + b * e).collect();
        for (pi, m) in matches.iter().enumerate() {
            if let Some(hj) = m {
                xs_final[printed[pi]] = heads[*hj];
            }
        }

        for (k, (note_index, n)) in events.iter().enumerate() {
            slots.push(StaffSlot {
                measure_ordinal: loc.measure_number,
                note_index: *note_index,
                is_rest: n.is_rest,
                accepts_lyric: !n.is_rest && !n.is_tie_continuation,
                x: xs_final[k],
            });
        }
    }
    slots
}

// ============================================================================
// Placement des syllabes et écriture MusicXML
// ============================================================================

#[derive(Debug, Clone)]
struct PlacedLyric {
    verse: u8,
    syllabic: &'static str,
    text: String,
    extend: bool,
}

fn escape_xml_text(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Associe les syllabes d'une ligne aux notes candidates de la portée (ordre préservé).
fn assign_syllables_to_slots(line: &LyricLine, cands: &[&StaffSlot], unit: f32) -> Vec<Option<usize>> {
    monotone_align_by(
        line.syllables.len(),
        cands.len(),
        |i, j| {
            let s = &line.syllables[i];
            let x = cands[j].x;
            // Centré sous la tête (usage courant) ou aligné à gauche (syllabe suivie d'un mélisme).
            let d = (s.center() - x).abs().min((s.left - (x - 0.6 * unit)).abs());
            (d <= 3.0 * unit + 0.5 * s.width).then_some(d)
        },
        3.0 * unit,
    )
}

/// Ajoute au MusicXML les paroles lues dans la couche texte du PDF.
/// Renvoie le MusicXML inchangé si aucune parole n'est trouvée (scans, PDF sans texte).
pub fn apply_pdf_lyrics_to_musicxml(
    musicxml: &str,
    pages: &[RasterizedPage],
    omr_map: &OmrMeasureMap,
) -> (String, LyricsImportReport) {
    let mut report = LyricsImportReport::default();
    if pages.iter().all(|p| p.text_tokens.is_empty()) || omr_map.locations.is_empty() {
        return (musicxml.to_string(), report);
    }

    // Regroupe les mesures par (page, portée, voix) dans l'ordre du document.
    type StaffKey = (usize, usize, String);
    let mut staff_groups: Vec<(StaffKey, Vec<&OmrMeasureLocation>)> = Vec::new();
    for loc in &omr_map.locations {
        let key = (loc.page_number, loc.staff_index, loc.part_id.clone());
        match staff_groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(loc),
            None => staff_groups.push((key, vec![loc])),
        }
    }

    let mut part_measures: HashMap<String, Vec<XmlMeasure>> = HashMap::new();
    // (partie, mesure, index de note) → paroles par couplet.
    let mut placed: HashMap<(String, usize, usize), Vec<PlacedLyric>> = HashMap::new();
    // État « mot en cours » par (partie, couplet), conservé d'un système à l'autre.
    let mut in_word: HashMap<(String, u8), bool> = HashMap::new();

    for ((page_number, staff_index, part_id), mut locs) in staff_groups {
        let Some(page) = pages.iter().find(|p| p.page_number == page_number) else {
            continue;
        };
        let Some(staff) = page.staves.get(staff_index) else {
            continue;
        };
        locs.sort_by_key(|l| l.measure_in_staff);
        let measures = part_measures
            .entry(part_id.clone())
            .or_insert_with(|| parse_part_measures(musicxml, &part_id));
        if measures.is_empty() {
            continue;
        }

        let next_staff_top = page
            .staves
            .iter()
            .map(|s| s.y_top)
            .filter(|&y| y > staff.y_bottom)
            .min();
        let lines = collect_staff_lyric_lines(
            &page.text_tokens,
            staff,
            next_staff_top,
            &page.gray,
            page.width,
            page.height,
        );
        if lines.is_empty() {
            if std::env::var("LYRICS_DEBUG").is_ok() {
                eprintln!("--- page {page_number} portée {staff_index} {part_id} : aucune ligne (portée y {}-{}, suivante {:?}) ; mots proches : {:?}",
                    staff.y_top, staff.y_bottom, next_staff_top,
                    page.text_tokens.iter().filter(|t| t.baseline > staff.y_bottom as f32 && t.baseline < staff.y_bottom as f32 + 15.0 * staff.unit_size())
                        .map(|t| format!("{}@{:.0},{:.0} f{:.0}", t.text, t.x, t.baseline, t.font_px)).collect::<Vec<_>>());
            }
            continue;
        }

        let slots = build_staff_slots(page, staff, &locs, measures);
        let cands: Vec<&StaffSlot> = slots.iter().filter(|s| s.accepts_lyric).collect();
        if cands.is_empty() {
            continue;
        }
        let unit = staff.unit_size();

        // Une seule ligne de paroles par portée : la plus haute (la plus proche de la portée)
        // dont la majorité des syllabes tombe sous des notes. Les lignes suivantes (bas de page,
        // consignes, copyright…) sont ignorées.
        let chosen = lines.iter().find_map(|line| {
            let assignment = assign_syllables_to_slots(line, &cands, unit);
            let matched = assignment.iter().filter(|a| a.is_some()).count();
            (matched * 2 >= line.syllables.len()).then_some((line, assignment))
        });
        if std::env::var("LYRICS_DEBUG").is_ok() {
            eprintln!("--- page {page_number} portée {staff_index} {part_id} unit {unit:.1}");
            for s in &slots {
                eprintln!("  slot m{} n{} x={:.0}{}", s.measure_ordinal, s.note_index, s.x, if s.is_rest { " (silence)" } else { "" });
            }
            for l in &lines {
                eprintln!("  ligne y={:.0}: {}", l.baseline, l.syllables.iter().map(|s| format!("{}@{:.0}-{:.0}", s.text, s.left, s.right())).collect::<Vec<_>>().join(" "));
            }
            if let Some((_, a)) = &chosen {
                eprintln!("  affectation {:?}", a.iter().map(|o| o.map(|i| (cands[i].measure_ordinal, cands[i].note_index))).collect::<Vec<_>>());
            }
        }
        if let Some((line, assignment)) = chosen {
            const VERSE: u8 = 1;
            let word_state = in_word.entry((part_id.clone(), VERSE)).or_insert(false);
            for (syl, slot_idx) in line.syllables.iter().zip(assignment.iter()) {
                let syllabic = match (*word_state, syl.hyphen_after) {
                    (false, false) => "single",
                    (false, true) => "begin",
                    (true, true) => "middle",
                    (true, false) => "end",
                };
                *word_state = syl.hyphen_after;
                let Some(ci) = slot_idx else {
                    continue;
                };
                let slot = cands[*ci];
                debug_assert!(!slot.is_rest);
                placed
                    .entry((part_id.clone(), slot.measure_ordinal, slot.note_index))
                    .or_default()
                    .push(PlacedLyric {
                        verse: VERSE,
                        syllabic,
                        text: syl.text.clone(),
                        extend: syl.extend,
                    });
                report.syllables_placed += 1;
                report.max_verses = VERSE;
            }
        }
    }

    if placed.is_empty() {
        return (musicxml.to_string(), report);
    }

    // Insertions de la fin vers le début pour conserver la validité des positions.
    let mut insertions: Vec<(usize, String)> = Vec::new();
    let mut parts_seen: Vec<&String> = Vec::new();
    for ((part_id, measure_ordinal, note_index), lyrics) in &placed {
        let Some(note) = part_measures
            .get(part_id)
            .and_then(|ms| ms.get(measure_ordinal.saturating_sub(1)))
            .and_then(|m| m.notes.get(*note_index))
        else {
            continue;
        };
        if !parts_seen.contains(&part_id) {
            parts_seen.push(part_id);
        }
        let mut sorted = lyrics.clone();
        sorted.sort_by_key(|l| l.verse);
        sorted.dedup_by_key(|l| l.verse);
        let mut xml = String::new();
        for l in sorted {
            xml.push_str(&format!(
                "<lyric number=\"{}\"><syllabic>{}</syllabic><text>{}</text>{}</lyric>",
                l.verse,
                l.syllabic,
                escape_xml_text(&l.text),
                if l.extend { "<extend/>" } else { "" }
            ));
        }
        insertions.push((note.close_pos, xml));
    }
    report.parts_with_lyrics = parts_seen.len();
    insertions.sort_by_key(|(pos, _)| std::cmp::Reverse(*pos));
    let mut out = musicxml.to_string();
    for (pos, xml) in insertions {
        out.insert_str(pos, &xml);
    }
    (out, report)
}

/// Recopie les couplets **autres que le 1er** (le 1er est édité via `EditableMeasureEvent::lyric`)
/// d'une mesure d'origine vers sa version réécrite, dans l'ordre des notes chantées
/// (ni silences, ni notes d'accord, ni notes liées prolongées).
pub fn carry_over_measure_lyrics(old_measure_xml: &str, new_measure_xml: &str) -> String {
    fn sung_notes(xml: &str) -> Vec<(usize, usize)> {
        // (début de `<note`, position de `</note>`)
        let mut out = Vec::new();
        let mut pos = 0usize;
        while let Some(start) = find_tag_open(xml, "note", pos, xml.len()) {
            let Some(rel) = xml[start..].find("</note>") else {
                break;
            };
            let close = start + rel;
            let body = &xml[start..close];
            if !body.contains("<rest")
                && !body.contains("<chord")
                && !body.contains("<grace")
                && !body.contains("<tie type=\"stop\"")
            {
                out.push((start, close));
            }
            pos = close + "</note>".len();
        }
        out
    }
    fn lyric_blocks(body: &str) -> String {
        let mut out = String::new();
        let mut pos = 0usize;
        while let Some(rel) = body[pos..].find("<lyric") {
            let start = pos + rel;
            let Some(end_rel) = body[start..].find("</lyric>") else {
                break;
            };
            let end = start + end_rel + "</lyric>".len();
            if !is_first_verse_lyric(&body[start..end]) {
                out.push_str(&body[start..end]);
            }
            pos = end;
        }
        out
    }

    let old_lyrics: Vec<String> = sung_notes(old_measure_xml)
        .into_iter()
        .map(|(s, e)| lyric_blocks(&old_measure_xml[s..e]))
        .collect();
    if old_lyrics.iter().all(String::is_empty) {
        return new_measure_xml.to_string();
    }
    let mut out = new_measure_xml.to_string();
    let targets = sung_notes(new_measure_xml);
    for ((_, close), lyrics) in targets.iter().zip(old_lyrics.iter()).rev() {
        if lyrics.is_empty() {
            continue;
        }
        out.insert_str(*close, lyrics);
    }
    out
}

// ============================================================================
// Édition des paroles dans l'éditeur de mesure (forme imprimée ↔ MusicXML)
// ============================================================================

/// Vrai si le bloc `<lyric …>…</lyric>` appartient au 1er couplet (attribut absent ou `"1"`).
fn is_first_verse_lyric(block: &str) -> bool {
    let open_end = block.find('>').unwrap_or(block.len());
    let open = &block[..open_end];
    match open.find("number=\"") {
        Some(at) => open[at + 8..].starts_with("1\""),
        None => true,
    }
}

fn unescape_xml_text(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn inner_text<'a>(block: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&format!("</{tag}>"))? + start;
    Some(&block[start..end])
}

/// Syllabe du 1er couplet d'une `<note>`, sous forme imprimée (`Glo-`, `a_`, `men.`).
pub fn lyric_display_from_note_xml(note_xml: &str) -> Option<String> {
    let mut pos = 0usize;
    while let Some(rel) = note_xml[pos..].find("<lyric") {
        let start = pos + rel;
        let end = note_xml[start..].find("</lyric>")? + start + "</lyric>".len();
        let block = &note_xml[start..end];
        pos = end;
        if !is_first_verse_lyric(block) {
            continue;
        }
        let text = unescape_xml_text(inner_text(block, "text").unwrap_or(""));
        if text.trim().is_empty() {
            return None;
        }
        let mut display = text;
        if matches!(inner_text(block, "syllabic"), Some("begin") | Some("middle")) {
            display.push('-');
        }
        if block.contains("<extend") {
            display.push('_');
        }
        return Some(display);
    }
    None
}

/// Décode la forme imprimée saisie dans l'éditeur : `(texte, tiret_après, prolongation)`.
/// Seuls le tiret et le trait bas **finaux** sont interprétés ; le reste est conservé tel quel.
fn parse_lyric_display(display: &str) -> Option<(String, bool, bool)> {
    let mut text = display.trim();
    let mut hyphen_after = false;
    let mut extend = false;
    loop {
        if let Some(rest) = text.strip_suffix('_') {
            extend = true;
            text = rest.trim_end();
        } else if text.chars().count() > 1 && text.ends_with(is_hyphen_char) {
            hyphen_after = true;
            text = text.trim_end_matches(is_hyphen_char).trim_end();
        } else {
            break;
        }
    }
    let text = text.trim_start_matches(is_hyphen_char).trim();
    (!text.is_empty()).then(|| (text.to_string(), hyphen_after, extend))
}

fn syllabic_for(in_word: bool, hyphen_after: bool) -> &'static str {
    match (in_word, hyphen_after) {
        (false, false) => "single",
        (false, true) => "begin",
        (true, true) => "middle",
        (true, false) => "end",
    }
}

/// Bornes `(début, fin)` de la n-ième mesure (1-based) d'une voix.
fn measure_range(xml: &str, part_id: &str, ordinal: usize) -> Option<(usize, usize)> {
    if ordinal == 0 {
        return None;
    }
    let part_start = xml.find(&format!("<part id=\"{part_id}\""))?;
    let part_end = xml[part_start..]
        .find("</part>")
        .map(|r| part_start + r)
        .unwrap_or(xml.len());
    let mut pos = part_start;
    let mut count = 0usize;
    while let Some(m_start) = find_tag_open(xml, "measure", pos, part_end) {
        let m_end = xml[m_start..part_end].find("</measure>")? + m_start + "</measure>".len();
        count += 1;
        if count == ordinal {
            return Some((m_start, m_end));
        }
        pos = m_end;
    }
    None
}

/// Syllabiques du 1er couplet d'une mesure, dans l'ordre : `(début du bloc, fin du bloc, syllabique)`.
fn first_verse_syllabics(measure_xml: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = measure_xml[pos..].find("<lyric") {
        let start = pos + rel;
        let Some(end_rel) = measure_xml[start..].find("</lyric>") else {
            break;
        };
        let end = start + end_rel + "</lyric>".len();
        let block = &measure_xml[start..end];
        if is_first_verse_lyric(block) {
            out.push((start, end, inner_text(block, "syllabic").unwrap_or("single").to_string()));
        }
        pos = end;
    }
    out
}

/// Vrai si un mot du 1er couplet est en cours (dernière syllabe `begin`/`middle`) avant la mesure
/// `measure_number`. Remonte au plus 8 mesures sans parole (longs mélismes).
pub fn in_word_before_measure(xml: &str, part_id: &str, measure_number: usize) -> bool {
    for back in 1..=8usize {
        let Some(ordinal) = measure_number.checked_sub(back) else {
            break;
        };
        let Some((s, e)) = measure_range(xml, part_id, ordinal) else {
            break;
        };
        if let Some((_, _, syl)) = first_verse_syllabics(&xml[s..e]).last() {
            return matches!(syl.as_str(), "begin" | "middle");
        }
    }
    false
}

/// Écrit le 1er couplet d'une mesure réécrite d'après `events[*].lyric` (forme imprimée).
/// Renvoie la mesure et l'état « mot en cours » après sa dernière syllabe.
pub fn write_event_lyrics_into_measure(
    measure_xml: &str,
    events: &[crate::models::EditableMeasureEvent],
    prev_in_word: bool,
) -> (String, bool) {
    let sung_events: Vec<&crate::models::EditableMeasureEvent> =
        events.iter().filter(|e| !e.is_rest && !e.is_chord).collect();
    // Notes principales (ni silence, ni accord, ni ornement) de la mesure réécrite, dans l'ordre.
    let mut closes = Vec::new();
    let mut pos = 0usize;
    while let Some(start) = find_tag_open(measure_xml, "note", pos, measure_xml.len()) {
        let Some(rel) = measure_xml[start..].find("</note>") else {
            break;
        };
        let close = start + rel;
        let body = &measure_xml[start..close];
        if !body.contains("<rest") && !body.contains("<chord") && !body.contains("<grace") {
            closes.push(close);
        }
        pos = close + "</note>".len();
    }

    let mut in_word = prev_in_word;
    let mut inserts: Vec<(usize, String)> = Vec::new();
    for (ev, &close) in sung_events.iter().zip(closes.iter()) {
        let Some((text, hyphen_after, extend)) = ev.lyric.as_deref().and_then(parse_lyric_display)
        else {
            continue;
        };
        let syllabic = syllabic_for(in_word, hyphen_after);
        in_word = hyphen_after;
        inserts.push((
            close,
            format!(
                "<lyric number=\"1\"><syllabic>{syllabic}</syllabic><text>{}</text>{}</lyric>",
                escape_xml_text(&text),
                if extend { "<extend/>" } else { "" }
            ),
        ));
    }
    let mut out = measure_xml.to_string();
    for (pos, xml) in inserts.into_iter().rev() {
        out.insert_str(pos, &xml);
    }
    (out, in_word)
}

/// Recale la syllabique de la 1re syllabe du 1er couplet qui suit la mesure `measure_number`
/// (au plus 8 mesures plus loin) sur l'état « mot en cours » `in_word`.
pub fn resync_following_syllabic(
    xml: &str,
    part_id: &str,
    measure_number: usize,
    in_word: bool,
) -> String {
    for ahead in 1..=8usize {
        let Some((s, e)) = measure_range(xml, part_id, measure_number + ahead) else {
            break;
        };
        let Some((ls, le, syl)) = first_verse_syllabics(&xml[s..e]).into_iter().next() else {
            continue;
        };
        let has_hyphen_after = matches!(syl.as_str(), "begin" | "middle");
        let wanted = syllabic_for(in_word, has_hyphen_after);
        if wanted == syl {
            return xml.to_string();
        }
        let block = &xml[s + ls..s + le];
        let patched = match block.find("<syllabic>") {
            Some(_) => block.replacen(
                &format!("<syllabic>{syl}</syllabic>"),
                &format!("<syllabic>{wanted}</syllabic>"),
                1,
            ),
            None => block.replacen("<text>", &format!("<syllabic>{wanted}</syllabic><text>"), 1),
        };
        let mut out = String::with_capacity(xml.len() + 16);
        out.push_str(&xml[..s + ls]);
        out.push_str(&patched);
        out.push_str(&xml[s + le..]);
        return out;
    }
    xml.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(text: &str, x: f32, width: f32) -> PageTextToken {
        PageTextToken {
            text: text.to_string(),
            x,
            width,
            baseline: 100.0,
            font_px: 20.0,
            is_italic: false,
            from_scan: false,
        }
    }

    #[test]
    fn syllables_keep_text_verbatim_and_convert_only_edge_hyphens_and_extenders() {
        let tokens = vec![
            tok("Glo-", 0.0, 40.0),
            tok("ri", 60.0, 20.0),
            tok("-", 90.0, 6.0),
            tok("a___", 110.0, 60.0),
            tok("peut-être,", 200.0, 90.0),
            tok("l'a‿mour", 320.0, 80.0),
            tok("_", 410.0, 30.0),
        ];
        let refs: Vec<&PageTextToken> = tokens.iter().collect();
        let syl = tokens_to_syllables(&refs);
        let texts: Vec<&str> = syl.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Glo", "ri", "a", "peut-être,", "l'a‿mour"]);
        assert!(syl[0].hyphen_after);
        assert!(syl[1].hyphen_after);
        assert!(!syl[2].hyphen_after && syl[2].extend);
        assert!(!syl[3].hyphen_after && !syl[3].extend);
        assert!(syl[4].extend);
        // « Glo- » : la géométrie est réduite au seul « Glo ».
        assert!((syl[0].width - 30.0).abs() < 0.01);
    }

    #[test]
    fn glyphs_placed_one_by_one_are_merged_into_words_but_spaced_words_are_not() {
        // « Ne » posé lettre par lettre (écart nul), puis « ver » à une espace (0,28 em) de distance.
        let toks = vec![
            tok("N", 0.0, 14.0),
            tok("e", 14.0, 11.0),
            tok("ver", 30.6, 30.0),
            tok("-", 70.0, 6.0),
            tok("more", 100.0, 40.0),
        ];
        let refs: Vec<&PageTextToken> = toks.iter().collect();
        let merged = merge_adjacent_glyph_tokens(&refs);
        let texts: Vec<&str> = merged.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["Ne", "ver", "-", "more"]);
        assert!((merged[0].width - 25.0).abs() < 0.01);

        // Deux mots complets très serrés (« it » + « seems ») restent distincts.
        let toks = vec![tok("it", 0.0, 10.0), tok("seems", 11.0, 40.0)];
        let refs: Vec<&PageTextToken> = toks.iter().collect();
        assert_eq!(merge_adjacent_glyph_tokens(&refs).len(), 2);
    }

    #[test]
    fn monotone_alignment_skips_melisma_notes() {
        // Syllabes sous les notes 0, 3 et 4 (notes 1–2 = mélisme).
        let sylls = [10.0, 70.0, 90.0];
        let notes = [10.0, 30.0, 50.0, 70.0, 90.0];
        let out = monotone_align(&sylls, &notes, 15.0, 30.0);
        assert_eq!(out, vec![Some(0), Some(3), Some(4)]);
    }

    #[test]
    fn drawn_hyphen_and_extender_are_detected_from_pixels() {
        let (w, h) = (400u32, 200u32);
        let mut gray = vec![255u8; (w * h) as usize];
        let mut ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    gray[(y * w + x) as usize] = 0;
                }
            }
        };
        // Tiret dessiné entre « glo » (fin x=60) et « ri » (début x=100), à mi-hauteur d'x.
        ink(74, 86, 94, 95);
        // Trait de prolongation après « a » (fin x=160), sur la ligne de base.
        ink(164, 260, 101, 101);
        let mut line = LyricLine {
            baseline: 100.0,
            font_px: 20.0,
            syllables: vec![
                Syllable { text: "glo".into(), left: 30.0, width: 30.0, hyphen_after: false, extend: false },
                Syllable { text: "ri".into(), left: 100.0, width: 20.0, hyphen_after: false, extend: false },
                Syllable { text: "a".into(), left: 150.0, width: 10.0, hyphen_after: false, extend: false },
                Syllable { text: "men".into(), left: 300.0, width: 40.0, hyphen_after: false, extend: false },
            ],
        };
        detect_drawn_hyphens_and_extenders(&mut line, &gray, w, h, 390.0, true);
        assert!(line.syllables[0].hyphen_after);
        assert!(!line.syllables[1].hyphen_after && !line.syllables[1].extend);
        assert!(line.syllables[2].extend && !line.syllables[2].hyphen_after);
        assert!(!line.syllables[3].extend);
    }

    /// PDF vectoriel minimal : 1 portée, 6 noires (têtes + hampes), paroles Helvetica
    /// « Glo- ri – a____ men. » avec un tiret texte, un tiret dessiné et une prolongation dessinée.
    fn build_lyrics_pdf() -> Vec<u8> {
        let mut c = String::from("0 0 0 RG 0 0 0 rg 0.8 w\n");
        for line in 0..5 {
            let y = 700.0 - (line as f32) * 6.0;
            c.push_str(&format!("60 {y:.1} m 535 {y:.1} l S\n"));
        }
        let k = 0.5523f32;
        let (rx, ry, cy) = (3.9f32, 2.9f32, 688.0f32);
        for cx in [150.0f32, 210.0, 270.0, 330.0, 390.0, 450.0] {
            c.push_str(&format!(
                "{:.2} {cy:.2} m {:.2} {:.2} {:.2} {:.2} {cx:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {cy:.2} c {:.2} {:.2} {:.2} {:.2} {cx:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {cy:.2} c f\n",
                cx + rx,
                cx + rx, cy + k * ry, cx + k * rx, cy + ry, cy + ry,
                cx - k * rx, cy + ry, cx - rx, cy + k * ry, cx - rx,
                cx - rx, cy - k * ry, cx - k * rx, cy - ry, cy - ry,
                cx + k * rx, cy - ry, cx + rx, cy - k * ry, cx + rx,
            ));
            let sx = cx + rx - 0.4;
            c.push_str(&format!("0.7 w {sx:.2} {cy:.2} m {sx:.2} {:.2} l S 0.8 w\n", cy + 21.0));
        }
        // Tiret dessiné entre « ri » et « a », prolongation dessinée après « a ».
        c.push_str("0.8 w 236 663 m 241 663 l S\n");
        c.push_str("0.8 w 273 659.5 m 395 659.5 l S\n");
        c.push_str("BT /F1 10 Tf 142.6 660 Td (Glo-) Tj ET\n");
        c.push_str("BT /F1 10 Tf 207 660 Td (ri) Tj ET\n");
        c.push_str("BT /F1 10 Tf 266.4 660 Td (a) Tj ET\n");
        c.push_str("BT /F1 10 Tf 439 660 Td (men.) Tj ET\n");
        // Bas de page sous la ligne de paroles, étalé sous les notes : doit être ignoré.
        c.push_str("BT /F1 9 Tf 140 637 Td (Copyright 2025 Editions du Choeur, tous droits) Tj ET\n");

        single_page_pdf(&c, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    }

    fn single_page_pdf(content: &str, font_dict: &str) -> Vec<u8> {
        let objects = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n".to_string(),
            format!("4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n", content.len(), content),
            format!("5 0 obj\n{font_dict}\nendobj\n"),
        ];
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = Vec::new();
        for obj in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj.as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1)
                .as_bytes(),
        );
        pdf
    }

    #[test]
    fn tj_line_is_split_into_words_positioned_with_font_widths_and_kerning() {
        // Police à chasse fixe déclarée : chaque code 32..=126 vaut 500/1000 d'em.
        let widths = vec!["500"; 95].join(" ");
        let font = format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /FirstChar 32 /LastChar 126 /Widths [{widths}] >>"
        );
        // 10 pt : « Glo- » = 20 pt, recul de 3000/1000 em = 30 pt, puis « ri » (10 pt) + espace (5 pt) + « a ».
        let content = "BT /F1 10 Tf 100 600 Td [(Glo-) -3000 (ri a)] TJ (men) Tj ET\n";
        let doc = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(single_page_pdf(content, &font))).expect("pdf");
        let page = &doc.pages()[0];
        let (pw, ph) = page.base_dimensions();
        let tokens = extract_page_text_tokens(page, pw as u32, ph as u32);
        let got: Vec<(String, i32, i32)> = tokens
            .iter()
            .map(|t| (t.text.clone(), t.x.round() as i32, t.width.round() as i32))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Glo-".to_string(), 100, 20),
                ("ri".to_string(), 150, 10),
                ("a".to_string(), 165, 5),
                // `Tj` suivant sans `Td` : enchaîné après la chasse du `TJ` (100 + 20 + 30 + 20).
                ("men".to_string(), 170, 15),
            ]
        );
        assert!((tokens[0].baseline - (ph - 600.0)).abs() < 0.5);
        assert!((tokens[0].font_px - 10.0).abs() < 0.01);
    }

    fn six_quarter_notes_musicxml() -> String {
        let mut xml = String::from(
            "<?xml version=\"1.0\"?>\n<score-partwise version=\"3.1\"><part-list><score-part id=\"P1\"><part-name>S</part-name></score-part></part-list>\n<part id=\"P1\">\n<measure number=\"1\"><attributes><divisions>48</divisions><key><fifths>0</fifths></key><time><beats>6</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>\n",
        );
        for _ in 0..6 {
            xml.push_str("      <note><pitch><step>B</step><octave>4</octave></pitch><duration>48</duration><voice>1</voice><type>quarter</type></note>\n");
        }
        xml.push_str("</measure>\n</part>\n</score-partwise>\n");
        xml
    }

    #[test]
    fn pdf_lyrics_are_placed_under_the_right_notes_with_hyphens_and_melisma() {
        let pdf = build_lyrics_pdf();
        let pages = crate::omr::rasterize_and_analyze_pdf_bytes(&pdf, &mut |_| {})
            .expect("rastérisation");
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        assert_eq!(page.staves.len(), 1, "une portée attendue");
        let texts: Vec<&str> = page.text_tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(&texts[..4], &["Glo-", "ri", "a", "men."]);
        assert!(texts.contains(&"Copyright"));

        let st = &page.staves[0];
        let map = OmrMeasureMap {
            locations: vec![OmrMeasureLocation {
                part_id: "P1".into(),
                measure_number: 1,
                page_number: page.page_number,
                system_index: 0,
                staff_index: 0,
                measure_in_staff: 0,
                total_measures_in_staff: 1,
                x0_norm: st.x_min as f32 / page.width as f32,
                x1_norm: st.x_max as f32 / page.width as f32,
                y_top_norm: st.y_top as f32 / page.height as f32,
                y_bottom_norm: st.y_bottom as f32 / page.height as f32,
                clef: "clef_G2".into(),
                key_fifths: 0,
                time_beats: 6,
                time_beat_type: 4,
            }],
        };
        // Les abscisses des notes proviennent des têtes réellement détectées (pas de l'estimation).
        let measures = parse_part_measures(&six_quarter_notes_musicxml(), "P1");
        let locs: Vec<&OmrMeasureLocation> = map.locations.iter().collect();
        let slots = build_staff_slots(page, st, &locs, &measures);
        let px_per_pt = page.width as f32 / 595.0;
        for (slot, expected_pt) in slots.iter().zip([150.0f32, 210.0, 270.0, 330.0, 390.0, 450.0]) {
            assert!(
                (slot.x - expected_pt * px_per_pt).abs() < 0.5 * st.unit_size(),
                "tête attendue à {expected_pt} pt, trouvée à {:.1} pt",
                slot.x / px_per_pt
            );
        }

        let (xml, report) = apply_pdf_lyrics_to_musicxml(&six_quarter_notes_musicxml(), &pages, &map);
        assert_eq!(report.syllables_placed, 4);
        assert_eq!(report.parts_with_lyrics, 1);

        let notes: Vec<&str> = xml.split("<note>").skip(1).collect();
        assert_eq!(notes.len(), 6);
        assert!(notes[0].contains("<syllabic>begin</syllabic><text>Glo</text>"), "{}", notes[0]);
        assert!(notes[1].contains("<syllabic>middle</syllabic><text>ri</text>"), "{}", notes[1]);
        assert!(notes[2].contains("<syllabic>end</syllabic><text>a</text><extend/>"), "{}", notes[2]);
        assert!(!notes[3].contains("<lyric"), "mélisme : {}", notes[3]);
        assert!(!notes[4].contains("<lyric"), "mélisme : {}", notes[4]);
        assert!(notes[5].contains("<syllabic>single</syllabic><text>men.</text>"), "{}", notes[5]);
        // Une seule ligne de paroles par portée : le bas de page n'est pas importé.
        assert!(!xml.contains("Copyright") && !xml.contains("Editions") && !xml.contains("number=\"2\""));
    }

    fn note_xml(step: &str, lyric: &str) -> String {
        format!("      <note><pitch><step>{step}</step><octave>4</octave></pitch><duration>48</duration><voice>1</voice><type>quarter</type>{lyric}</note>\n")
    }

    fn lyr(n: u8, syl: &str, text: &str) -> String {
        format!("<lyric number=\"{n}\"><syllabic>{syl}</syllabic><text>{text}</text></lyric>")
    }

    /// 3 mesures 2/4 : « Ky- | -ri- e | e- lei- » (couplet 1) + un 2e couplet sur la mesure 2.
    fn kyrie_score() -> String {
        let mut xml = String::from("<score-partwise version=\"3.1\"><part id=\"P1\">\n<measure number=\"1\"><attributes><divisions>48</divisions><key><fifths>0</fifths></key><time><beats>2</beats><beat-type>4</beat-type></time><clef><sign>G</sign><line>2</line></clef></attributes>\n");
        xml.push_str(&note_xml("C", &lyr(1, "begin", "Ky")));
        xml.push_str(&note_xml("D", ""));
        xml.push_str("</measure>\n<measure number=\"2\">\n");
        xml.push_str(&note_xml("E", &format!("{}{}", lyr(1, "middle", "ri"), lyr(2, "single", "Glo"))));
        xml.push_str(&note_xml("F", &lyr(1, "end", "e")));
        xml.push_str("</measure>\n<measure number=\"3\">\n");
        xml.push_str(&note_xml("G", &lyr(1, "begin", "e")));
        xml.push_str(&note_xml("A", &lyr(1, "end", "lei")));
        xml.push_str("</measure>\n</part></score-partwise>\n");
        xml
    }

    fn notes_of_measure(xml: &str, ordinal: usize) -> Vec<String> {
        let (s, e) = measure_range(xml, "P1", ordinal).unwrap();
        xml[s..e].split("<note>").skip(1).map(str::to_string).collect()
    }

    #[test]
    fn measure_editor_round_trips_lyrics_in_printed_form() {
        let xml = kyrie_score();
        let ctx = crate::homr_musicxml::extract_editable_measure_from_musicxml(&xml, "P1", 2).unwrap();
        let shown: Vec<Option<&str>> = ctx.events.iter().map(|e| e.lyric.as_deref()).collect();
        assert_eq!(shown, vec![Some("ri-"), Some("e")]);
        assert_eq!(
            crate::homr_musicxml::extract_editable_measure_from_musicxml(&xml, "P1", 1).unwrap().events[0].lyric.as_deref(),
            Some("Ky-")
        );

        // Correction : hauteur changée, « ri- » → « ri- » inchangé, « e » → « e, » (ponctuation conservée).
        let mut events = ctx.events.clone();
        events[0].step = "B".into();
        events[1].lyric = Some("e,".into());
        let updated = crate::homr_musicxml::replace_measure_in_musicxml(&xml, "P1", 2, &events).unwrap();
        let m2 = notes_of_measure(&updated, 2);
        assert!(m2[0].contains("<step>B</step>"));
        // Syllabique recalculée avec la mesure 1 (« Ky- » ouvre le mot) : « ri » reste `middle`.
        assert!(m2[0].contains(&lyr(1, "middle", "ri")), "{}", m2[0]);
        // Le 2e couplet est conservé tel quel.
        assert!(m2[0].contains(&lyr(2, "single", "Glo")), "{}", m2[0]);
        assert!(m2[1].contains(&lyr(1, "end", "e,")), "{}", m2[1]);
    }

    #[test]
    fn hyphen_edits_resync_neighbouring_measures() {
        let xml = kyrie_score();
        // En mesure 2, « e » devient « e- » : le mot continue en mesure 3.
        let mut events = crate::homr_musicxml::extract_editable_measure_from_musicxml(&xml, "P1", 2).unwrap().events;
        events[1].lyric = Some("e-".into());
        let updated = crate::homr_musicxml::replace_measure_in_musicxml(&xml, "P1", 2, &events).unwrap();
        assert!(notes_of_measure(&updated, 2)[1].contains(&lyr(1, "middle", "e")));
        // La 1re syllabe de la mesure 3 passe de `begin` à `middle`.
        assert!(notes_of_measure(&updated, 3)[0].contains(&lyr(1, "middle", "e")), "{:?}", notes_of_measure(&updated, 3));

        // Suppression de la parole de « ri- » et retrait du tiret de « Ky- » en mesure 1.
        let mut m1 = crate::homr_musicxml::extract_editable_measure_from_musicxml(&updated, "P1", 1).unwrap().events;
        m1[0].lyric = Some("Ky".into());
        let updated = crate::homr_musicxml::replace_measure_in_musicxml(&updated, "P1", 1, &m1).unwrap();
        assert!(notes_of_measure(&updated, 1)[0].contains(&lyr(1, "single", "Ky")));
        // « ri » ne fait plus suite à un mot : `middle` → `begin`.
        assert!(notes_of_measure(&updated, 2)[0].contains(&lyr(1, "begin", "ri")));

        let mut m2 = crate::homr_musicxml::extract_editable_measure_from_musicxml(&updated, "P1", 2).unwrap().events;
        m2[0].lyric = None;
        m2[1].lyric = Some("   ".into());
        let updated = crate::homr_musicxml::replace_measure_in_musicxml(&updated, "P1", 2, &m2).unwrap();
        let n2 = notes_of_measure(&updated, 2);
        assert!(!n2[0].contains("<lyric number=\"1\"") && n2[0].contains(&lyr(2, "single", "Glo")));
        assert!(!n2[1].contains("<lyric"));
        // Plus rien n'ouvre de mot avant la mesure 3 (Ky est `single`) : « e » redevient `begin`.
        assert!(notes_of_measure(&updated, 3)[0].contains(&lyr(1, "begin", "e")));
    }

    #[test]
    fn printed_form_keeps_inner_hyphens_and_symbols() {
        assert_eq!(parse_lyric_display("Glo-"), Some(("Glo".into(), true, false)));
        assert_eq!(parse_lyric_display("a_"), Some(("a".into(), false, true)));
        assert_eq!(parse_lyric_display("peut-être,"), Some(("peut-être,".into(), false, false)));
        assert_eq!(parse_lyric_display("l'a‿mour-"), Some(("l'a‿mour".into(), true, false)));
        assert_eq!(parse_lyric_display("-"), None);
        assert_eq!(parse_lyric_display("  "), None);
    }

    /// Banc manuel sur de vrais PDF (lent, nécessite les modèles) :
    /// `LYRICS_PDF_DIR=… LYRICS_MODELS_DIR=… cargo test --release --lib real_pdf_lyrics -- --ignored --nocapture`
    #[test]
    #[ignore]
    #[cfg(unix)]
    fn real_pdf_lyrics_report() {
        let (Ok(pdf_dir), Ok(models_dir)) =
            (std::env::var("LYRICS_PDF_DIR"), std::env::var("LYRICS_MODELS_DIR"))
        else {
            return;
        };
        let mut entries: Vec<_> = std::fs::read_dir(&pdf_dir)
            .expect("dossier PDF")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "pdf").unwrap_or(false))
            .collect();
        entries.sort();
        for pdf in entries {
            let name = pdf.file_stem().unwrap().to_string_lossy().to_string();
            let data_dir = std::path::Path::new(&pdf_dir).join("out").join(&name);
            let _ = std::fs::create_dir_all(&data_dir);
            // models/homr → modèles des notes ; models/lyrics → lecture des paroles (optionnel).
            let models_root = data_dir.join("models");
            let _ = std::fs::create_dir_all(&models_root);
            let homr_link = models_root.join("homr");
            if !homr_link.exists() {
                std::os::unix::fs::symlink(std::path::Path::new(&models_dir).join("homr"), &homr_link)
                    .expect("lien modèles");
            }
            if let Ok(ocr_dir) = std::env::var("LYRICS_OCR_DIR") {
                let lyrics_link = models_root.join("lyrics");
                if !lyrics_link.exists() {
                    std::os::unix::fs::symlink(&ocr_dir, &lyrics_link).expect("lien paroles");
                }
            }
            let result = match crate::omr::import_pdf_portable(&pdf, &data_dir, |_| {}) {
                Ok(r) => r,
                Err(e) => {
                    println!("=== {name} : échec {e}");
                    continue;
                }
            };
            let payload = crate::books::load_project(std::path::Path::new(&result.summary.file_path))
                .expect("lecture .choral");
            let xml = payload.musicxml;
            println!("=== {name} — {}", result.lyrics.message);
            for part in xml.split("<part id=\"").skip(1) {
                let pid = &part[..part.find('"').unwrap_or(0)];
                let mut words = String::new();
                let mut count = 0usize;
                for lyr in part.split("<lyric number=\"1\">").skip(1) {
                    let syl = lyr.split("<syllabic>").nth(1).and_then(|r| r.split('<').next()).unwrap_or("");
                    let text = lyr.split("<text>").nth(1).and_then(|r| r.split('<').next()).unwrap_or("");
                    let ext = lyr.split("</lyric>").next().map(|b| b.contains("<extend/>")).unwrap_or(false);
                    count += 1;
                    words.push_str(text);
                    if ext {
                        words.push('_');
                    }
                    words.push_str(if matches!(syl, "begin" | "middle") { "-" } else { " " });
                }
                let preview: String = words.chars().take(220).collect();
                println!("  {pid}: {count} syllabes | {preview}");
            }
        }
    }

    /// Banc de diagnostic du placement des paroles sur une partition déjà importée :
    /// `LYRICS_CHORAL_DIR=<dossier dézippé du .choral> LYRICS_DATA_DIR=<données appli> LYRICS_DEBUG=1
    ///  cargo test --release --lib placement_debug -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn placement_debug() {
        let (Ok(dir), Ok(data)) = (std::env::var("LYRICS_CHORAL_DIR"), std::env::var("LYRICS_DATA_DIR")) else {
            return;
        };
        let dir = std::path::Path::new(&dir);
        let pdf = std::fs::read(dir.join("source.pdf")).unwrap();
        let map: OmrMeasureMap =
            serde_json::from_str(&std::fs::read_to_string(dir.join("omr_map.json")).unwrap()).unwrap();
        let xml = std::fs::read_to_string(dir.join("score.musicxml")).unwrap();
        let re = regex_lite_strip(&xml);
        let dpi: u32 = std::env::var("LYRICS_DPI").ok().and_then(|v| v.parse().ok()).unwrap_or(350);
        let mut pages =
            crate::omr::rasterize_and_analyze_pdf_bytes_with_options(&pdf, dpi, 4, true, &mut |_| {}).unwrap();
        let mut reader =
            crate::lyrics_ocr::LyricsOcr::load(&crate::lyrics_ocr::lyrics_models_dir(std::path::Path::new(&data)))
                .unwrap();
        let only: Option<usize> = std::env::var("LYRICS_PAGE").ok().and_then(|v| v.parse().ok());
        for page in pages.iter_mut() {
            if page.text_tokens.is_empty() && only.map(|p| p == page.page_number).unwrap_or(true) {
                page.text_tokens = reader.read_page_tokens(page);
            }
        }
        let (out, report) = apply_pdf_lyrics_to_musicxml(&re, &pages, &map);
        std::fs::write(dir.join("debug.musicxml"), out).unwrap();
        println!("{} syllabes placées", report.syllables_placed);
    }

    fn regex_lite_strip(xml: &str) -> String {
        let mut out = String::with_capacity(xml.len());
        let mut rest = xml;
        while let Some(i) = rest.find("<lyric") {
            out.push_str(&rest[..i]);
            let j = rest[i..].find("</lyric>").map(|j| i + j + 8).unwrap_or(rest.len());
            rest = &rest[j..];
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn italic_directions_are_dropped_but_roman_words_are_kept() {
        assert!(is_italic_direction("cresc."));
        assert!(is_italic_direction("rit."));
        assert!(!is_italic_direction("Gloria"));
        assert!(is_verse_number("2."));
        assert!(!is_verse_number("a"));
    }
}
