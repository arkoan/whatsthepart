---
name: tauri-pwa-release
description: >-
  Use this skill when packaging, updating icons, editing native menus, persisting
  Books or per-score tempos, bumping versions, or releasing What's The Part! for
  Tauri v2 (macOS/Windows/Android) and Web PWA.
---

# Packaging, Double Cible Tauri v2 + PWA & Release (`What's The Part!`)

## Architecture double cible

- **Natif (Tauri v2)** : `npm run build` (`dist/`) + cœur Rust `src-tauri/`.
- **Web PWA statique** : `npm run build:web` (`vite build --mode web` -> `dist-web/`, `vite-plugin-pwa` avec `maximumFileSizeToCacheInBytes` adapté à Verovio WASM).
- **CSP Tauri (`src-tauri/tauri.conf.json`)** : doit toujours conserver `'wasm-unsafe-eval'` dans `script-src` pour Verovio WASM.

## Spécificités macOS & bureau (`src-tauri/src/lib.rs`)

- **Menu natif complet** :
  - Menu application : *Préférences…* (`CmdOrCtrl+,`, action `"preferences"`).
  - *Fichier* : Nouveau Book (`CmdOrCtrl+N`), Ouvrir (`CmdOrCtrl+O`), Ouvrir récent (sous-menu rempli par `set_recent_documents`, choix → évènement `menu-open-recent`), Importer un PDF (`CmdOrCtrl+I`), Enregistrer (`CmdOrCtrl+S`), Enregistrer sous… (`CmdOrCtrl+Shift+S`), Exporter la partition….
  - *Book* : Propriétés du Book….
  - Un Book est un document `.choralbook` relié à son fichier (`BookPayload.document_path`) : *Enregistrer* réécrit ce fichier via `export_choralbook`, *Ouvrir* l'importe dans la bibliothèque puis le relie.
  - Fichier du Book modifié ailleurs : `file_modified_ms` (date du fichier) comparée à la date connue (`knownMtimeRef`, relevée à l'ouverture et après chaque écriture de l'appli via `writeBookFile`) toutes les 3 s et au `focus`. Plus récent → `reloadBookFromDisk` (réimport, même morceau, mixage conservé, pas de `projectLoadNonce` donc la vue ne bouge pas) ; modifications en cours → `DiskNewerModal` (abandonner / enregistrer sous). Limite : un changement survenu pendant que l'appli était fermée n'est pas détecté au lancement.
  - *Lecture* : Lecture / Pause, Revenir au début, Accord de départ.
- **Icônes multiplateformes & Dock macOS** :
  - Générer l'ensemble complet depuis le logo source (`src/assets/whatsthepart-logo.png`) :
    ```bash
    npx tauri icon src/assets/whatsthepart-logo.png
    ```
  - En développement (`tauri dev`) comme en bundle, `set_macos_dock_icon()` dans `src-tauri/src/lib.rs` (via `objc2-app-kit`) applique explicitement `icons/icon.png` sur l'icône du Dock macOS.

## Persistance des tempos & Books (`src/App.tsx`, `src-tauri/src/books.rs`)

- Toute modification de tempo (boutons `- / +`, glisser-déposer horizontal sur le champ BPM, saisie directe ou double-tap) met immédiatement à jour `override_bpm` dans les Books et déclenche une sauvegarde débouncée (`schedulePersistBpmForCurrentScore` / `flushPendingBpmSave`) dans `book.json` et dans le `.choral`, également vidée au changement de morceau et sur `beforeunload`.

## Installeurs macOS / Windows (`.github/workflows/release.yml`)

- `productName` = « What's The Part! » ; `identifier` **inchangé** (`fr.choralreader.app`) pour garder les données des utilisateurs (Books, voix, session WebView).
- macOS : **Apple Silicon seulement** (`--target aarch64-apple-darwin`) — `ort` n'a pas de binaires précompilés pour `x86_64-apple-darwin`, donc pas d'universel. Signature ad hoc (`bundle.macOS.signingIdentity = "-"`), macOS 11+ ; premier lancement : *Confidentialité et sécurité > Ouvrir quand même*.
- Windows : NSIS (installation utilisateur, français/anglais) + MSI, non signés (SmartScreen).
- Workflow GitHub Actions : tag `v*` → tests (`npm test`, `cargo test --lib`) puis `tauri-action` → **brouillon de release** ; lancement manuel → installeurs en artefacts.
- Local : `npm run tauri build -- --target aarch64-apple-darwin` ; le `.dmg` exige que le terminal puisse piloter le Finder (sinon « Délai dépassé pour un AppleEvent »).

## Mise à jour automatique (`src-tauri/src/app_update.rs`, `AppUpdateModal`)

- `tauri-plugin-updater` (bureau seulement) **enregistré uniquement si la config contient `plugins.updater`** : un build local / `tauri dev` n'en a pas (aucune clé requise), la vérification répond « pas de mise à jour ».
- Le workflow écrit `createUpdaterArtifacts`, `pubkey`, `endpoints` et Windows `passive` **directement dans `src-tauri/tauri.conf.json`** du runner quand les variables `UPDATER_PUBKEY`, `UPDATER_ENDPOINT` et le secret `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`) existent ; `tauri-action` (`includeUpdaterJson: true`) publie alors `.app.tar.gz` / `-setup.exe` + `.sig` et `latest.json`.
- Piège (v1.2.0 à v1.2.2) : les mises à jour étaient bien signées mais `latest.json` n'était pas publié, donc aucune mise à jour proposée. Cause réelle : le nom du produit (« What's The Part! ») ; GitHub remplace `'` et `!` par des points à l'envoi, et tauri-action, qui cherche ses fichiers sous leur nom d'origine, n'en retrouve aucun (« Signature not found for the updater JSON. Skipping upload »). Correctif : `assetNamePattern: "WhatsThePart_[version]_[platform]_[arch][setup][ext]"` (noms sans caractères spéciaux). Vérifier après chaque release que `releases/latest/download/latest.json` répond (clés `darwin-aarch64`, `windows-x86_64`).
- L'endpoint doit être **public** (dépôt privé : releases illisibles sans jeton → dépôt public ou serveur à part).
- Interface : vérification 5 s après le lancement, menu *Rechercher des mises à jour…* (menu application sur macOS, *Aide* ailleurs), fenêtre « Nouvelle version disponible » (nouveautés, progression, redémarrage via `AppHandle::restart`).
- Essai local : `npx tauri signer generate --ci -p … -w key` puis build avec `TAURI_SIGNING_PRIVATE_KEY`, `--config` contenant `dangerousInsecureTransportProtocol: true` et un `latest.json` servi en local (`darwin-aarch64`).

## Checklist de montée de version & release

1. Mettre à jour la version dans les 4 fichiers :
   - `package.json` (`"version"`)
   - `package-lock.json` (champs `"version"` racine et `packages[""]`)
   - `src-tauri/Cargo.toml` (`version = "..."`)
   - `src-tauri/tauri.conf.json` (`"version"`)
2. Exécuter la validation complète (met également à jour `src-tauri/Cargo.lock`) :
   ```bash
   npm run build && npm run build:web && npm test
   cd src-tauri && cargo test --lib
   ```
3. Mettre à jour la documentation (`README.md`, `docs/`) si des fonctionnalités majeures ont évolué.
4. Commiter sur `main` puis créer un tag annoté `vX.Y.Z` :
   ```bash
   git tag -a vX.Y.Z -m "Release vX.Y.Z"
   git push origin main --follow-tags
   ```
