use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::homr_musicxml::extract_tempo_from_musicxml;
use crate::models::{
    BookPayload, BookSummary, MixMode, OmrMeasureMap, PartConfig, ProjectMeta, ProjectPayload,
    CURRENT_SCHEMA_VERSION,
};

const BOOKS_SUBDIR: &str = "books";
const SCORES_SUBDIR: &str = "scores";

/// Charge un projet `.choral` (archive ZIP contenant `meta.json` et `score.musicxml`)
/// ou, à défaut, un fichier `.musicxml` / `.xml` brut.
pub fn load_project(path: &Path) -> Result<ProjectPayload, String> {
    if !path.exists() {
        return Err(format!("Fichier introuvable : {}", path.display()));
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "musicxml" || ext == "xml" {
        let musicxml = fs::read_to_string(path)
            .map_err(|err| format!("Impossible de lire le MusicXML : {err}"))?;
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Partition sans titre")
            .to_string();

        let detected_bpm = extract_tempo_from_musicxml(&musicxml).unwrap_or(90.0);
        let meta = ProjectMeta {
            schema_version: CURRENT_SCHEMA_VERSION,
            title,
            bpm: detected_bpm,
            transposition_semitones: 0,
            parts: default_satb_parts(),
        };

        return Ok(ProjectPayload {
            path: path.to_string_lossy().to_string(),
            meta,
            musicxml,
        });
    }

    let file =
        File::open(path).map_err(|err| format!("Impossible d'ouvrir {}: {err}", path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| format!("Archive .choral invalide ({}): {err}", path.display()))?;

    let meta_json = read_zip_entry_to_string(&mut archive, "meta.json")?;
    let meta: ProjectMeta = serde_json::from_str(&meta_json)
        .map_err(|err| format!("meta.json invalide dans {}: {err}", path.display()))?;

    let musicxml = read_zip_entry_to_string(&mut archive, "score.musicxml")?;

    Ok(ProjectPayload {
        path: path.to_string_lossy().to_string(),
        meta,
        musicxml,
    })
}

/// Enregistre un projet au format `.choral` (archive ZIP).
/// Si `musicxml` est `None`, conserve le `score.musicxml` existant de l'archive cible.
/// Conserve également `source.pdf` s'il était présent.
pub fn save_project(
    path: &Path,
    meta: &ProjectMeta,
    musicxml: Option<&str>,
) -> Result<(), String> {
    save_project_with_source_pdf(path, meta, musicxml, None)
}

/// Enregistre un projet sous un nouveau chemin (`Sauvegarder sous...`) :
/// - Si la destination finit par `.musicxml` ou `.xml`, écrit le MusicXML brut ;
/// - Sinon écrit une archive `.choral` complète en copiant `source.pdf` et `omr_map.json`
///   depuis `src_path` s'ils existent.
pub fn save_project_as(
    src_path: Option<&Path>,
    dest_path: &Path,
    meta: &ProjectMeta,
    musicxml: Option<&str>,
) -> Result<(), String> {
    let ext = dest_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "musicxml" || ext == "xml" {
        let xml_body = if let Some(xml) = musicxml {
            xml.to_string()
        } else if let Some(src) = src_path {
            load_project(src)?.musicxml
        } else {
            return Err("Aucun contenu MusicXML à enregistrer.".to_string());
        };
        if let Some(parent) = dest_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("Impossible de créer le dossier cible : {err}"))?;
            }
        }
        return fs::write(dest_path, xml_body.as_bytes())
            .map_err(|err| format!("Impossible d'écrire {}: {err}", dest_path.display()));
    }

    let preserved_pdf = src_path.and_then(|s| read_project_source_pdf(s).ok().flatten());
    let preserved_map = src_path.and_then(|s| read_project_omr_map(s).ok().flatten());
    save_project_full(
        dest_path,
        meta,
        musicxml,
        preserved_pdf.as_deref(),
        preserved_map.as_ref(),
    )
}

/// Variante permettant d'embarquer explicitement un `source.pdf` original dans le `.choral`.
pub fn save_project_with_source_pdf(
    path: &Path,
    meta: &ProjectMeta,
    musicxml: Option<&str>,
    source_pdf: Option<&[u8]>,
) -> Result<(), String> {
    save_project_full(path, meta, musicxml, source_pdf, None)
}

/// Variante complète embarquant `meta.json`, `score.musicxml`, `source.pdf` et `omr_map.json`.
/// Un seul enregistrement de partition à la fois : les commandes natives tournent en parallèle,
/// et deux écritures simultanées du même `.choral` (enregistrement automatique de l'édition
/// + Fichier > Enregistrer) se marchaient dessus.
static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn save_project_full(
    path: &Path,
    meta: &ProjectMeta,
    musicxml: Option<&str>,
    source_pdf: Option<&[u8]>,
    omr_map: Option<&OmrMeasureMap>,
) -> Result<(), String> {
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // L'archive existante reste ouverte pendant l'écriture : le PDF original y est recopié tel
    // quel (sans le décompresser ni le recompresser), ce qui rend l'enregistrement quasi
    // instantané même avec un gros PDF. On écrit dans un fichier temporaire puis on le renomme.
    let mut existing: Option<ZipArchive<File>> = if path.exists() {
        File::open(path).ok().and_then(|f| ZipArchive::new(f).ok())
    } else {
        None
    };

    let preserved_musicxml = match (musicxml, existing.as_mut()) {
        (None, Some(archive)) => read_zip_entry_to_string(archive, "score.musicxml").ok(),
        _ => None,
    };
    let preserved_omr_map = match (omr_map, existing.as_mut()) {
        (None, Some(archive)) => read_zip_entry_to_string(archive, "omr_map.json").ok(),
        _ => None,
    };

    let final_musicxml = musicxml
        .map(str::to_string)
        .or(preserved_musicxml)
        .unwrap_or_default();

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("Impossible de créer le dossier cible : {err}"))?;
        }
    }

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "projet.choral".to_string());
    let tmp_path = path.with_file_name(format!(".{file_name}.enregistrement"));
    let out_file = File::create(&tmp_path)
        .map_err(|err| format!("Impossible de créer {}: {err}", tmp_path.display()))?;
    let mut writer = ZipWriter::new(out_file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    // Un PDF est déjà compressé : le recompresser coûte cher et ne gagne presque rien.
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    let write_result = (|| -> Result<(), String> {
        let meta_bytes = serde_json::to_vec_pretty(meta)
            .map_err(|err| format!("Sérialisation meta.json : {err}"))?;
        writer
            .start_file("meta.json", options)
            .map_err(|err| format!("Écriture meta.json : {err}"))?;
        writer
            .write_all(&meta_bytes)
            .map_err(|err| format!("Écriture meta.json : {err}"))?;

        writer
            .start_file("score.musicxml", options)
            .map_err(|err| format!("Écriture score.musicxml : {err}"))?;
        writer
            .write_all(final_musicxml.as_bytes())
            .map_err(|err| format!("Écriture score.musicxml : {err}"))?;

        if let Some(pdf_bytes) = source_pdf {
            writer
                .start_file("source.pdf", stored)
                .map_err(|err| format!("Écriture source.pdf : {err}"))?;
            writer
                .write_all(pdf_bytes)
                .map_err(|err| format!("Écriture source.pdf : {err}"))?;
        } else if let Some(archive) = existing.as_mut() {
            if let Ok(entry) = archive.by_name("source.pdf") {
                writer
                    .raw_copy_file(entry)
                    .map_err(|err| format!("Copie source.pdf : {err}"))?;
            }
        }

        let final_omr_map_json = if let Some(map) = omr_map {
            Some(
                serde_json::to_string_pretty(map)
                    .map_err(|err| format!("Sérialisation omr_map.json : {err}"))?,
            )
        } else {
            preserved_omr_map
        };
        if let Some(map_json) = final_omr_map_json {
            writer
                .start_file("omr_map.json", options)
                .map_err(|err| format!("Écriture omr_map.json : {err}"))?;
            writer
                .write_all(map_json.as_bytes())
                .map_err(|err| format!("Écriture omr_map.json : {err}"))?;
        }

        writer
            .finish()
            .map_err(|err| format!("Finalisation archive .choral : {err}"))?;
        Ok(())
    })();

    // Ferme l'archive d'origine avant de la remplacer (obligatoire sous Windows).
    drop(existing);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    fs::rename(&tmp_path, path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        format!("Impossible d'enregistrer {}: {err}", path.display())
    })?;

    Ok(())
}

/// Lit la table de localisation `omr_map.json` embarquée dans un `.choral`, si présente.
pub fn read_project_omr_map(path: &Path) -> Result<Option<OmrMeasureMap>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "choral" && ext != "zip" {
        return Ok(None);
    }
    let file =
        File::open(path).map_err(|err| format!("Impossible d'ouvrir {}: {err}", path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| format!("Archive .choral invalide : {err}"))?;
    match read_zip_entry_to_string(&mut archive, "omr_map.json") {
        Ok(json) => Ok(serde_json::from_str::<OmrMeasureMap>(&json).ok()),
        Err(_) => Ok(None),
    }
}

/// Lit le `source.pdf` embarqué dans une archive `.choral`, s'il existe.
pub fn read_project_source_pdf(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "choral" && ext != "zip" {
        return Ok(None);
    }

    let file =
        File::open(path).map_err(|err| format!("Impossible d'ouvrir {}: {err}", path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| format!("Archive .choral invalide : {err}"))?;

    match read_zip_entry_to_bytes(&mut archive, "source.pdf") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(_) => Ok(None),
    }
}

/// Liste tous les Books locaux (`books/*.json`) triés du plus récent au plus ancien.
pub fn list_books(data_dir: &Path) -> Result<Vec<BookPayload>, String> {
    let books_dir = ensure_subdir(data_dir, BOOKS_SUBDIR)?;
    let mut books = Vec::new();

    let entries = fs::read_dir(&books_dir)
        .map_err(|err| format!("Impossible de lire le dossier books : {err}"))?;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match fs::read_to_string(&path)
            .map_err(|err| err.to_string())
            .and_then(|raw| serde_json::from_str::<BookPayload>(&raw).map_err(|e| e.to_string()))
        {
            Ok(mut book) => {
                relocate_book_items(data_dir, &mut book);
                books.push(book)
            }
            Err(err) => log::warn!("Book ignoré ({}): {err}", path.display()),
        }
    }

    books.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(books)
}

/// Sauvegarde un Book au format JSON dans `books/<book_id>.json`.
pub fn save_book(data_dir: &Path, book: &BookPayload) -> Result<(), String> {
    let safe_id = sanitize_id(&book.book_id)?;
    let books_dir = ensure_subdir(data_dir, BOOKS_SUBDIR)?;
    let target_path = books_dir.join(format!("{safe_id}.json"));

    let payload = serde_json::to_string_pretty(book)
        .map_err(|err| format!("Sérialisation book.json : {err}"))?;
    fs::write(&target_path, payload)
        .map_err(|err| format!("Écriture {}: {err}", target_path.display()))
}

/// Exporte un Book et ses fichiers `.choral` référencés dans une archive `.choralbook` (ZIP).
pub fn export_choralbook(data_dir: &Path, book_id: &str, dest_path: &Path) -> Result<(), String> {
    let safe_id = sanitize_id(book_id)?;
    let book_path = ensure_subdir(data_dir, BOOKS_SUBDIR)?.join(format!("{safe_id}.json"));

    let book_raw = fs::read_to_string(&book_path)
        .map_err(|err| format!("Book '{book_id}' introuvable : {err}"))?;
    let book: BookPayload =
        serde_json::from_str(&book_raw).map_err(|err| format!("Book JSON invalide : {err}"))?;

    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("Impossible de créer le dossier de destination : {err}"))?;
        }
    }

    let out_file = File::create(dest_path)
        .map_err(|err| format!("Impossible de créer {}: {err}", dest_path.display()))?;
    let mut writer = ZipWriter::new(out_file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    writer
        .start_file("book.json", options)
        .map_err(|err| format!("Écriture book.json dans .choralbook : {err}"))?;
    // Le fichier où ce Book est enregistré n'a de sens que sur cet ordinateur.
    let shared = BookPayload { document_path: None, ..book.clone() };
    let shared_raw = serde_json::to_string_pretty(&shared)
        .map_err(|err| format!("Sérialisation book.json : {err}"))?;
    writer
        .write_all(shared_raw.as_bytes())
        .map_err(|err| format!("Écriture book.json dans .choralbook : {err}"))?;

    for item in &book.items {
        let candidate = resolve_score_path(data_dir, &item.file_path);
        if candidate.is_file() {
            let file_name = candidate
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("score.choral");
            let archive_entry_name = format!("{SCORES_SUBDIR}/{file_name}");
            let bytes = fs::read(&candidate)
                .map_err(|err| format!("Lecture {}: {err}", candidate.display()))?;

            writer
                .start_file(archive_entry_name, options)
                .map_err(|err| format!("Ajout partition au .choralbook : {err}"))?;
            writer
                .write_all(&bytes)
                .map_err(|err| format!("Écriture partition dans .choralbook : {err}"))?;
        } else {
            log::warn!(
                "Partition référencée introuvable lors de l'export : {}",
                candidate.display()
            );
        }
    }

    writer
        .finish()
        .map_err(|err| format!("Finalisation .choralbook : {err}"))?;
    Ok(())
}

/// Importe une archive `.choralbook`, extrait les `.choral` dans `scores/`
/// et enregistre `book.json` dans `books/`.
pub fn import_choralbook(data_dir: &Path, src_path: &Path) -> Result<BookSummary, String> {
    let file = File::open(src_path)
        .map_err(|err| format!("Impossible d'ouvrir {}: {err}", src_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| format!("Archive .choralbook invalide : {err}"))?;

    let book_raw = read_zip_entry_to_string(&mut archive, "book.json")?;
    let book: BookPayload = serde_json::from_str(&book_raw)
        .map_err(|err| format!("book.json invalide dans .choralbook : {err}"))?;

    let scores_dir = ensure_subdir(data_dir, SCORES_SUBDIR)?;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| format!("Lecture entrée ZIP #{index} : {err}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };

        let is_score_file = enclosed
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            == Some(SCORES_SUBDIR);

        if is_score_file {
            if let Some(file_name) = enclosed.file_name() {
                let target = scores_dir.join(file_name);
                let mut buffer = Vec::new();
                entry
                    .read_to_end(&mut buffer)
                    .map_err(|err| format!("Extraction partition : {err}"))?;
                fs::write(&target, buffer)
                    .map_err(|err| format!("Écriture {}: {err}", target.display()))?;
            }
        }
    }

    let mut book = book;
    for item in &mut book.items {
        let name = score_file_name(&item.file_path);
        if !name.is_empty() {
            item.file_path = scores_dir.join(name).to_string_lossy().into_owned();
        }
    }
    save_book(data_dir, &book)?;

    Ok(BookSummary {
        book_id: book.book_id,
        title: book.title,
        item_count: book.items.len(),
        updated_at: book.updated_at,
    })
}

fn ensure_subdir(base: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = base.join(name);
    fs::create_dir_all(&dir)
        .map_err(|err| format!("Impossible de créer le dossier {}: {err}", dir.display()))?;
    Ok(dir)
}

fn sanitize_id(id: &str) -> Result<String, String> {
    let sanitized: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if sanitized.is_empty() {
        return Err("Identifiant de Book invalide".to_string());
    }
    Ok(sanitized)
}

/// Nom du fichier `.choral` d'un chemin enregistré, quel que soit le système qui l'a écrit
/// (séparateurs `/` ou `\\`).
fn score_file_name(file_path: &str) -> &str {
    file_path.rsplit(['/', '\\']).next().unwrap_or("")
}

/// Repointe vers `scores/` les partitions d'un Book dont le chemin n'existe plus sur cette
/// machine (Book importé d'un autre ordinateur avant la correction de l'import).
fn relocate_book_items(data_dir: &Path, book: &mut BookPayload) {
    let scores_dir = data_dir.join(SCORES_SUBDIR);
    for item in &mut book.items {
        if resolve_score_path(data_dir, &item.file_path).is_file() {
            continue;
        }
        let name = score_file_name(&item.file_path);
        if name.is_empty() {
            continue;
        }
        let candidate = scores_dir.join(name);
        if candidate.is_file() {
            item.file_path = candidate.to_string_lossy().into_owned();
        }
    }
}

fn resolve_score_path(data_dir: &Path, file_path: &str) -> PathBuf {
    let path = PathBuf::from(file_path);
    if path.is_absolute() {
        path
    } else {
        data_dir.join(path)
    }
}

fn read_zip_entry_to_string(
    archive: &mut ZipArchive<File>,
    entry_name: &str,
) -> Result<String, String> {
    let mut entry = archive
        .by_name(entry_name)
        .map_err(|err| format!("Entrée '{entry_name}' manquante dans l'archive : {err}"))?;
    let mut content = String::new();
    entry
        .read_to_string(&mut content)
        .map_err(|err| format!("Lecture '{entry_name}' : {err}"))?;
    Ok(content)
}

fn read_zip_entry_to_bytes(
    archive: &mut ZipArchive<File>,
    entry_name: &str,
) -> Result<Vec<u8>, String> {
    let mut entry = archive
        .by_name(entry_name)
        .map_err(|err| format!("Entrée '{entry_name}' manquante : {err}"))?;
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Lecture '{entry_name}' : {err}"))?;
    Ok(bytes)
}

fn default_satb_parts() -> Vec<PartConfig> {
    vec![
        PartConfig {
            part_id: "P1".to_string(),
            label: "Soprano".to_string(),
            midi_channel: 0,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        },
        PartConfig {
            part_id: "P2".to_string(),
            label: "Alto".to_string(),
            midi_channel: 1,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        },
        PartConfig {
            part_id: "P3".to_string(),
            label: "Ténor".to_string(),
            midi_channel: 2,
            gm_program: 0,
            octave_offset: -1,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        },
        PartConfig {
            part_id: "P4".to_string(),
            label: "Basse".to_string(),
            midi_channel: 3,
            gm_program: 0,
            octave_offset: 0,
            mix_mode: MixMode::Normal,
            volume: 1.0,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wtp-books-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Réenregistrer une partition (mode édition) garde le PDF original, recopié tel quel.
    #[test]
    fn resaving_keeps_source_pdf() {
        let dir = fresh_dir("resave");
        let path = dir.join("chant.choral");
        let meta = ProjectMeta {
            schema_version: CURRENT_SCHEMA_VERSION,
            title: "Chant".to_string(),
            bpm: 90.0,
            transposition_semitones: 0,
            parts: default_satb_parts(),
        };
        let pdf: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        save_project_with_source_pdf(&path, &meta, Some("<a/>"), Some(&pdf)).unwrap();
        save_project(&path, &meta, Some("<b/>")).unwrap();
        save_project(&path, &meta, Some("<c/>")).unwrap();
        assert_eq!(read_project_source_pdf(&path).unwrap().as_deref(), Some(pdf.as_slice()));
        assert_eq!(load_project(&path).unwrap().musicxml, "<c/>");
        // Aucun fichier temporaire ne reste à côté de la partition.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    /// Enregistrement automatique de l'édition et Fichier > Enregistrer en même temps :
    /// aucun des deux n'échoue et la partition reste lisible avec son PDF.
    #[test]
    fn simultaneous_saves_do_not_fail() {
        let dir = fresh_dir("concurrent");
        let path = dir.join("chant.choral");
        let meta = ProjectMeta {
            schema_version: CURRENT_SCHEMA_VERSION,
            title: "Chant".to_string(),
            bpm: 90.0,
            transposition_semitones: 0,
            parts: default_satb_parts(),
        };
        let pdf: Vec<u8> = (0..300_000u32).map(|i| (i * 13 % 251) as u8).collect();
        save_project_with_source_pdf(&path, &meta, Some("<a/>"), Some(&pdf)).unwrap();
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let (path, meta) = (path.clone(), meta.clone());
                std::thread::spawn(move || {
                    for i in 0..15 {
                        save_project(&path, &meta, Some(&format!("<v{t}-{i}/>"))).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("enregistrement en échec");
        }
        assert_eq!(read_project_source_pdf(&path).unwrap().as_deref(), Some(pdf.as_slice()));
        assert!(load_project(&path).unwrap().musicxml.starts_with("<v"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    /// Un Book exporté sur un ordinateur puis importé sur un autre retrouve ses partitions,
    /// même si les chemins d'origine (absolus, d'un autre système) n'existent pas ici.
    #[test]
    fn imported_book_points_to_extracted_scores() {
        let src = fresh_dir("src");
        let dst = fresh_dir("dst");
        let scores = ensure_subdir(&src, SCORES_SUBDIR).unwrap();
        fs::write(scores.join("chant-a.choral"), b"A").unwrap();
        fs::write(scores.join("chant-b.choral"), b"B").unwrap();
        let book: BookPayload = serde_json::from_value(serde_json::json!({
            "book_id": "repertoire",
            "title": "Répertoire",
            "updated_at": "2026-12-23",
            "items": [
                { "score_id": "a", "file_path": scores.join("chant-a.choral").to_string_lossy(), "order": 0 },
                { "score_id": "b", "file_path": scores.join("chant-b.choral").to_string_lossy(), "order": 1 }
            ]
        }))
        .unwrap();
        save_book(&src, &book).unwrap();
        let archive = src.join("repertoire.choralbook");
        export_choralbook(&src, "repertoire", &archive).unwrap();
        fs::remove_dir_all(src.join(SCORES_SUBDIR)).unwrap();

        import_choralbook(&dst, &archive).unwrap();
        let books = list_books(&dst).unwrap();
        assert_eq!(books.len(), 1);
        for item in &books[0].items {
            let path = PathBuf::from(&item.file_path);
            assert!(path.starts_with(dst.join(SCORES_SUBDIR)), "{}", item.file_path);
            assert!(path.is_file());
        }

        // Book déjà importé avec des chemins d'un autre ordinateur (Windows ici) : réparé à la lecture.
        let mut broken = books[0].clone();
        broken.book_id = "ancien".into();
        broken.items[0].file_path = r"C:\Users\x\AppData\Roaming\app\scores\chant-a.choral".into();
        save_book(&dst, &broken).unwrap();
        let repaired = list_books(&dst).unwrap().into_iter().find(|b| b.book_id == "ancien").unwrap();
        assert!(PathBuf::from(&repaired.items[0].file_path).is_file());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }
}
