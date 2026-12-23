//! Chant de synthèse dans l'application : voix à télécharger, génération des pistes chantées
//! (une par pupitre) et pistes prêtes pour le mixage en temps réel.
//!
//! - Voix de femmes (sopranos, altos) : CHiAKi.
//! - Voix d'hommes : TIGER (ténors) et Canary (barytons, basses), du pack UTAU France, qui
//!   partagent un moteur commun (`0_CORE`).
//! - Anglais : dictionnaire de prononciation CMU.
//!
//! Tout est rangé dans `<app_data_dir>/singing/` : `voices/`, `dict/` et `renders/<empreinte>/`
//! (une piste WAV par pupitre + `manifest.json`). Une génération est liée au contenu exact de la
//! partition (empreinte SHA-256 du MusicXML), au tempo et à la transposition.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::singing::{self, EnDict, Voicebank, SAMPLE_RATE};

// ---------------------------------------------------------------------------------------------
// Emplacements
// ---------------------------------------------------------------------------------------------

pub fn singing_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("singing")
}
fn voices_dir(data_dir: &Path) -> PathBuf {
    singing_dir(data_dir).join("voices")
}
fn dict_path(data_dir: &Path) -> PathBuf {
    singing_dir(data_dir).join("dict").join("cmudict.dict")
}
fn renders_dir(data_dir: &Path) -> PathBuf {
    singing_dir(data_dir).join("renders")
}

// ---------------------------------------------------------------------------------------------
// Ressources à télécharger
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Get(&'static str),
    /// Paquet construit à la demande par le site UTAU France (formulaire).
    UfrPack(&'static [&'static str]),
}

struct ResourceDef {
    id: &'static str,
    label: &'static str,
    size_bytes: u64,
    source: Source,
    sha256: Option<&'static str>,
    /// Fichier dont la présence indique que la ressource est installée.
    marker: &'static str,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    ZipToVoices,
    Dict,
}

const RESOURCES: &[ResourceDef] = &[
    ResourceDef {
        id: "women",
        label: "Voix de femmes (sopranos, altos)",
        size_bytes: 451_352_976,
        source: Source::Get("https://huggingface.co/chiakic/chiaki-diffsinger/resolve/2f157b5dcdea1ce7f67715dd80c3a7d870b4afe5/Chiaki.zip"),
        sha256: Some("e14b743a197293626a57791ddd7fc0705291ea8d33ba6c3e42e08ca326096087"),
        marker: "voices/Chiaki/dsconfig.yaml",
        kind: Kind::ZipToVoices,
    },
    ResourceDef {
        id: "men-core",
        label: "Moteur des voix d'hommes",
        size_bytes: 621_833_201,
        source: Source::Get("https://drive.usercontent.google.com/download?id=1RFiE0jFa2bUt3o0DsVOrmEhERHd3eDLO&export=download&confirm=t"),
        sha256: Some("d356dc38fed856183f4533b0c6eb9de57ac13ef58f0469982ce6a02b0b7c254b"),
        marker: "voices/UFR-V1.0/0_CORE/dsacoustic/millefeuille_v001.onnx",
        kind: Kind::ZipToVoices,
    },
    ResourceDef {
        id: "men",
        label: "Voix d'hommes (ténors, basses)",
        size_bytes: 31_905_374,
        source: Source::UfrPack(&["TGM_Canary", "TGM_TIGER"]),
        sha256: None,
        marker: "voices/UFR-V1.0/TGM_TIGER/dsconfig.yaml",
        kind: Kind::ZipToVoices,
    },
    ResourceDef {
        id: "dict-en",
        label: "Prononciation de l'anglais",
        size_bytes: 3_618_488,
        source: Source::Get("https://raw.githubusercontent.com/cmusphinx/cmudict/74790861f652b15e4ac49015a90074ad62a27690/cmudict.dict"),
        sha256: Some("81917843c7f44ce2b094ac63873c2c7a4cf802040792c455ba3ca406891c3d22"),
        marker: "dict/cmudict.dict",
        kind: Kind::Dict,
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingingResource {
    pub id: String,
    pub label: String,
    pub size_bytes: u64,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingingStatus {
    pub resources: Vec<SingingResource>,
    pub ready: bool,
    /// Taille restant à télécharger (octets).
    pub missing_bytes: u64,
}

pub fn status(data_dir: &Path) -> SingingStatus {
    let base = singing_dir(data_dir);
    let resources: Vec<SingingResource> = RESOURCES
        .iter()
        .map(|r| SingingResource {
            id: r.id.into(),
            label: r.label.into(),
            size_bytes: r.size_bytes,
            installed: base.join(r.marker).is_file() && (r.id != "men" || base.join("voices/UFR-V1.0/TGM_Canary/dsconfig.yaml").is_file()),
        })
        .collect();
    let missing_bytes = resources.iter().filter(|r| !r.installed).map(|r| r.size_bytes).sum();
    SingingStatus { ready: resources.iter().all(|r| r.installed), resources, missing_bytes }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingingDownloadEvent {
    pub resource_id: String,
    pub label: String,
    /// `download`, `verify`, `install` ou `done`.
    pub phase: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Extrait une archive : chaque entrée passe par `map` (chemin relatif → destination, ou `None`
/// pour l'ignorer). Les chemins qui sortiraient du dossier sont refusés.
fn extract_zip(zip_path: &Path, dest: &Path, map: impl Fn(&Path) -> Option<PathBuf>) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Archive illisible : {e}"))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else { continue };
        let Some(rel) = map(&name) else { continue };
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut f = File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Le pack UTAU France attend un vocodeur « potluck » absent des fichiers communs : on le
/// remplace par celui du même auteur fourni dans le moteur commun.
fn fix_ufr_vocoders(voices: &Path) {
    for v in ["TGM_Canary", "TGM_TIGER"] {
        let p = voices.join("UFR-V1.0").join(v).join("dsvocoder/vocoder.yaml");
        if let Ok(text) = fs::read_to_string(&p) {
            let fixed = text
                .replace("potluck/potluck_vocoder_v100.onnx", "tgm/pc_tgm_hifigan_100.onnx")
                .replace("name: potluck_vocoder_v100", "name: pc_tgm_hifigan_100");
            if fixed != text {
                let _ = fs::write(&p, fixed);
            }
        }
    }
}

/// Télécharge et installe les ressources manquantes (empreintes vérifiées quand elles sont connues).
/// Chaque ressource a sa propre tâche : les téléchargements se font en parallèle et la
/// vérification / l'installation de chacune tourne sur son propre thread dès qu'elle est arrivée.
/// À la première erreur, les autres ressources s'arrêtent.
/// Télécharge les ressources manquantes : toutes, ou seulement celles de `only` (identifiants
/// de `RESOURCES`, par exemple celles des voix choisies pour une génération).
pub async fn download_missing<F>(
    data_dir: &Path,
    only: Option<Vec<String>>,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<SingingStatus, String>
where
    F: Fn(SingingDownloadEvent) + Send + Sync + 'static,
{
    let base = singing_dir(data_dir);
    let tmp = base.join("tmp");
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    fs::create_dir_all(voices_dir(data_dir)).map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (WhatsThePart)")
        .build()
        .map_err(|e| format!("Client HTTP : {e}"))?;
    let current = status(data_dir);
    let on_progress = Arc::new(on_progress);
    let abort = Arc::new(AtomicBool::new(false));

    let mut tasks = tokio::task::JoinSet::new();
    for r in RESOURCES {
        if current.resources.iter().any(|s| s.id == r.id && s.installed) {
            continue;
        }
        if only.as_ref().is_some_and(|ids| !ids.iter().any(|id| id == r.id)) {
            continue;
        }
        let (client, cancel, abort, on_progress) = (client.clone(), Arc::clone(&cancel), Arc::clone(&abort), Arc::clone(&on_progress));
        let (tmp, voices, dict) = (tmp.clone(), voices_dir(data_dir), dict_path(data_dir));
        tasks.spawn(async move {
            let res = install_resource(r, &client, &tmp, &voices, &dict, &cancel, &abort, &*on_progress).await;
            if res.is_err() {
                abort.store(true, Ordering::Relaxed);
            }
            res
        });
    }
    let mut first_error: Option<String> = None;
    while let Some(joined) = tasks.join_next().await {
        let res = joined.map_err(|e| e.to_string()).and_then(|r| r);
        if let Err(e) = res {
            // Une erreur « arrêté » n'est que la conséquence d'une autre : on garde la vraie cause.
            if first_error.is_none() || first_error.as_deref() == Some(STOPPED) {
                first_error = Some(e);
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_dir_all(&tmp);
        return Err("Téléchargement annulé.".into());
    }
    if let Some(e) = first_error {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let _ = fs::remove_dir_all(&tmp);
    // Les deux paquets d'hommes s'installent dans le même dossier en parallèle : le vocodeur
    // n'est corrigé qu'une fois les deux en place (idempotent si déjà fait).
    let voices = voices_dir(data_dir);
    tokio::task::spawn_blocking(move || fix_ufr_vocoders(&voices)).await.map_err(|e| e.to_string())?;
    let st = status(data_dir);
    let wanted = |id: &str| only.as_ref().is_none_or(|ids| ids.iter().any(|w| w == id));
    if st.resources.iter().any(|r| wanted(&r.id) && !r.installed) {
        return Err("Installation incomplète des voix.".into());
    }
    Ok(st)
}

const STOPPED: &str = "Téléchargement interrompu.";

#[allow(clippy::too_many_arguments)]
async fn install_resource(
    r: &'static ResourceDef,
    client: &reqwest::Client,
    tmp: &Path,
    voices: &Path,
    dict: &Path,
    cancel: &AtomicBool,
    abort: &AtomicBool,
    on_progress: &(dyn Fn(SingingDownloadEvent) + Send + Sync),
) -> Result<(), String> {
    let ev = |phase: &str, done: u64, total: u64| SingingDownloadEvent {
        resource_id: r.id.into(),
        label: r.label.into(),
        phase: phase.into(),
        downloaded_bytes: done,
        total_bytes: total,
    };
    let stopped = || cancel.load(Ordering::Relaxed) || abort.load(Ordering::Relaxed);
    on_progress(ev("download", 0, r.size_bytes));
    let request = match r.source {
        Source::Get(url) => client.get(url),
        Source::UfrPack(folders) => {
            let mut form: Vec<(&str, &str)> = vec![("action", "ufr_build_pack")];
            form.extend(folders.iter().map(|f| ("folders[]", *f)));
            client
                .post("https://utaufrance.com/wp-admin/admin-post.php")
                .header("Referer", "https://utaufrance.com/telechargement-du-pack-diffsinger-ufr/")
                .form(&form)
        }
    };
    let mut response = request.send().await.map_err(|e| format!("{} : {e}", r.label))?;
    if !response.status().is_success() {
        return Err(format!("{} : téléchargement impossible (HTTP {}).", r.label, response.status()));
    }
    let total = response.content_length().unwrap_or(r.size_bytes);
    let part = tmp.join(format!("{}.part", r.id));
    let mut file = File::create(&part).map_err(|e| e.to_string())?;
    let mut done = 0u64;
    let mut last_report = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| format!("{} : {e}", r.label))? {
        if stopped() {
            drop(file);
            let _ = fs::remove_file(&part);
            return Err(STOPPED.into());
        }
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if done - last_report >= 2_000_000 {
            last_report = done;
            on_progress(ev("download", done, total));
        }
    }
    drop(file);
    if stopped() {
        let _ = fs::remove_file(&part);
        return Err(STOPPED.into());
    }
    on_progress(ev("verify", done, total));
    if let Some(expected) = r.sha256 {
        let part_c = part.clone();
        let got = tokio::task::spawn_blocking(move || sha256_file(&part_c)).await.map_err(|e| e.to_string())??;
        if got != expected {
            let _ = fs::remove_file(&part);
            return Err(format!("{} : fichier altéré (empreinte invalide), rien n'a été installé.", r.label));
        }
    }
    if stopped() {
        let _ = fs::remove_file(&part);
        return Err(STOPPED.into());
    }
    on_progress(ev("install", done, total));
    let (part_c, voices, kind, dict) = (part.clone(), voices.to_path_buf(), r.kind, dict.to_path_buf());
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        match kind {
            Kind::Dict => {
                fs::create_dir_all(dict.parent().unwrap()).map_err(|e| e.to_string())?;
                fs::rename(&part_c, &dict).map_err(|e| e.to_string())
            }
            Kind::ZipToVoices => {
                extract_zip(&part_c, &voices, |name| {
                    let s = name.to_string_lossy();
                    // Modules complémentaires d'OpenUtau : inutiles ici.
                    if s.contains("0_PHONEMIZERS") {
                        return None;
                    }
                    Some(name.to_path_buf())
                })?;
                let _ = fs::remove_file(&part_c);
                Ok(())
            }
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    on_progress(ev("done", done, total));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Voix par pupitre
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceChoice {
    /// Identifiant stable, choisi dans la fenêtre de génération.
    pub id: &'static str,
    /// Dossier relatif à `voices/`.
    pub dir: &'static str,
    pub color: Option<&'static str>,
    pub name: &'static str,
    /// Ressources à télécharger pour cette voix (identifiants de `RESOURCES`).
    pub resources: &'static [&'static str],
    /// Langues chantées (`en`, `fr`).
    pub languages: &'static [&'static str],
}

const WOMEN: &[&str] = &["women"];
const MEN: &[&str] = &["men-core", "men"];
const EN_FR: &[&str] = &["en", "fr"];

const fn voice(id: &'static str, dir: &'static str, color: Option<&'static str>, name: &'static str) -> VoiceChoice {
    let resources = if color.is_none() { WOMEN } else { MEN };
    VoiceChoice { id, dir, color, name, resources, languages: EN_FR }
}

const TIGER: &str = "UFR-V1.0/TGM_TIGER";
const CANARY: &str = "UFR-V1.0/TGM_Canary";

/// Voix proposées dans la fenêtre de génération (même liste côté interface,
/// `src/services/singingVoices.ts`) : CHiAKi (femme, sopranos / altos), les timbres de TIGER
/// (homme, ténors) et de Canary (homme, barytons / basses). Le timbre « rap » de TIGER, parlé,
/// n'est pas proposé.
pub const VOICES: &[VoiceChoice] = &[
    voice("chiaki", "Chiaki", None, "CHiAKi"),
    voice("tiger_fresh", TIGER, Some("tiger_fresh"), "TIGER Fresh"),
    voice("tiger_disco", TIGER, Some("tiger_disco"), "TIGER Disco"),
    voice("tiger_electric", TIGER, Some("tiger_electric"), "TIGER Electric"),
    voice("tiger_vinyl", TIGER, Some("tiger_vinyl"), "TIGER Vinyl"),
    voice("tiger_mystic", TIGER, Some("tiger_mystic"), "TIGER Mystic"),
    voice("tiger_glam", TIGER, Some("tiger_glam"), "TIGER Glam"),
    voice("tiger_royal", TIGER, Some("tiger_royal"), "TIGER Royal"),
    voice("canary_arc", CANARY, Some("canary_arc"), "Canary Arc"),
    voice("canary_spark", CANARY, Some("canary_spark"), "Canary Spark"),
    voice("canary_voltage", CANARY, Some("canary_voltage"), "Canary Voltage"),
];

pub fn voice_by_id(id: &str) -> Option<VoiceChoice> {
    VOICES.iter().find(|v| v.id == id).cloned()
}

/// Voix par défaut d'un pupitre : soprano / alto (et tout pupitre non reconnu) → CHiAKi ;
/// ténor → TIGER ; baryton / basse → Canary.
pub fn voice_for_part(label: &str) -> VoiceChoice {
    let l = label.to_lowercase();
    let id = if ["ténor", "tenor", "tén", "ten."].iter().any(|k| l.contains(k)) {
        "tiger_fresh"
    } else if ["baryton", "bariton", "basse", "bass"].iter().any(|k| l.contains(k)) {
        "canary_arc"
    } else {
        "chiaki"
    };
    voice_by_id(id).expect("voix par défaut au catalogue")
}

/// Voix choisie pour un pupitre, ou sa voix par défaut si aucune (ou une inconnue) n'est demandée.
pub fn voice_for_request(part: &SingingPartRequest) -> VoiceChoice {
    part.voice.as_deref().and_then(voice_by_id).unwrap_or_else(|| voice_for_part(&part.label))
}

/// Langue des paroles : anglais si la plupart des mots sont connus du dictionnaire anglais et
/// que les marques du français sont rares ; français sinon.
pub fn detect_language(words: &[String], dict: &EnDict) -> &'static str {
    let words: Vec<String> = words
        .iter()
        .map(|w| w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_string())
        .filter(|w| w.chars().count() >= 2)
        .collect();
    if words.is_empty() {
        return "en";
    }
    const FR: &[&str] = &["je", "tu", "il", "nous", "vous", "les", "des", "une", "est", "et", "pas", "moi", "toi", "suis", "dans", "pour", "qui", "que", "au", "aux", "du"];
    let fr_marks = words
        .iter()
        .filter(|w| FR.contains(&w.as_str()) || w.chars().any(|c| "éèêàâçùûôîœ".contains(c)))
        .count();
    let known = words.iter().filter(|w| dict.contains_key(w.as_str())).count();
    let n = words.len() as f64;
    if (known as f64 / n) > 0.6 && (fr_marks as f64 / n) < 0.12 {
        "en"
    } else {
        "fr"
    }
}

// ---------------------------------------------------------------------------------------------
// Traitement des pistes
// ---------------------------------------------------------------------------------------------

/// Petite réverbération de salle (Schroeder : 4 filtres en peigne amortis + 2 passe-tout),
/// ajoutée sous le son direct. Allonge la piste de la queue de réverbération.
pub fn add_room_reverb(dry: &[f32], wet: f32) -> Vec<f32> {
    let sr = SAMPLE_RATE as f32;
    let tail = (sr * 1.2) as usize;
    let n = dry.len() + tail;
    let pre = (sr * 0.02) as usize;
    let combs_ms = [29.7f32, 37.1, 41.1, 43.7];
    let mut acc = vec![0.0f32; n];
    for &ms in &combs_ms {
        let d = (sr * ms / 1000.0) as usize;
        let mut buf = vec![0.0f32; d];
        let (mut idx, mut lp) = (0usize, 0.0f32);
        for i in 0..n {
            let x = if i >= pre && i - pre < dry.len() { dry[i - pre] } else { 0.0 };
            let y = buf[idx];
            lp = y * 0.6 + lp * 0.4; // amortissement des aigus
            buf[idx] = x + lp * 0.78;
            idx = (idx + 1) % d;
            acc[i] += y * 0.25;
        }
    }
    for &(ms, g) in &[(5.0f32, 0.7f32), (1.7, 0.7)] {
        let d = (sr * ms / 1000.0) as usize;
        let mut buf = vec![0.0f32; d];
        let mut idx = 0usize;
        for v in acc.iter_mut() {
            let b = buf[idx];
            let y = -g * *v + b;
            buf[idx] = *v + g * y;
            idx = (idx + 1) % d;
            *v = y;
        }
    }
    (0..n).map(|i| dry.get(i).copied().unwrap_or(0.0) + wet * acc[i]).collect()
}

/// Ramène le niveau moyen des passages chantés à environ -20 dBFS (crête ≤ 0,95), pour que les
/// pupitres soient équilibrés au départ du mixage.
pub fn normalize_level(x: &mut [f32]) {
    let active: Vec<f32> = x.iter().copied().filter(|v| v.abs() > 1e-3).collect();
    if active.is_empty() {
        return;
    }
    let rms = (active.iter().map(|v| v * v).sum::<f32>() / active.len() as f32).sqrt();
    let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let mut g = 0.1 / rms.max(1e-6);
    if peak * g > 0.95 {
        g = 0.95 / peak;
    }
    x.iter_mut().for_each(|v| *v *= g);
}

// ---------------------------------------------------------------------------------------------
// Génération
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingingPartRequest {
    pub part_id: String,
    pub label: String,
    /// Voix choisie (identifiant de `VOICES`) ; absente : voix par défaut du pupitre.
    #[serde(default)]
    pub voice: Option<String>,
    /// Interprétation, de 0 (droit) à 4 (très expressif) ; absente : 2 (naturel).
    #[serde(default)]
    pub expression: Option<u8>,
}

/// Expressivité transmise au modèle de hauteur pour un niveau d'interprétation (0 à 4) : de la
/// ligne droite (0) à l'expressivité complète de la voix (1). Mesuré : le centre des notes reste
/// à moins de 5 centièmes de demi-ton de la note écrite à tous les niveaux.
pub fn expressiveness_for_level(level: Option<u8>) -> f32 {
    f32::from(level.unwrap_or(2).min(4)) * 0.25
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingingRequest {
    pub musicxml: String,
    pub bpm: f64,
    #[serde(default)]
    pub transposition: i8,
    /// `auto`, `en` ou `fr`.
    #[serde(default)]
    pub language: Option<String>,
    pub parts: Vec<SingingPartRequest>,
    /// Vitesse de génération : `fast` (défaut), `balanced` ou `eco`.
    #[serde(default)]
    pub speed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SingingManifestPart {
    pub part_id: String,
    pub label: String,
    pub voice: String,
    pub file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SingingManifest {
    pub key: String,
    pub bpm: f64,
    pub transposition: i8,
    pub language: String,
    pub sample_rate: u32,
    pub parts: Vec<SingingManifestPart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingingProgress {
    pub part_id: String,
    pub part_label: String,
    pub voice: String,
    /// `wait`, `load`, `lyrics`, `singing`, `room`, `level`, `save`, `done`.
    pub phase: String,
    pub done: usize,
    pub total: usize,
    /// Avancement global, 0 à 1.
    pub overall: f32,
    pub language: String,
}

/// Empreinte de la partition (contenu MusicXML exact).
pub fn score_key(musicxml: &str) -> String {
    Sha256::digest(musicxml.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect()
}

pub fn find_render(data_dir: &Path, musicxml: &str) -> Option<SingingManifest> {
    let dir = renders_dir(data_dir).join(score_key(musicxml));
    let m: SingingManifest = serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).ok()?).ok()?;
    m.parts.iter().all(|p| dir.join(&p.file).is_file()).then_some(m)
}

/// Pistes d'une génération (échantillons 44,1 kHz mono), dans l'ordre du manifeste.
pub fn load_render_tracks(data_dir: &Path, manifest: &SingingManifest) -> Result<Vec<(String, Vec<f32>)>, String> {
    let dir = renders_dir(data_dir).join(&manifest.key);
    manifest
        .parts
        .iter()
        .map(|p| Ok((p.part_id.clone(), singing::read_wav_mono(&dir.join(&p.file))?)))
        .collect()
}

/// Mixe les lignes d'un pupitre en divisi : chacune à moitié volume (une seule : inchangée).
fn mix_lines(mut waves: Vec<Vec<f32>>) -> Vec<f32> {
    if waves.len() <= 1 {
        return waves.pop().unwrap_or_default();
    }
    let gain = 1.0 / waves.len() as f32;
    let len = waves.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = vec![0.0f32; len];
    for w in &waves {
        for (o, x) in out.iter_mut().zip(w) {
            *o += x * gain;
        }
    }
    out
}

/// Génère toutes les pistes chantées. `on_progress` est appelé à chaque étape ; `cancel` est
/// vérifié entre deux phrases.
pub fn generate(data_dir: &Path, req: &SingingRequest, cancel: &AtomicBool, mut on_progress: impl FnMut(SingingProgress)) -> Result<SingingManifest, String> {
    let st = status(data_dir);
    let installed = |id: &str| st.resources.iter().any(|r| r.id == id && r.installed);
    if !installed("dict-en") {
        return Err("La prononciation de l'anglais n'est pas installée.".into());
    }
    for p in &req.parts {
        let v = voice_for_request(p);
        if !v.resources.iter().all(|r| installed(r)) {
            return Err(format!("La voix {} n'est pas installée ({}).", v.name, p.label));
        }
    }
    let dict = singing::load_cmudict(&dict_path(data_dir)).unwrap_or_default();
    let key = score_key(&req.musicxml);
    let out_dir = renders_dir(data_dir).join(&key);
    let _ = fs::remove_dir_all(&out_dir);
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    // Lignes de chaque pupitre (transposées) et langue : une ligne, ou deux quand la portée est
    // en divisi (accords, deux voix), chantées séparément puis mixées à moitié volume chacune.
    let mut parts: Vec<(SingingPartRequest, Vec<Vec<singing::SungNote>>)> = req
        .parts
        .iter()
        .map(|p| {
            let mut lines = singing::extract_part_lines(&req.musicxml, &p.part_id, req.bpm, usize::MAX);
            for n in lines.iter_mut().flatten() {
                if let Some(m) = n.midi.as_mut() {
                    *m += req.transposition as f32;
                }
            }
            (p.clone(), lines)
        })
        .filter(|(_, lines)| lines.iter().flatten().any(|n| n.midi.is_some()))
        .collect();
    let language = match req.language.as_deref() {
        Some("en") => "en",
        Some("fr") => "fr",
        _ => {
            let words: Vec<String> = parts
                .iter()
                .flat_map(|(_, lines)| lines[0].iter().filter_map(|x| x.lyric.as_ref().map(|l| l.0.clone())))
                .collect();
            detect_language(&words, &dict)
        }
    }
    .to_string();
    for notes in parts.iter_mut().flat_map(|(_, lines)| lines.iter_mut()) {
        if notes.iter().all(|n| n.lyric.is_none()) {
            let syl = if language == "en" { "loo" } else { "lou" };
            for n in notes.iter_mut().filter(|n| n.midi.is_some()) {
                n.lyric = Some((syl.to_string(), "single".to_string()));
            }
        }
    }

    // Plusieurs pupitres sont chantés en même temps, selon la vitesse choisie et ce que la machine
    // permet (cœurs, mémoire libre) : voir `plan_generation`. Chaque fil de calcul charge sa propre
    // copie de la voix (une voix ne peut chanter qu'une phrase à la fois) et prend les pupitres du
    // plus lourd au plus léger. Quand tous les pupitres sont chantés ensemble, les cœurs sont
    // répartis selon la charge estimée : le calcul d'une phrase croît plus vite que sa longueur,
    // donc un pupitre aux longues phrases tenues (souvent la basse) en reçoit davantage.
    let total_parts = parts.len().max(1);
    let speed = GenerationSpeed::parse(req.speed.as_deref());
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let free_memory = available_memory_bytes();
    let plan = plan_generation(speed, parts.len(), cores, free_memory);
    eprintln!(
        "[chant] vitesse {speed:?}, mémoire libre {}, {cores} cœurs : {} pupitre(s) à la fois sur {} cœurs",
        free_memory.map_or("inconnue".to_string(), |m| format!("{:.1} Go", m as f64 / 1e9)),
        plan.simultaneous,
        plan.cores
    );
    // Phrases de chaque pupitre, avec l'indice de leur ligne.
    let phrases_per_part: Vec<Vec<(usize, singing::Phrase)>> = parts
        .iter()
        .map(|(_, lines)| {
            lines
                .iter()
                .enumerate()
                .flat_map(|(li, notes)| singing::build_phrases(notes, &language, &dict).into_iter().map(move |ph| (li, ph)))
                .collect()
        })
        .collect();
    let lines_per_part: Vec<usize> = parts.iter().map(|(_, lines)| lines.len()).collect();
    let loads: Vec<f64> = phrases_per_part.iter().map(|ph| ph.iter().map(|(_, p)| phrase_load(p)).sum()).collect();
    let total_load: f64 = loads.iter().sum::<f64>().max(1.0);
    let threads_per_part: Vec<usize> = loads
        .iter()
        .map(|l| {
            if plan.simultaneous >= parts.len() {
                ((plan.cores as f64 * l / total_load).round() as usize).clamp(1, 10)
            } else {
                (plan.cores / plan.simultaneous).clamp(2, 10)
            }
        })
        .collect();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by(|&a, &b| loads[b].total_cmp(&loads[a]));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    const STOPPED: &str = "Génération interrompue.";
    let (tx, rx) = std::sync::mpsc::channel::<(usize, f32, SingingProgress)>();
    let language_ref = &language;
    let out_ref = &out_dir;
    let stop_ref = &stop;
    let (parts_ref, phrases_ref, threads_ref, order_ref, next_ref) = (&parts, &phrases_per_part, &threads_per_part, &order, &next);
    let lines_ref = &lines_per_part;

    let results: Vec<Option<Result<SingingManifestPart, String>>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..plan.simultaneous)
            .map(|_| {
                let tx = tx.clone();
                scope.spawn(move || -> Vec<(usize, Result<SingingManifestPart, String>)> {
                    let mut done_parts = Vec::new();
                    // Voix gardée d'un pupitre à l'autre quand elle est la même (sopranos puis altos).
                    let mut loaded: Option<(&'static str, usize, Voicebank)> = None;
                    let stopped = || cancel.load(Ordering::Relaxed) || stop_ref.load(Ordering::Relaxed);
                    loop {
                        if stopped() {
                            break;
                        }
                        let slot = next_ref.fetch_add(1, Ordering::Relaxed);
                        let Some(&k) = order_ref.get(slot) else { break };
                        let (p, _) = &parts_ref[k];
                        let phrases = &phrases_ref[k];
                        let threads = threads_ref[k];
                        let choice = voice_for_request(p);
                        let emit = |phase: &str, done: usize, total: usize, frac: f32| {
                            let _ = tx.send((
                                k,
                                frac,
                                SingingProgress {
                                    part_id: p.part_id.clone(),
                                    part_label: p.label.clone(),
                                    voice: choice.name.into(),
                                    phase: phase.into(),
                                    done,
                                    total,
                                    overall: 0.0,
                                    language: language_ref.clone(),
                                },
                            ));
                        };
                        let mut run = || -> Result<SingingManifestPart, String> {
                            emit("load", 0, 0, 0.0);
                            if !matches!(&loaded, Some((id, t, _)) if *id == choice.id && *t == threads) {
                                loaded = None; // libère la voix précédente avant d'en charger une autre
                                let vb = Voicebank::load_with_threads(&voices_dir(data_dir).join(choice.dir), choice.color, threads)?;
                                loaded = Some((choice.id, threads, vb));
                            }
                            let vb = &mut loaded.as_mut().expect("voix chargée").2;
                            vb.gender = 0.0;
                            vb.expressiveness = expressiveness_for_level(p.expression);
                            emit("lyrics", 0, 0, 0.02);
                            let n_phr = phrases.len().max(1);
                            let mut waves: Vec<Vec<f32>> = vec![Vec::new(); lines_ref[k].max(1)];
                            for (i, (li, ph)) in phrases.iter().enumerate() {
                                if stopped() {
                                    return Err(STOPPED.into());
                                }
                                emit("singing", i, n_phr, 0.05 + 0.85 * i as f32 / n_phr as f32);
                                let w = vb.render_phrase(ph, language_ref, (20, 40, 10))?;
                                singing::mix_phrase_into(&mut waves[*li], ph, &w);
                            }
                            let wave = mix_lines(waves);
                            emit("room", n_phr, n_phr, 0.92);
                            let mut track = add_room_reverb(&wave, 0.18);
                            emit("level", n_phr, n_phr, 0.96);
                            normalize_level(&mut track);
                            emit("save", n_phr, n_phr, 0.98);
                            let file = format!("{}.wav", sanitize(&p.part_id));
                            singing::write_wav(&out_ref.join(&file), &track)?;
                            emit("done", n_phr, n_phr, 1.0);
                            Ok(SingingManifestPart { part_id: p.part_id.clone(), label: p.label.clone(), voice: choice.name.into(), file })
                        };
                        let r = run();
                        if r.is_err() {
                            stop_ref.store(true, Ordering::Relaxed);
                        }
                        done_parts.push((k, r));
                    }
                    done_parts
                })
            })
            .collect();
        drop(tx);

        // Avancement : relayé depuis ce fil (celui de l'appelant), moyenne des pupitres.
        let mut fracs = vec![0.0f32; total_parts];
        for (k, frac, mut ev) in rx {
            fracs[k] = frac;
            ev.overall = fracs.iter().sum::<f32>() / total_parts as f32;
            on_progress(ev);
        }
        let mut results: Vec<Option<Result<SingingManifestPart, String>>> = (0..parts.len()).map(|_| None).collect();
        for w in workers {
            match w.join() {
                Ok(list) => {
                    for (k, r) in list {
                        results[k] = Some(r);
                    }
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    results.push(Some(Err("Erreur inattendue pendant le chant.".into())));
                }
            }
        }
        results
    });

    if cancel.load(Ordering::Relaxed) {
        return Err("Génération annulée.".into());
    }
    let mut manifest_parts = Vec::new();
    let mut first_err: Option<String> = None;
    for r in results.into_iter().flatten() {
        match r {
            Ok(m) => manifest_parts.push(m),
            Err(e) if e == STOPPED => {}
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }
    if manifest_parts.len() != parts.len() {
        return Err(STOPPED.into());
    }

    let manifest = SingingManifest {
        key,
        bpm: req.bpm,
        transposition: req.transposition,
        language,
        sample_rate: SAMPLE_RATE,
        parts: manifest_parts,
    };
    fs::write(out_dir.join("manifest.json"), serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(manifest)
}

/// Vitesse de génération choisie dans la fenêtre du chant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationSpeed {
    /// Tout ce que la machine permet sans risque.
    Fast,
    /// Environ la moitié des cœurs : l'ordinateur reste fluide pendant la génération.
    Balanced,
    /// Un pupitre à la fois, peu de cœurs : machine modeste ou sur batterie.
    Eco,
}

impl GenerationSpeed {
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("balanced") => Self::Balanced,
            Some("eco") => Self::Eco,
            _ => Self::Fast,
        }
    }
}

/// Organisation d'une génération : pupitres chantés en même temps et cœurs utilisés en tout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenerationPlan {
    pub simultaneous: usize,
    pub cores: usize,
}

/// Mémoire estimée pour un pupitre en cours (voix chargée + calcul des longues phrases) : ~11 Go au
/// pic pour 4 pupitres en même temps, dont une partie compressée sans gêne par le système.
const MEMORY_PER_PART: u64 = 2_147_483_648; // 2 Gio
/// Mémoire laissée au reste du système.
const MEMORY_MARGIN: u64 = 536_870_912; // 0,5 Gio

/// Nombre de pupitres chantés en même temps et cœurs utilisés, selon la vitesse choisie, le nombre
/// de cœurs et la mémoire libre (`None` = inconnue : prudence, 2 pupitres au plus). Jamais plus de
/// pupitres simultanés que la mémoire n'en permet, quelle que soit la vitesse ; au moins 2 cœurs
/// par pupitre en cours. Chanter tous les pupitres ensemble, cœurs répartis selon la charge, est
/// le plus rapide (aucun pupitre ne reste seul à la fin sur peu de cœurs) : c'est la règle dès que
/// la mémoire le permet, y compris en Équilibrée qui ne fait que réduire le nombre de cœurs.
pub fn plan_generation(speed: GenerationSpeed, n_parts: usize, cores: usize, available_memory: Option<u64>) -> GenerationPlan {
    let n_parts = n_parts.max(1);
    let cores = cores.max(1);
    let memory_fit = match available_memory {
        Some(m) => (m.saturating_sub(MEMORY_MARGIN) / MEMORY_PER_PART).max(1) as usize,
        None => 2,
    };
    let budget = match speed {
        GenerationSpeed::Fast => cores,
        GenerationSpeed::Balanced => (cores / 2).max(2),
        GenerationSpeed::Eco => (cores / 4).clamp(2, 4),
    };
    let by_cores = (budget / 2).max(1);
    let simultaneous = match speed {
        GenerationSpeed::Eco => 1,
        _ => n_parts.min(memory_fit).min(by_cores),
    };
    GenerationPlan { simultaneous, cores: budget }
}

/// Mémoire disponible pour de nouveaux calculs (octets), si le système sait la donner.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // `mach_host_self` : suffisant ici, sans dépendance supplémentaire
pub fn available_memory_bytes() -> Option<u64> {
    unsafe {
        let mut total: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        let name = c"hw.memsize";
        if libc::sysctlbyname(name.as_ptr(), &mut total as *mut u64 as *mut libc::c_void, &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        let mut stats: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        if libc::host_statistics64(libc::mach_host_self(), libc::HOST_VM_INFO64, &mut stats as *mut _ as libc::host_info64_t, &mut count) != 0 {
            return None;
        }
        let page = libc::sysconf(libc::_SC_PAGESIZE).max(4096) as u64;
        // Comme le Moniteur d'activité : mémoire des applications + câblée + compressée.
        let used = (stats.internal_page_count as u64).saturating_sub(stats.purgeable_count as u64)
            + stats.wire_count as u64
            + stats.compressor_page_count as u64;
        Some(total.saturating_sub(used * page))
    }
}

#[cfg(windows)]
pub fn available_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut st: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut st) } != 0).then_some(st.ullAvailPhys)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn available_memory_bytes() -> Option<u64> {
    let s = fs::read_to_string("/proc/meminfo").ok()?;
    let line = s.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux", target_os = "android")))]
pub fn available_memory_bytes() -> Option<u64> {
    None
}

/// Charge de calcul estimée d'une phrase (en trames) : un coût fixe par phrase, une part
/// proportionnelle à sa longueur et une part qui croît avec le carré de sa longueur (sensible pour
/// les très longues phrases tenues). Coefficients ajustés sur une génération chronométrée.
fn phrase_load(ph: &singing::Phrase) -> f64 {
    let frames = (ph.head_frames + ph.tail_frames + ph.syllables.iter().flat_map(|s| s.notes.iter().map(|n| n.1)).sum::<usize>()) as f64;
    150.0 + frames + frames * frames / 8000.0
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divisi_lines_are_mixed_at_half_volume() {
        assert_eq!(mix_lines(vec![vec![0.4, 0.2]]), vec![0.4, 0.2]);
        // Deux lignes : moitié chacune, la plus courte complétée par du silence.
        assert_eq!(mix_lines(vec![vec![0.4, 0.2], vec![0.2, 0.2, 0.6]]), vec![0.3, 0.2, 0.3]);
    }

    #[test]
    fn generation_plan_follows_speed_cores_and_memory() {
        const GB: u64 = 1_073_741_824;
        let plan = |speed, n, cores, mem| plan_generation(speed, n, cores, mem);
        // Grosse machine : tous les pupitres en même temps, tous les cœurs.
        assert_eq!(plan(GenerationSpeed::Fast, 4, 18, Some(16 * GB)), GenerationPlan { simultaneous: 4, cores: 18 });
        // Équilibrée : moitié des cœurs, tous les pupitres ensemble.
        assert_eq!(plan(GenerationSpeed::Balanced, 4, 18, Some(16 * GB)), GenerationPlan { simultaneous: 4, cores: 9 });
        // Économe : un pupitre à la fois, peu de cœurs.
        assert_eq!(plan(GenerationSpeed::Eco, 4, 18, Some(16 * GB)), GenerationPlan { simultaneous: 1, cores: 4 });
        // La mémoire limite toujours, même en Rapide.
        assert_eq!(plan(GenerationSpeed::Fast, 4, 18, Some(6 * GB)).simultaneous, 2);
        assert_eq!(plan(GenerationSpeed::Fast, 4, 18, Some(2 * GB)).simultaneous, 1);
        // Petite machine : au moins 2 cœurs par pupitre.
        assert_eq!(plan(GenerationSpeed::Fast, 4, 4, Some(16 * GB)), GenerationPlan { simultaneous: 2, cores: 4 });
        assert_eq!(plan(GenerationSpeed::Fast, 4, 8, Some(16 * GB)).simultaneous, 4);
        assert_eq!(plan(GenerationSpeed::Fast, 4, 18, Some(9 * GB)).simultaneous, 4);
        // Mémoire inconnue : prudence.
        assert_eq!(plan(GenerationSpeed::Fast, 4, 18, None).simultaneous, 2);
        // Jamais plus que le nombre de pupitres.
        assert_eq!(plan(GenerationSpeed::Fast, 1, 18, Some(16 * GB)).simultaneous, 1);
        assert_eq!(GenerationSpeed::parse(None), GenerationSpeed::Fast);
        assert_eq!(GenerationSpeed::parse(Some("eco")), GenerationSpeed::Eco);
    }

    #[test]
    fn available_memory_is_plausible() {
        if let Some(m) = available_memory_bytes() {
            assert!(m > 64 * 1024 * 1024, "mémoire libre : {m}");
        }
    }

    #[test]
    fn expression_levels_map_to_expressiveness() {
        assert_eq!(expressiveness_for_level(None), 0.5);
        assert_eq!(expressiveness_for_level(Some(0)), 0.0);
        assert_eq!(expressiveness_for_level(Some(4)), 1.0);
        assert_eq!(expressiveness_for_level(Some(9)), 1.0);
    }

    #[test]
    fn sections_get_their_voice() {
        assert_eq!(voice_for_part("Soprano").id, "chiaki");
        assert_eq!(voice_for_part("Alto 2").id, "chiaki");
        assert_eq!(voice_for_part("Ténor").id, "tiger_fresh");
        assert_eq!(voice_for_part("Baryton").id, "canary_arc");
        assert_eq!(voice_for_part("Bass").id, "canary_arc");
        assert_eq!(voice_for_part("Soli").id, "chiaki");
        // Voix choisie dans la fenêtre, sinon (absente ou inconnue) celle du pupitre.
        let req = |label: &str, voice: Option<&str>| SingingPartRequest {
            part_id: "P1".into(),
            label: label.into(),
            voice: voice.map(Into::into),
            expression: None,
        };
        assert_eq!(voice_for_request(&req("Soprano", Some("canary_spark"))).color, Some("canary_spark"));
        assert_eq!(voice_for_request(&req("Ténor", Some("inconnue"))).id, "tiger_fresh");
        assert_eq!(voice_for_request(&req("Basse", None)).id, "canary_arc");
        let mut ids: Vec<_> = VOICES.iter().map(|v| v.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), VOICES.len(), "identifiants uniques");
        for v in VOICES {
            assert!(v.resources.iter().all(|r| RESOURCES.iter().any(|d| d.id == *r)), "{} : ressource inconnue", v.id);
            assert!(!v.languages.is_empty());
        }
    }

    #[test]
    fn lyrics_language_is_guessed() {
        let mut d = EnDict::new();
        for w in ["do", "you", "remember", "the", "night", "of", "september", "love", "was"] {
            d.insert(w.into(), vec![]);
        }
        let en: Vec<String> = "Do you remember the night of September love was".split(' ').map(String::from).collect();
        assert_eq!(detect_language(&en, &d), "en");
        let fr: Vec<String> = "je suis un homme de cromagnon et je tourne en rond".split(' ').map(String::from).collect();
        assert_eq!(detect_language(&fr, &d), "fr");
    }

    #[test]
    fn reverb_adds_a_tail_and_level_is_normalised() {
        let mut dry = vec![0.0f32; 4410];
        dry[0] = 1.0;
        let wet = add_room_reverb(&dry, 0.2);
        assert!(wet.len() > dry.len());
        assert!(wet[dry.len() + 100..].iter().any(|v| v.abs() > 1e-5), "queue de réverbération");
        let mut x: Vec<f32> = (0..44100).map(|i| 0.5 * (i as f32 * 0.05).sin()).collect();
        normalize_level(&mut x);
        let rms = (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        assert!((rms - 0.1).abs() < 0.01, "{rms}");
    }

    #[test]
    fn status_lists_missing_resources() {
        let dir = std::env::temp_dir().join(format!("wtp-singing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let st = status(&dir);
        assert!(!st.ready);
        assert_eq!(st.resources.len(), 4);
        assert!(st.missing_bytes > 1_000_000_000);
        fs::create_dir_all(singing_dir(&dir).join("dict")).unwrap();
        fs::write(singing_dir(&dir).join("dict/cmudict.dict"), b"x").unwrap();
        assert!(status(&dir).resources.iter().find(|r| r.id == "dict-en").unwrap().installed);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// Génération complète comme dans l'application : `SINGING_DATA_DIR` (dossier de données
    /// contenant `singing/`), `SINGING_XML`, `SINGING_BPM`.
    #[test]
    #[ignore]
    fn generate_like_the_app() {
        let data = PathBuf::from(std::env::var("SINGING_DATA_DIR").unwrap());
        let xml = fs::read_to_string(std::env::var("SINGING_XML").unwrap()).unwrap();
        let bpm: f64 = std::env::var("SINGING_BPM").unwrap().parse().unwrap();
        println!("{:?}", status(&data));
        let parts: Vec<SingingPartRequest> = singing::blocks(&xml, "score-part")
            .iter()
            .filter_map(|b| {
                let i = b.find("id=\"")? + 4;
                let id = b[i..i + b[i..].find('"')?].to_string();
                Some(SingingPartRequest { label: singing::part_label(&xml, &id), part_id: id, voice: None, expression: None })
            })
            .collect();
        let speed = std::env::var("SINGING_SPEED").ok();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mem = available_memory_bytes();
        println!(
            "mémoire libre {:.1} Go, {cores} cœurs, plan {:?}",
            mem.unwrap_or(0) as f64 / 1e9,
            plan_generation(GenerationSpeed::parse(speed.as_deref()), parts.len(), cores, mem)
        );
        let req = SingingRequest { musicxml: xml.clone(), bpm, transposition: 0, language: Some("auto".into()), parts, speed };
        let dict = singing::load_cmudict(&dict_path(&data)).unwrap_or_default();
        for p in &req.parts {
            let notes = singing::extract_part_notes(&xml, &p.part_id, bpm, usize::MAX);
            let ph = singing::build_phrases(&notes, "en", &dict);
            let lens: Vec<usize> = ph.iter().map(|x| x.head_frames + x.tail_frames + x.syllables.iter().flat_map(|s| s.notes.iter().map(|n| n.1)).sum::<usize>()).collect();
            let sum: usize = lens.iter().sum();
            let sq: f64 = lens.iter().map(|&l| (l as f64).powi(2)).sum();
            let load: f64 = ph.iter().map(phrase_load).sum();
            println!("{} : {} phrases, {} trames, max {}, somme carrés {:.2e}, charge {:.0}", p.label, lens.len(), sum, lens.iter().max().unwrap_or(&0), sq, load);
        }
        let cancel = AtomicBool::new(false);
        let t = std::time::Instant::now();
        let mut last = String::new();
        let m = generate(&data, &req, &cancel, |p| {
            let line = format!("{} [{}] {} {}/{}", p.part_label, p.voice, p.phase, p.done, p.total);
            if p.phase != "singing" || p.done % 20 == 0 {
                if line != last {
                    println!("{line}  ({:.0} %, langue {}) t={:.0}s", p.overall * 100.0, p.language, t.elapsed().as_secs_f32());
                    last = line;
                }
            }
        })
        .unwrap();
        println!("généré en {:.0}s : {m:?}", t.elapsed().as_secs_f32());
        let found = find_render(&data, &xml).expect("génération retrouvée");
        let tracks = load_render_tracks(&data, &found).unwrap();
        for (id, t) in &tracks {
            println!("{id} : {:.1}s", t.len() as f32 / SAMPLE_RATE as f32);
        }
    }
}

#[cfg(test)]
mod download_bench {
    use super::*;

    /// Télécharge les ressources manquantes de `SINGING_DATA_DIR` (les autres y sont déjà).
    #[tokio::test]
    #[ignore]
    async fn download_missing_resources() {
        let data = PathBuf::from(std::env::var("SINGING_DATA_DIR").unwrap());
        let st = download_missing(&data, None, Arc::new(AtomicBool::new(false)), |e| {
            if e.phase != "download" {
                println!("{} : {} ({} octets)", e.label, e.phase, e.downloaded_bytes);
            }
        })
        .await
        .unwrap();
        println!("{st:?}");
        assert!(st.ready);
    }
}
