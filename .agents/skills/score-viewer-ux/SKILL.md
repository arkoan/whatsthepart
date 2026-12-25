---
name: score-viewer-ux
description: >-
  Use this skill when modifying the React UI, score rendering, playback cursor,
  side-by-side PDF sync, pinch-to-zoom, interactive SVG measure editor, compact
  PDF import modal, voice mixer, or app preferences in src/components/ or src/styles.css.
---

# Interface musicien & rendu de partition (`What's The Part!`)

## Principes ergonomiques non négociables

1. **Vocabulaire 100 % musicien**
   - Aucun jargon interne visible (*Verovio*, *WASM*, *OMR*, *ONNX*, *hayro*, *Raster*, *.choralbook*, *DPI*).
   - Utiliser *Partition*, *Original*, *Pupitres*, *En avant (`A`)*, *Solo (`S`)*, *Égal (`E`)*, *Muet (`M`)*, *Book*, *Modifier* (mode édition), *Mesure détaillée…*, *Qualité de lecture*, *Relecture approfondie automatique*.

2. **Style visuel**
   - *Flat design* clair, compact (faible hauteur de barres d'outils, espace maximal pour la partition), palette vert émeraude (`--accent: #10b981`, `--accent-strong: #059669`, `--bg-app: #f2f7f4`).

3. **Rendu de partition & curseur de lecture (`src/components/ScoreViewer.tsx`)**
   - Rendu SVG via `src/services/verovioEngine.ts` (modes *Continu* et *Paginé*).
   - **Curseur vertical rouge invariant au zoom** : positionné en pourcentages exacts dans `.verovio-svg-host` pour ne jamais se décaler ni chevaucher deux systèmes lorsqu'on zoome.
   - **Ancres du curseur** : centre de la **tête** de note (`g.notehead`, jamais le groupe entier : altérations et crochets décaleraient l'ancre), début **et fin de chaque mesure** (les reprises dépliées créent des sauts de temps entre mesures), et abscisses forcées croissantes sur une ligne : le curseur ne recule jamais, sauf aux reprises.
   - **Interactions précises** :
     - **Simple clic** sur une note (mode *Oreille*) : joue uniquement la note. La zone cliquable est élargie (`findNoteGroupNear` : ≈ 1,6 × largeur et 1,3 × hauteur de la tête, dans le système sous le pointeur) et la note visée s'allume au survol (`choral-note-near`).
     - **Double-clic** sur la partition : déplace le curseur à cet endroit.
     - **Glisser la poignée rouge** (cercle en haut du curseur uniquement, `pointer-events: none` sur la ligne verticale) : déplace librement la barre de lecture sans bloquer les clics sur les notes.
     - **Pas de clic droit d'édition** : la partition ne se modifie qu'en **mode édition** (bouton *Modifier*, `Échap` pour sortir).
   - **Mode édition** (`src/hooks/useScoreEditor.ts`, `src/components/EditToolbar.tsx`, opérations pures dans `src/services/measureEditing.ts`) :
     - `ScoreViewer` traduit un clic en `EditHit` (pupitre, mesure, note visée, indice d'insertion d'après l'abscisse, hauteur en demi-interlignes d'après les 5 `path` de `g.staff`). Les événements d'une mesure correspondent aux `g.note, g.rest, g.mRest` de sa portée **dans l'ordre du dessin** ; si leur nombre diffère (voix superposées, notes d'ornement), l'édition renvoie vers *Mesure détaillée…*.
     - Lecture de la mesure : `omrReanalyzeMeasure("", …, musicxml)` (sans PDF) ; calcul : `replaceMeasureInProject("", …, musicxml)` (sans fichier), affichage immédiat, puis **enregistrement différé** (`saveProject` 350 ms après la dernière modification, écritures enchaînées, vidé au changement de morceau, à la sortie du mode édition et avant *Mesure détaillée…*). Pile d'annulation de MusicXML.
     - Réactivité : les commandes natives qui lisent ou écrivent des fichiers sont `async` (jamais sur le fil de la fenêtre) ; `save_project_full` recopie `source.pdf` tel quel (`raw_copy_file`, fichier temporaire puis renommage) au lieu de le recompresser ; `renderMusicXmlWithVerovio` lit les hauteurs dans le MEI (`midiPitchesFromMei`) au lieu d'appeler `getMIDIValuesForElement` note par note.
     - Outil *Note* sur un silence : `replaceRestWithNote` (la fin du silence reste en silences) ; outil *Silence* sur une note : `toggleRest`. Zone de clic des silences élargie (≈ 2 interlignes) ; mesure à pause unique : tout clic sur la portée la vise.
     - Figures de durée des boutons dessinées en SVG (`DurationIcon`) : les caractères Unicode de notes et silences (𝅝 𝅗𝅥 𝄻 𝄼 𝄽…) manquent dans les polices d'interface.
     - Sélection surlignée (`choral-edit-selected`, bleu, prime sur le survol) ; champ de paroles positionné sous la note (`.score-lyric-input`), `Entrée` / `Tab` / `Maj+Tab` / `Échap`.
     - **La vue ne bouge pas pendant l'édition** : pas de suivi du curseur en mode édition sans lecture ; le champ des paroles prend le focus avec `preventScroll` (WebKit recentrerait l'élément) et ne fait défiler que s'il sort de la fenêtre ; `scrollPinRef` fige la position 2,5 s après chaque clic ou validation et la rétablit après le redessin (molette, glisser, barre de défilement ou `PageUp/PageDown` la libèrent).
     - Clavier en phase de capture (prioritaire sur les raccourcis de lecture, sauf `Espace`).
     - Outils *Note* / *Silence* : pointeur à la figure de l'outil (`durationCursor` dans `DurationIcon.tsx` : SVG en `data:` avec liseré blanc, point actif sur la tête de note ou le centre du silence, mis en cache). Il n'apparaît qu'**au survol d'une portée** (classe `over-staff` posée au survol, à moins de 2,5 interlignes des lignes) ; ailleurs, la croix habituelle. La flèche haut-bas d'une note sélectionnée reste prioritaire.
     - **Outil Liaison** : départ puis arrivée (`linkStartRef`), `planLink` décide prolongation (positions consécutives, même `step/octave`, y compris dernière note → première note de la mesure suivante) ou phrasé (têtes de groupe). Les deux bouts sont écrits explicitement avec `replaceMeasureInProject(..., { syncAdjacent: false })` (Rust `replace_measure_in_musicxml_with_options`, web `replaceWebMeasureInXml(..., syncAdjacent)`) : la synchronisation automatique des mesures voisines ajouterait sinon des bouts parasites aux liaisons longues. Piège corrigé : un `tie_start` sans `tie_stop` sur la note suivante est effacé à l'écriture (la note était alors rejouée). L'ancien bouton « lier à la suivante » a été retiré au profit de l'outil.
     - **Numéros de mesure** : `NoteEntry.measureNumber` / `MeasureEntry.measureNumber` comptent les mesures dessinées (1, 2, 3…), alors que `<measure number>` du MusicXML peut différer (levée, numérotation du PDF). Le musicien cite le numéro affiché : vérifier la correspondance avant de chercher dans le fichier.
     - **Glisser vertical d'une note** (outils *Sélection* et *Note*, sans Alt) : `pitchDragRef` capture le pointeur sur la note visée (`g.note`, ou son `g.chord`), déplace le dessin par `style.transform` (demi-interligne mesuré sur les lignes de la portée, converti avec `getScreenCTM().d`), joue l'aperçu à chaque degré (`pitchDrag.preview`) et n'écrit qu'**une** modification au relâchement (`pitchDrag.commit` → `transposeEvent`). Cible passée explicitement (la sélection React n'est pas encore à jour au `pointerdown`).
     - Enregistrements de partition sérialisés côté Rust (`SAVE_LOCK` dans `save_project_full`) : l'enregistrement différé et ⌘S écrivaient le même fichier temporaire en même temps. Les erreurs des commandes natives sont des chaînes, pas des `Error` : `errorText()` dans `App.tsx`.
   - **Vue côte à côte (Partition + Original)** :
     - Barres de zoom indépendantes + support *pinch-to-zoom* trackpad (`src/hooks/usePinchZoom.ts`) sur chaque volet.
     - Défilement synchronisé par interpolation des index de mesures (`omr_map.json`).
     - Clé `sourcePdfKey` réinitialisée immédiatement au changement de morceau pour éviter tout décalage entre partition et PDF original.

4. **Éditeur de mesure visuel instantané (`src/components/MeasureRepairModal.tsx`)**
   - **Jamais d'analyse IA automatique à l'ouverture** : appelle `omrReanalyzeMeasure` avec `skip_ai: true` pour obtenir instantanément les événements éditables + l'extrait PDF rapide.
   - **Portée SVG interactive** :
     - Glisser-déposer vertical des têtes de notes pour changer la hauteur (avec retour audio immédiat).
     - Zone **`+`** interactive à droite de la portée pour insérer une note directement à la hauteur cliquée.
     - Barre compacte de sélection (note/silence, altérations `♮/♯/♭`, durées, point, triolet, liaisons inter-mesures, suppression, raccourcis `↑/↓/←/→/Suppr`).
     - Champ **Parole** de la note sélectionnée (forme imprimée : `Glo-` si le mot continue, `a_` pour une syllabe tenue) ; `Entrée`/`Tab` passe à la note chantée suivante, `Maj+Tab` à la précédente. Les syllabes s'affichent sous la portée et sont cliquables. Une relecture automatique conserve les paroles (`withLyricsFrom`).
   - **Extrait du PDF original encadré, jamais découpé au ras** (`render_measure_crop_data_url`) : la mesure est encadrée en émeraude (intérieur légèrement teinté) au milieu de son contexte — ~1 mesure de chaque côté, portées voisines, paroles. Clic sur l'extrait : agrandissement à taille réelle avec défilement.
   - Section **Relecture approfondie automatique (optionnel)** repliée par défaut, déclenchée uniquement sur demande explicite.

5. **Mixeur latéral & popovers (`src/components/MixerPanel.tsx`)**
   - Empilé au-dessus de la liste des morceaux dans le panneau gauche : nom éditable, boutons `S · A · E · M`, octaveur `-1 / 0 / +1`, icône instrument, et curseur de volume individuel `0–100 %`.
   - **Menu déroulant des instruments rendu via `createPortal(..., document.body)`** (`position: fixed; z-index: 9999;`) avec bascule automatique haut/bas afin de ne jamais être tronqué ou masqué par la liste des morceaux.

6. **Popup d'import PDF compacte (`src/components/PdfImportModal.tsx`)**
   - Largeur compacte (`470px`), explications regroupées dans des info-bulles (`HelpCircle`), zéro texte technique envahissant.

7. **Outils de répétition (`src/components/RehearsalBar.tsx`)** dans la barre de transport : vitesse `50–120 %`, *Métronome* (icône dédiée `MetronomeIcon`, menu ▾ : son *Bip / Bois / Tic* et volume `0–100 %`, partagés avec le décompte, mémorisés dans `whatsthepart_playback_prefs_v1`), *Décompte*, *Boucle* (popover : mesures de début/fin, *Accélérer à chaque passage*, touche `L` : début → fin → arrêt) et *Repères* (repères imprimés `<rehearsal>` + repères nommés enregistrés dans `BookItem.markers`). Bouton **Chant** (application de bureau) : ouvre `SingingModal` (voix à télécharger avec taille et progression, langue *Automatique / Anglais / Français*, tempo du chant = tempo effectif, puis avancement **piste par piste** : *Préparation de la voix → Paroles et syllabes → Chant (phrase n/N) → Effet de salle → Mise à niveau → Enregistrement*). États du bouton : neutre (pas de chant), vert (*lecture avec le chant*), orange `Chant ♩122` (tempo différent : instruments). Popovers en portail `position: fixed; z-index: 9999`.

8. **Mode sombre (toute l'interface)** : bouton lune de la partition → `applyTheme()` pose `<html data-theme="dark">` (appliqué dès `main.tsx`, mémorisé dans la session). Toutes les couleurs passent par les variables de `:root` (dont `--warn-*`, `--danger-*`, `--info-*`, `--staff-*` pour la portée de l'éditeur) redéfinies sous `:root[data-theme="dark"]` ; les pages de papier (partition, PDF original, extraits) sont inversées. **Ne jamais coder une couleur en dur** dans `styles.css` : ajouter une variable et sa valeur sombre.

9. **Session & accueil** : `src/services/session.ts` (`localStorage`, clé `whatsthepart_session_v1`) mémorise Book, morceau, position du curseur, Continu/Paginé, panneau latéral, mixeur, vitesse et réglages d'affichage de `ScoreViewer` ; l'application se rouvre dans cet état. Aucune partition de démonstration : sans morceau, écran d'accueil (*Importer un PDF* / *Ouvrir*).

10. **Préférences applicatives (`src/components/AppPreferencesModal.tsx`)** — section *Son des voix* : timbre par défaut (`defaultVoiceProgram` : partition / Chœur « Aah » 52 / Voix « Ooh » 53 / Piano 0, appliqué par `applyVoicePreference`) et *Banque de sons* (changement immédiat, *Ajouter une banque de sons…*).
   - Le pupitre par défaut (`Aucun`, `Soprano`, `Alto`, `Ténor`, `Basse` ou personnalisé) et son mode (`En avant (A)` / `Solo (S)`) sont stockés au niveau de l'application (`localStorage`, clé `whatsthepart_app_prefs_v1`), indépendants des Books, et accessibles depuis la sidebar ou `⌘,`.

## Validation

```bash
npm run build && npm run build:web && npm test
```
