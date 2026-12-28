# Spécification Fonctionnelle — What's The Part! (`v1.5.0`)

## 1. Vision produit
Offrir aux choristes et chefs de chœur une application **simple, légère, autonome et sans abonnement** (**macOS, Windows, Android** et **Web PWA**) au vocabulaire **100 % musicien** (sans jargon technique) pour importer une partition PDF, répéter sa propre voix avec un mixage fin, vérifier une note à l'oreille au simple clic, suivre le rythme réel d'une répétition, corriger rapidement une mesure sur portée interactive et organiser ses programmes en **Books**.

---

## 2. Utilisateurs cibles et cas d'usage
* **Choriste en apprentissage** : choisit une fois son pupitre par défaut dans les préférences de l'application, ouvre une partition ou un Book, règle la balance fine voix par voix, ajuste le tempo par clic-glissé et écoute l'accord de départ.
* **Choriste en autonomie (révision)** : passe sa voix en mode *Muet (`M`)* pour chanter seul sur l'accompagnement des autres pupitres, ou en *En avant (`A`)* pour entendre sa ligne ressortir au-dessus du chœur.
* **Choriste ou chef en répétition** : active le mode *Suivi*, clique sur une note pour recaler le pointeur si le chœur ralentit ou accélère, puis clique sur une seconde note pour caler automatiquement le tempo.
* **Chef de chœur / responsable de pupitre** : importe les PDF en local sur Mac/PC (y compris des scans photo de livrets ou des mesures asymétriques comme le `7/4`), retouche si besoin des notes et des paroles en mode édition, regroupe le programme dans un **Book** et l'exporte pour tout le chœur.

---

## 3. Fonctionnalités implémentées (`v1.5.0`)

### F1 — Import PDF hors ligne & ouverture de partitions
* **Popup d'import PDF compacte** avec info-bulles explicatives (`?`) :
  * **Qualité de lecture** : *Rapide*, *Standard* (recommandé selon le matériel), *Haute précision*.
  * **Vitesse** : *Éco*, *Auto*, *Rapide* (exploitation multi-cœurs adaptative).
  * **Scan photo / page gondolée** : active la normalisation d'éclairage et le redressement parabolique des portées courbées (sans jamais dégrader les PDF numériques propres).
  * Téléchargement unique du module de lecture hors ligne (~100 Mo) et barre de progression page par page.
* **Extraction intelligente du PDF** :
  * Détection automatique du **tempo initial** (`♩ = 86`, `q = 60`, etc.).
  * Détection automatique des **noms de pupitres** dans la marge gauche (`Soli`, `Soprano`, `Alto 1`, `Alto 2`, `Ténor`, `Basse`, etc.).
  * **Paroles des partitions scannées** : lecture automatique hors ligne (module optionnel de 8 Mo installé depuis la fenêtre d'import), à vérifier dans l'éditeur de mesure.
  * Import automatique des **paroles** des PDF numériques (une ligne de paroles par portée), placées syllabe par syllabe sous les notes, avec conservation à l'identique du texte imprimé (tirets de coupe, prolongations, apostrophes, élisions). Les bas de page ne sont jamais importés.
  * Détection des **chiffrages complexes et asymétriques** (`7/4`, `5/4`, `5/8`, `7/8`, `6/8`, `9/8`, `12/8`, `2/2`, `3/2`, `3/4`, `4/4`…), des entrées progressives de voix et des portées masquées.
* **Ouverture directe** de partitions (`.choral`, `.musicxml`, `.xml`) et de Books (`.choralbook`), y compris sur la Web PWA.

### F2 — Visualisation de la partition & comparaison avec l'original
* Modes d'affichage **Continu** et **Paginé**, mode sombre / pupitre optionnel.
* Mode **Côte à côte** (*Partition* + *Original*) avec **défilement synchronisé** par interpolation des mesures et barres de zoom indépendantes compatibles **pinch-to-zoom** au trackpad.
* **Curseur vertical rouge invariant au zoom** :
  * Déplacement par glisser-déposer **uniquement via la poignée ronde rouge** en haut de la barre (pour ne pas gêner le clic sur les notes).
  * **Double-clic** sur la partition pour replacer le curseur à la position voulue.

### F3 — Mixeur compact par pupitre (panneau latéral)
Empilé au-dessus du répertoire dans le panneau latéral gauche (repliable) pour maximiser la surface de partition :
* **Nom de voix éditable** directement en ligne.
* **Boutons `S · A · E · M`** :
  * **S** (*Solo*) : seule cette voix est entendue.
  * **A** (*En avant*) : cette voix ressort au-dessus du reste du chœur (~28 % sur les autres voix).
  * **E** (*Égal*) : toutes les voix au même niveau.
  * **M** (*Muet*) : voix coupée.
* **Curseur de volume individuel (`0–100 %`)** par pupitre.
* **Octaveur (`-1` / `0` / `+1`)** et **menu d'instruments** (Piano, Orgue, Chœur *Aah* / *Ooh*, Cordes, Flûte…) affiché au-dessus de toute l'interface.

### F4 — Modes au toucher & contrôles de lecture
1. **Mode « Oreille » (par défaut à l'arrêt)** :
   * Simple clic sur une note (zone de clic élargie autour de la note, surlignée au survol) → écoute immédiate (avec timbre, volume, octave et transposition du pupitre).
   * Bouton **Accord de départ** → joue simultanément la première note de chaque voix active sur la mesure courante.
2. **Mode « Suivi » (actif pendant la lecture)** :
   * 1er tap sur une note → recalage immédiat du curseur.
   * 2e tap sur une note suivante → calcul et lissage automatique du BPM (plage 30–220 BPM, timeout 12 s).
3. **Outils de répétition** :
   * **Reprises** (`||: :||`, 1re/2e fois, D.C., D.S., Coda, Fine) jouées dans l'ordre d'exécution, y compris pour les PDF importés.
   * **Boucle A–B** (bouton *Boucle* ou touche `L`) avec option *Accélérer à chaque passage* (ex. de 70 % à 100 % par paliers de 5 %).
   * **Métronome** (accent sur le 1er temps, battue à la noire pointée en 6/8) et **Décompte** d'une mesure avant le départ.
   * **Liaisons** : deux notes reliées par une liaison de prolongation sont jouées **d'un seul son**, y compris par-dessus une barre de mesure ; une liaison de phrasé entre deux notes identiques voisines aussi. Sous une liaison de phrasé entre notes différentes, les notes sont **coulées** : sans silence ni nouvelle attaque, la hauteur glisse d'une note à l'autre (~60 ms). Exceptions, rejouées normalement : écart de plus d'une octave, ou pupitre qui joue plusieurs notes à la fois à cet endroit. Le glissé est plus naturel avec un timbre tenu (chœur, voix, cordes, orgue) qu'avec le piano.
   * **Vitesse de lecture en %** (50 à 120 %) sans modifier le tempo enregistré du morceau.
   * **Repères** : repères imprimés sur la partition et repères nommés (« Refrain », « Coda »…) enregistrés dans le Book.
4. **Barre de transport compacte** :
   * Navigation morceau précédent / suivant du Book, distincte des boutons de lecture (**Début**, **−1 mesure**, **Lecture/Pause**, **+1 mesure**).
   * **Tempo éditable au clic-glissé** horizontal/vertical (ou saisie / `-` `+`) avec **persistance automatique par morceau**.
   * **Transposition globale** en demi-tons (`-12` à `+12`).
   * Raccourcis clavier (`Espace`, `←`, `→`, `Début`).

### F5 — Mode édition et éditeur de mesure
* **Mode lecture / mode édition** : le bouton **Modifier** de la barre de la partition passe en mode édition (cadre vert autour de la partition) ; `Échap` ou *Terminer* revient en lecture. En lecture, aucun clic ne modifie la partition.
* **Barre d'outils d'édition** (visible seulement en mode édition) : outils *Sélection*, *Note*, *Silence*, *Paroles* ; durées (ronde → double-croche), point, triolet ; altérations `♮ / ♯ / ♭` ; liaison de tenue ; note ↔ silence ; suppression ; *Annuler* / *Rétablir* ; *Mesure détaillée…* ; *Terminer*.
  * **Liaison** : outil *Liaison*, clic sur la note de départ puis sur la note d'arrivée (même pupitre, dans n'importe quel ordre). Deux notes qui se suivent à la même hauteur sont **liées** (jouées et chantées d'un seul son) ; sinon une **liaison de phrasé** les relie, éventuellement sur plusieurs mesures. Relier à nouveau deux notes liées retire la liaison.
  * **Ajout** : avec l'outil *Note* (ou *Silence*) et une durée choisie — le pointeur prend alors la figure de l'outil (croche, noire, soupir…) au survol d'une portée —, un clic sur la portée insère la note à l'endroit cliqué, à la hauteur cliquée (suivant la clef et l'armure) ; la mise en page se réajuste. `Alt`+clic sur une note y ajoute une note d'accord. Avec l'outil *Note*, un clic sur un silence (une pause par exemple) le remplace par la note et complète la fin du silence avec des silences : la mesure garde sa longueur. Avec l'outil *Silence*, un clic sur une note la change en silence de même durée. Les silences ont une zone de clic élargie ; une mesure qui ne contient qu'une pause se vise d'un clic n'importe où sur la portée. Chaque note ajoutée ou modifiée sonne brièvement.
  * **Sélection** : un clic sur une note ou un silence la sélectionne (en bleu) ; `↑/↓` change la hauteur (`⇧` : octave), de même qu'un **glisser vertical** de la note (outils *Sélection* et *Note* : la note suit le pointeur de degré en degré et sonne à chaque palier, la modification est écrite au relâchement), `←/→` passe à la note voisine (y compris dans les mesures voisines), `3`–`7` change la durée, `.` le point, `Suppr` supprime.
  * **Indicateur de longueur** : `Mes. 12 · Alto : 3 ½ / 4 temps` — vert si la mesure est complète, orange si incomplète, rouge si trop longue.
  * **Paroles** : double-clic sur une syllabe (ou sur une note) ouvre un champ sous la note : `Entrée` valide, `Tab` / `Maj+Tab` valide et passe à la note chantée suivante / précédente (y compris dans la mesure suivante), `Échap` annule.
  * Chaque modification est **enregistrée aussitôt** ; `⌘Z` / `⇧⌘Z` annulent et rétablissent pendant la séance. La lecture reste possible pendant l'édition.
  * Les mesures à plusieurs voix superposées sur une même portée se modifient dans l'éditeur détaillé.
* **Éditeur détaillé** (*Mesure détaillée…*) : ouvre **instantanément** la mesure sélectionnée dans l'éditeur manuel (aucune analyse IA automatique au lancement).
* **Portée musicale SVG interactive** :
  * Glisser-déposer vertical des têtes de notes pour ajuster la hauteur avec retour sonore immédiat.
  * Zone **`+`** à droite de la portée pour ajouter une note directement à la hauteur cliquée.
  * Réglage rapide de la note sélectionnée : note ↔ silence, altérations (`♮ / ♯ / ♭`), durées, point, triolet, liaisons (y compris inter-mesures), suppression, raccourcis clavier (`↑/↓/←/→/Suppr`).
  * **Paroles** : champ *Parole* sur la note sélectionnée (`Glo-` si le mot continue, `a_` pour une syllabe tenue), passage à la note suivante par `Entrée`/`Tab`, syllabes affichées sous la portée interactive.
  * Édition de l'armure, du chiffrage (`4/4`, `3/4`, `5/4`, `7/4`, `6/8`, `7/8`, etc.) et de la clef (avec option *Toutes les voix*).
  * **Extrait du PDF original** : la mesure est encadrée dans son contexte (mesures voisines, autres pupitres, paroles) ; un clic l'agrandit. Bouton **Écouter** au tempo du morceau.
* **Relecture approfondie automatique (optionnel)** : section secondaire dépliable permettant, à la demande, de relancer une analyse haute précision (500 DPI) avec options (*Masquer paroles*, *Scan pâle*, *Encre épaisse*, *Voix simple*, *Armure & clef*).

### F6 — Books, session & préférences de l'application
* **Reprise de session** : à la réouverture, même Book, même morceau, même mesure, même affichage (Continu/Paginé, côte à côte, zooms, vitesse). Aucune partition de démonstration : sans morceau ouvert, un écran d'accueil propose d'importer un PDF ou d'ouvrir une partition.
* **Gestion complète des Books** : création, fenêtre *Propriétés du Book* (nom, chorale, saison, notes), filtre par titre, réordonnancement, suppression, import/export `.choralbook`.
* **Menu natif complet** (macOS/bureau) : *Préférences…* (`⌘,`), *Fichier* (*Nouveau Book*, *Ouvrir*, *Ouvrir récent*, *Importer un PDF*, *Enregistrer*, *Enregistrer sous…*, *Exporter la partition…*), *Book*, *Lecture*. Un Book est un document `.choralbook` : *Ouvrir* le relie à son fichier, *Enregistrer* le réécrit (le fichier est demandé la première fois). **Fichier modifié ailleurs** : l'appli vérifie la date du fichier du Book ouvert (toutes les 3 s et au retour au premier plan) ; s'il est plus récent, il est rechargé sans changer l'affichage (même morceau, position, zoom, mixage), après l'arrêt de la lecture si elle est en cours. S'il y a des modifications non enregistrées, une fenêtre « Version plus récente sur le disque » propose *Abandonner mes modifications* ou *Enregistrer ma version sous…* (le fichier du disque n'est pas touché).
* **Son des voix** (Préférences) : choix d'une **banque de vraies voix enregistrées** (`.sf2`, changement immédiat, ajout d'une banque personnelle) et d'un **timbre par défaut** pour toutes les voix (Chœur « Aah », Voix « Ooh », piano ou celui de la partition).
* **Préférences de l'application (`⌘,`)** : choix du **pupitre par défaut** (*Aucun*, *Soprano*, *Alto*, *Ténor*, *Basse* ou personnalisé) et de son mode (*En avant (A)* / *Solo (S)*), indépendant des Books et appliqué automatiquement à chaque ouverture de morceau si *Mon pupitre* est coché.

### F7 — Chant avec les paroles (application de bureau)
* Bouton **Chant** dans les outils de répétition : une fenêtre propose d'installer les voix (une fois, ~1,1 Go : voix de femme CHiAKi, voix d'hommes TIGER et Canary, prononciation anglaise), puis de **générer le chant** au tempo effectif actuel, langue *Automatique / Anglais / Français*.
* Avancement visible **piste par piste** (préparation de la voix, paroles et syllabes, chant phrase par phrase, effet de salle, mise à niveau, enregistrement) ; annulable.
* Voix par pupitre : *Soprano / Alto* → CHiAKi ; *Ténor* → TIGER ; *Baryton / Basse* → Canary. Chant **juste** avec une légère réverbération de salle. Une note liée (même par-dessus la barre) ou répétée sans syllabe sous une liaison est **tenue**, sans nouvelle attaque. **Interprétation** réglable par pupitre sur 5 niveaux (*Droit, Sobre, Naturel, Expressif, Très expressif* ; *Naturel* par défaut, mémorisé par nom de pupitre) : vibrato, attaques et liaisons de plus en plus présents, le centre de chaque note restant juste à tous les niveaux ; un pupitre sans paroles est chanté sur « loo / lou ».
* Lecture : les pistes chantées remplacent les instruments des pupitres concernés et sont **mixées en temps réel** (En avant, Solo, Égal, Muet, volume). Si le tempo diffère du tempo de génération, la lecture repasse aux instruments ; elle revient au chant dès que le tempo d'origine est rétabli. Une modification de la partition (notes, paroles) ou de la transposition demande une nouvelle génération.

---

## 4. Règles de gestion
* Les taps trop rapprochés, les retours en arrière, les pauses de plus de **12 secondes** ou les tempos calculés hors plage (**30–220 BPM**) déclenchent uniquement un recalage de position sans modifier le tempo.
* Les notes liées (`<tie>`) sont jouées en une seule tenue continue (sans ré-attaque).
* Le changement d'octave par portée et la transposition globale n'altèrent pas la gravure de la partition, uniquement le son produit.
* Aucun compte ni connexion Internet n'est requis pour l'usage local hors ligne.

---

## 5. Évolutions futures envisagées
* Synchronisation et partage cloud optionnel via Google Drive (OAuth 2.0 PKCE).
* Option de délégation serveur OMR (`RemoteServerOmrBackend`) pour accélérer l'import PDF sur smartphones modestes.
