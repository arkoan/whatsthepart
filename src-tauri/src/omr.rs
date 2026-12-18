use std::path::Path;

use crate::models::ScoreSummary;

/// Pipeline OMR local (PDF → Images 300 DPI via PDFium/Poppler → MusicXML via ONNX Runtime ou Audiveris).
///
/// Stub propre pour le MVP : valide le fichier source et renvoie un message explicite
/// en attendant le branchement du moteur OMR embarqué (`ort` + modèle `homr`/`oemer`).
pub async fn import_pdf(path: &Path, _data_dir: &Path) -> Result<ScoreSummary, String> {
    if !path.exists() {
        return Err(format!("Fichier PDF introuvable : {}", path.display()));
    }

    let is_pdf = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("pdf"))
        .unwrap_or(false);

    if !is_pdf {
        return Err(format!(
            "Format non supporté pour l'import OMR ({}). Un fichier .pdf est attendu.",
            path.display()
        ));
    }

    Err(format!(
        "Pipeline OMR PDF → MusicXML non encore branché pour '{}'. \
         Importez un fichier .choral ou .musicxml en attendant l'intégration PDFium + ONNX Runtime.",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("partition.pdf")
    ))
}
