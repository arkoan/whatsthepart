# What's The Part! (`v1.4.0`)

Application multiplateforme **hors ligne et sans abonnement** conçue pour les choristes et chefs de chœur (partitions chorales en système ouvert : une portée par voix).

- **Applications natives** : macOS, Windows et Android via **Tauri v2** (cœur **Rust** + interface **React / TypeScript**).
- **Web PWA statique** : même code frontend compilé via `npm run build:web` (`dist-web/`) grâce à l'abstraction `PlatformAdapter`.

---

## Fonctionnalités principales

- **Import PDF 100 % local et hors ligne** : rastérisation Rust pure (`hayro 0.10`) + reconnaissance optique par modèles ONNX locaux (`homr`), multi-threading adaptatif (*Éco / Auto / Rapide*), choix de qualité (*Rapide / Standard / Haute précision*) et mode *Scan photo / page gondolée* (normalisation d'éclairage + redressement parabolique auto-vérifié).
- **Lecture fidèle des partitions chorales** : détection automatique des noms de pupitres dans la marge du PDF (`Soli`, `Soprano`, `Alto 1`, `Alto 2`, `Ténor`, `Basse`…), gestion des portées masquées / entrées progressives, lecture explicite du tempo et des chiffrages complexes (`7/4`, `5/4`, `7/8`, `6/8`, `12/8`, `3/4`, `4/4`…), barres de reprise `:||:`, triolets, liaisons inter-mesures et sauts de ligne.
- **Visualisation interactive & comparaison** : modes *Continu* / *Paginé*, mode *Côte à côte* (Partition + PDF original) avec défilement synchronisé et zooms indépendants (*pinch-to-zoom* trackpad), curseur de lecture rouge invariant au zoom (poignée déplaçable, double-clic pour repositionner).
- **Vraies voix enregistrées** : banques de sons `.sf2` au choix dans les Préférences (`⌘,`), avec timbre par défaut des voix (Chœur « Aah », Voix « Ooh », piano) ; synthétiseur intégré léger sinon.
- **Mixeur par pupitre** : boutons `S` (*Solo*), `A` (*En avant*), `E` (*Égal*), `M` (*Muet*), **curseur de volume individuel `0–100 %`**, octaveur `-1 / 0 / +1`, choix d'instrument (menu portail toujours au premier plan), renommage direct des voix et accord de départ.
- **Mode édition de la partition** : bouton **Modifier** pour passer de la lecture à l'édition (rien ne change par inadvertance en lecture). Une barre d'outils dédiée permet d'**ajouter des notes, des silences et des paroles directement sur la partition** : outil *Note* / *Silence* + durée choisie (le pointeur prend la figure de l'outil au survol d'une portée), clic à l'endroit voulu (Alt+clic : note ajoutée à l'accord ; outil *Note* sur un silence : il devient la note, la fin du silence est conservée ; outil *Silence* sur une note : elle devient un silence), `↑/↓` ou **glisser la note vers le haut / le bas** pour la hauteur, `←/→` pour passer d'une note à l'autre, `3`–`7` pour les durées, `.` pour le point, `Suppr`, altérations, `⌘Z` / `⇧⌘Z`. Outil **Liaison** : clic sur la note de départ puis sur la note d'arrivée — même note tenue : notes liées, jouées d'un seul son ; notes différentes ou éloignées : liaison de phrasé (sur plusieurs mesures si besoin) ; relier deux notes déjà liées retire la liaison. **Double-clic** sur une syllabe (ou une note) pour la saisir : `Entrée` valide, `Tab` passe à la note suivante (même dans la mesure suivante). Un indicateur affiche la longueur de la mesure (`3 ½ / 4 temps`, orange si incomplète, rouge si trop longue). Chaque modification est enregistrée aussitôt.
- **Éditeur détaillé par mesure** : bouton *Mesure détaillée…* du mode édition pour ouvrir une **portée SVG interactive**, avec l'**extrait du PDF original encadré dans son contexte** (glisser-déposer vertical des notes avec retour sonore, ajout au clic dans la zone `+`, durées, point, triolet, altérations, liaisons de prolongation et de phrasé, armure/chiffrage/clef) + **relecture approfondie automatique** optionnelle à la demande.
- **Outils de répétition** : reprises, 1re/2e fois, D.C./D.S./Coda jouées dans l'ordre ; lecture au rythme exact (indépendante de l'affichage) ; **liaisons respectées** (notes liées jouées d'un seul son, même par-dessus une barre de mesure ; notes sous une liaison de phrasé **coulées** : sans silence et sans nouvelle attaque, la hauteur glisse d'une note à l'autre) ; **boucle A–B** avec accélération progressive ; **métronome** (son Bip / Bois / Tic, volume réglable) et **décompte** ; **mode sombre** pour toute l'interface ; **vitesse en %** ; **repères** imprimés ou nommés (« Refrain », « Coda »…).
- **Chant avec les paroles** (application de bureau) : bouton *Chant* → chaque pupitre est chanté par une voix de synthèse (voix de femme pour sopranos/altos, voix d'hommes pour ténors/basses), juste pour apprendre sa partie, avec une interprétation réglable par pupitre (de *Droit* à *Très expressif*) et un peu d'effet de salle ; les pistes sont **mixées en temps réel** par le mixeur (S/A/E/M, volumes). À un autre tempo que celui de la génération, la lecture repasse aux instruments, puis revient au chant au tempo d'origine. Voix téléchargées une fois (~1,1 Go, usage privé).
- **Paroles** : importées des PDF numériques, lues sur les partitions scannées (module optionnel hors ligne de 8 Mo), modifiables dans l'éditeur de mesure.
- **Reprise de session** : l'application se rouvre sur le même Book, le même morceau et la même mesure, avec le même affichage.
- **Suivi de tempo & persistance** : modes *Oreille* et *Suivi* (recalage + déduction du BPM par double-tap), réglage du tempo par clic-glissé, sauvegarde automatique du tempo par morceau, gestion des **Books** (propriétés, réordonnancement, import/export `.choralbook`) et **Préférences de l'application** (`⌘,`) pour mémoriser son pupitre par défaut sur tous les Books.

---

## Installation

**Télécharger la dernière version : <https://github.com/arkoan/whatsthepart/releases/latest>** (rubrique *Assets* en bas de la page).

- **macOS 11 ou plus récent, Mac Apple Silicon (M1 et suivants)** : ouvrir le `.dmg` et glisser *What's The Part!* dans Applications. L'application n'est pas signée par Apple : au premier lancement, macOS la bloque ; ouvrir *Réglages Système > Confidentialité et sécurité* et cliquer sur « Ouvrir quand même ».
- **Windows 10/11** : lancer `…-setup.exe` (installation pour l'utilisateur, sans droits administrateur) ou le `.msi`. Si SmartScreen s'affiche : « Informations complémentaires » > « Exécuter quand même ».

Les modèles de lecture des PDF, les voix du chant et les banques de sons sont téléchargés depuis l'application, à la demande.

Les versions publiées se mettent à jour d'elles-mêmes : une fenêtre propose la nouvelle version au lancement (ou via *Rechercher des mises à jour…*), puis l'application redémarre.

### Produire les installeurs

- **Release** : pousser un tag `vX.Y.Z` ; le workflow `.github/workflows/release.yml` construit macOS (Apple Silicon) et Windows sur GitHub Actions et prépare un brouillon de release avec les installeurs.
- **Mise à jour automatique** : à activer une fois dans les réglages du dépôt GitHub (voir l'en-tête du workflow) — clé générée par `npx tauri signer generate -w ~/.tauri/whatsthepart.key`, clé publique et adresse du `latest.json` en variables, clé privée et mot de passe en secrets.
- **Essai depuis une branche** : onglet *Actions* > « Versions installables » > *Run workflow* ; les installeurs sont joints au run (artefacts).
- **En local sur Mac** : `npm run tauri build -- --target aarch64-apple-darwin` → `src-tauri/target/aarch64-apple-darwin/release/bundle/` (`.app` et `.dmg` ; la création du `.dmg` demande au terminal l'autorisation de piloter le Finder).

---

## Démarrage rapide

### Prérequis
- Node.js 20+ & npm
- Rust toolchain (`rustup`, Cargo)

### Commandes de développement & compilation

```bash
# Installation des dépendances frontend
npm install

# Lancement en mode desktop Tauri v2
npm run tauri dev

# Build frontend Tauri (TypeScript + Vite)
npm run build

# Build Web PWA statique (dist-web/)
npm run build:web

# Tests frontend (reprises, séquenceur de lecture)
npm test

# Tests unitaires Rust (OMR, MusicXML, audio)
cd src-tauri && cargo test --lib
```

---

## Raccourcis clavier

- `Espace` : Lecture / Pause
- `←` / `→` : Mesure précédente / suivante
- `Début` (`Home`) : Revenir à la mesure 1
- `L` : Boucle (1er appui : début, 2e : fin, 3e : arrêt)
- `Modifier` (barre de la partition) : mode édition ; `Échap` : désélectionner puis revenir en lecture
- En mode édition : `↑/↓` hauteur (`⇧` : octave), `←/→` note précédente / suivante, `3`–`7` durées (double-croche → ronde), `.` point, `Suppr` supprimer, `Entrée` paroles, `⌘Z` / `⇧⌘Z` annuler / rétablir
- `Double-clic` sur la partition : Déplacer le curseur de lecture
- `⌘,` : Préférences de l'application (pupitre par défaut)
- `⌘N` / `⌘O` / `⌘I` / `⌘S` / `⇧⌘S` : Nouveau Book / Ouvrir / Importer un PDF / Enregistrer / Enregistrer sous… (un Book s'ouvre et s'enregistre comme un document `.choralbook` ; si son fichier est modifié ailleurs — autre ordinateur, dossier partagé —, il se recharge tout seul sans bouger l'affichage, ou, en cas de modifications en cours, une fenêtre propose de les abandonner ou d'enregistrer sa version sous un autre nom)

---

## Documentation & Skills

- [Spécification fonctionnelle](docs/sp_cification_fonctionnelle_choralreader.md)
- [Spécification technique](docs/sp_cification_technique_choralreader.md)
- Guide & skills Antigravity versionnés dans [AGENTS.md](AGENTS.md) et `.agents/skills/` :
  - `omr-choral-pipeline`
  - `musicxml-choral-rules`
  - `choral-audio-engine`
  - `score-viewer-ux`
  - `tauri-pwa-release`
