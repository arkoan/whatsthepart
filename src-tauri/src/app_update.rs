//! Mise à jour automatique de l'application (bureau uniquement).
//!
//! Le module de mise à jour n'est actif que si la configuration de l'application contient une
//! section `plugins.updater` (clé publique de signature + adresse du fichier de dernière version).
//! Elle est ajoutée au build des versions publiées (workflow GitHub) ; un build local ou de
//! développement n'en a pas : la vérification répond alors simplement « pas de mise à jour ».

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime};

#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateInfo {
    pub version: String,
    pub current_version: String,
    /// Nouveautés de la version (texte de la release).
    pub notes: Option<String>,
}

/// Réponse à « Rechercher des mises à jour ».
#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateStatus {
    /// Mises à jour automatiques prévues dans cette version de l'application.
    pub enabled: bool,
    pub current_version: String,
    pub update: Option<AppUpdateInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

/// Les mises à jour automatiques sont-elles prévues dans cette version de l'application ?
pub fn is_configured<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.config().plugins.0.contains_key("updater")
}

#[cfg(desktop)]
mod imp {
    use super::*;
    use tauri_plugin_updater::UpdaterExt;

    pub async fn check<R: Runtime>(app: &AppHandle<R>) -> Result<Option<AppUpdateInfo>, String> {
        if !is_configured(app) {
            return Ok(None);
        }
        let update = app
            .updater()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| format!("Impossible de vérifier les mises à jour : {e}"))?;
        Ok(update.map(|u| AppUpdateInfo { version: u.version.clone(), current_version: u.current_version.clone(), notes: u.body.clone() }))
    }

    pub async fn install<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
        if !is_configured(app) {
            return Err("Les mises à jour automatiques ne sont pas disponibles dans cette version.".into());
        }
        let update = app
            .updater()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| format!("Impossible de vérifier les mises à jour : {e}"))?
            .ok_or("L'application est déjà à jour.")?;
        let mut downloaded: u64 = 0;
        let emitter = app.clone();
        update
            .download_and_install(
                move |chunk, total| {
                    downloaded += chunk as u64;
                    let _ = emitter.emit("app-update-progress", AppUpdateProgress { downloaded, total });
                },
                || {},
            )
            .await
            .map_err(|e| format!("La mise à jour n'a pas pu être installée : {e}"))?;
        // Sous Windows l'installeur a déjà fermé l'application ; ailleurs, on relance la nouvelle version.
        app.restart();
    }

    pub fn register<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
        if is_configured(app) {
            app.plugin(tauri_plugin_updater::Builder::new().build())?;
        }
        Ok(())
    }
}

#[cfg(not(desktop))]
mod imp {
    use super::*;

    pub async fn check<R: Runtime>(_app: &AppHandle<R>) -> Result<Option<AppUpdateInfo>, String> {
        Ok(None)
    }

    pub async fn install<R: Runtime>(_app: &AppHandle<R>) -> Result<(), String> {
        Err("Les mises à jour se font par la boutique d'applications.".into())
    }

    pub fn register<R: Runtime>(_app: &AppHandle<R>) -> tauri::Result<()> {
        Ok(())
    }
}

pub use imp::register;

#[tauri::command]
pub async fn app_update_check(app: AppHandle) -> Result<AppUpdateStatus, String> {
    Ok(AppUpdateStatus {
        enabled: cfg!(desktop) && is_configured(&app),
        current_version: app.package_info().version.to_string(),
        update: imp::check(&app).await?,
    })
}

#[tauri::command]
pub async fn app_update_install(app: AppHandle) -> Result<(), String> {
    imp::install(&app).await
}
