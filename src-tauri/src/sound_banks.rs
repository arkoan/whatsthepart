//! Banques de sons (`.sf2`) : de vraies voix enregistrées à la place du synthétiseur intégré.
//!
//! Les banques sont rangées dans `<app_data_dir>/soundfont/`. Le choix est mémorisé dans
//! `<app_data_dir>/audio_settings.json` et réappliqué au lancement :
//! - `sound_bank: null` (jamais choisi) → première banque trouvée (comportement historique) ;
//! - `sound_bank: ""` → synthétiseur intégré ;
//! - `sound_bank: "Nom.sf2"` → cette banque.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub fn sound_banks_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("soundfont")
}

fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("audio_settings.json")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AudioSettings {
    #[serde(default)]
    sound_bank: Option<String>,
}

fn load_settings(data_dir: &Path) -> AudioSettings {
    fs::read_to_string(settings_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(data_dir: &Path, settings: &AudioSettings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(settings)
        .map_err(|err| format!("Préférences audio : {err}"))?;
    fs::write(settings_path(data_dir), json).map_err(|err| format!("Préférences audio : {err}"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SoundBankInfo {
    pub file_name: String,
    /// Nom lisible (« GeneralUser GS », « FluidR3 GM »…).
    pub display_name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SoundBankState {
    pub banks: Vec<SoundBankInfo>,
    /// Banque utilisée (`None` = synthétiseur intégré).
    pub active: Option<String>,
}

fn display_name(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".sf2").or_else(|| file_name.strip_suffix(".SF2")).unwrap_or(file_name);
    stem.replace(['_', '-'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn list_banks(data_dir: &Path) -> Vec<SoundBankInfo> {
    let mut banks: Vec<SoundBankInfo> = fs::read_dir(sound_banks_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let is_sf2 = path
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("sf2"))
                .unwrap_or(false);
            if !is_sf2 {
                return None;
            }
            let file_name = path.file_name()?.to_str()?.to_string();
            Some(SoundBankInfo {
                display_name: display_name(&file_name),
                size_bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
                file_name,
            })
        })
        .collect();
    banks.sort_by(|a, b| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()));
    banks
}

/// Banque à charger au lancement selon le choix mémorisé (`None` = synthétiseur intégré).
pub fn startup_bank(data_dir: &Path) -> Option<(String, PathBuf)> {
    let banks = list_banks(data_dir);
    let chosen = match load_settings(data_dir).sound_bank {
        Some(name) if name.is_empty() => return None,
        Some(name) => banks.iter().find(|b| b.file_name == name).or_else(|| banks.first()),
        None => banks.first(),
    }?;
    Some((
        chosen.file_name.clone(),
        sound_banks_dir(data_dir).join(&chosen.file_name),
    ))
}

/// Mémorise le choix (`None` = synthétiseur intégré) et renvoie le chemin de la banque à charger.
pub fn choose_bank(data_dir: &Path, file_name: Option<&str>) -> Result<Option<PathBuf>, String> {
    let path = match file_name {
        Some(name) => {
            if name.contains(['/', '\\']) || name.starts_with('.') {
                return Err("Nom de banque de sons invalide.".to_string());
            }
            let p = sound_banks_dir(data_dir).join(name);
            if !p.is_file() {
                return Err(format!("Banque de sons introuvable : {name}"));
            }
            Some(p)
        }
        None => None,
    };
    save_settings(
        data_dir,
        &AudioSettings {
            sound_bank: Some(file_name.unwrap_or("").to_string()),
        },
    )?;
    Ok(path)
}

/// Copie une banque `.sf2` choisie par le musicien dans le dossier des banques (après vérification
/// qu'elle est lisible) et renvoie son nom de fichier.
pub fn import_bank(data_dir: &Path, src: &Path) -> Result<String, String> {
    let ext_ok = src
        .extension()
        .and_then(|x| x.to_str())
        .map(|x| x.eq_ignore_ascii_case("sf2"))
        .unwrap_or(false);
    if !ext_ok {
        return Err(
            "Seules les banques de sons au format .sf2 sont prises en charge (les .sf3 compressées ne le sont pas)."
                .to_string(),
        );
    }
    let mut file = File::open(src).map_err(|err| format!("Ouverture de la banque de sons : {err}"))?;
    rustysynth::SoundFont::new(&mut file)
        .map_err(|err| format!("Cette banque de sons est illisible : {err}"))?;
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nom de fichier invalide.".to_string())?
        .to_string();
    let dir = sound_banks_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|err| format!("Dossier des banques de sons : {err}"))?;
    let dest = dir.join(&file_name);
    if dest != src {
        fs::copy(src, &dest).map_err(|err| format!("Copie de la banque de sons : {err}"))?;
    }
    Ok(file_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bank_choice_is_remembered_including_builtin_synth() {
        let dir = std::env::temp_dir().join(format!("wtp-banks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(sound_banks_dir(&dir)).unwrap();
        fs::write(sound_banks_dir(&dir).join("FluidR3_GM.sf2"), b"x").unwrap();
        fs::write(sound_banks_dir(&dir).join("GeneralUser-GS.sf2"), b"xy").unwrap();
        fs::write(sound_banks_dir(&dir).join("notes.txt"), b"").unwrap();

        let names: Vec<String> = list_banks(&dir).into_iter().map(|b| b.display_name).collect();
        assert_eq!(names, vec!["FluidR3 GM", "GeneralUser GS"]);

        // Jamais choisi : première banque.
        assert_eq!(startup_bank(&dir).unwrap().0, "FluidR3_GM.sf2");
        // Choix explicite mémorisé.
        choose_bank(&dir, Some("GeneralUser-GS.sf2")).unwrap();
        assert_eq!(startup_bank(&dir).unwrap().0, "GeneralUser-GS.sf2");
        // Synthétiseur intégré mémorisé.
        assert!(choose_bank(&dir, None).unwrap().is_none());
        assert!(startup_bank(&dir).is_none());
        // Noms dangereux refusés.
        assert!(choose_bank(&dir, Some("../x.sf2")).is_err());
        // Import : .sf3 et fichiers illisibles refusés.
        assert!(import_bank(&dir, &dir.join("x.sf3")).is_err());
        assert!(import_bank(&dir, &sound_banks_dir(&dir).join("FluidR3_GM.sf2")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
