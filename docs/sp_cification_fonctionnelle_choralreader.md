# Spécification Fonctionnelle — ChoralReader (`SPEC_FONCTIONNELLE.md`)

## 1. Vision produit
Offrir aux choristes et chefs de chœur une application simple, rapide, autonome et **sans abonnement** (**macOS, Windows, Android** et **Web PWA**) pour importer une partition PDF, répéter sa propre voix en l'isolant ou en mettant les autres en retrait, vérifier une note à l'oreille au simple toucher, suivre le rythme réel d'une répétition grâce à un pointeur recalable en direct, organiser ses programmes en **Books** et les partager via **Google Drive**.

---

## 2. Utilisateurs cibles et cas d'usage
* **Choriste en apprentissage** : importe la partition (ou ouvre un `.choralbook` partagé), active son pupitre en mode *En avant* (les autres voix restent discrètes pour l'oreille harmonique), ralentit le tempo et boucle un passage difficile.
* **Choriste en autonomie (révision)** : passe sa voix en mode *Muet* pour chanter seul sur l'accompagnement des autres pupitres.
* **Choriste ou chef en répétition** : active le mode *Suivi / Recalage*, tape sur une note pour recaler le pointeur si le chœur ralentit ou accélère, puis tape sur une seconde note pour caler automatiquement la vitesse de défilement.
* **Chef de chœur / responsable de pupitre** : prépare les partitions PDF sur Mac/PC, les regroupe dans un **Book**, puis le partage sur **Google Drive** pour que tout le chœur l'ouvre sur Android ou dans le navigateur (Web PWA).

---

## 3. Fonctionnalités détaillées

### F1 — Bibliothèque et import de PDF
* **Import PDF local** (macOS, Windows, Android) : barre de progression page par page pendant la conversion OMR.
* **Ouverture de projet `.choral` ou `.choralbook`** : disponible sur toutes les plateformes, y compris la Web PWA.
* **Liste des partitions** : titre, nombre de voix, tempo mémorisé et accès rapide à la dernière ouverture.

### F2 — Visualisation de la partition
* Deux modes d'affichage : **Page par page** (tablette / desktop) et **Défilement continu** (smartphone).
* Zoom fluide et centrage automatique sur la mesure en cours.
* Mode sombre / contraste élevé optionnel pour la lecture sur pupitre peu éclairé.

### F3 — Mixeur chorale par pupitre
Un bandeau compact et repliable affiche une ligne par portée détectée (ex. Soprano, Alto, Ténor, Basse) :
* **Sélecteur d'écoute à 4 états** :
  * **Solo** : seule cette voix est entendue.
  * **En avant** : cette voix à 100 %, toutes les autres atténuées (25–35 %) pour garder les repères harmoniques.
  * **Égal** : toutes les voix au même volume.
  * **Muet** : voix coupée pour chanter seul.
* **Correcteur d'octave (`-1` / `0` / `+1`)** : correction en un clic des ténors si l'OMR a ignoré une clé de sol octaviée (`8vb`).
* **Choix du timbre** : assigner un son distinct à sa voix (piano, orgue doux, chœur *aah*) pour mieux la repérer.
* **Renommage du pupitre** : personnaliser librement les libellés (Soprano, S1, S2, Alto, etc.).

### F4 — Deux modes au toucher (clairement distingués)
Un sélecteur visible en permanence dans la barre supérieure évite toute confusion :

1. **Mode « Oreille » (actif à l'arrêt par défaut)**
   * Toucher une note la joue **instantanément** avec le timbre et l'octave corrigée de sa portée, tout en la surlignant brièvement.
   * Bouton **« Accord de départ »** : joue simultanément la première note de chaque voix active sur la mesure sélectionnée (ou la première mesure visible).
2. **Mode « Suivi / Recalage » (actif dès que le pointeur de tempo tourne)**
   * Toucher une note **ne coupe pas la répétition** : le pointeur se recale immédiatement dessus.
   * Un **second tap** sur une note suivante calcule automatiquement le nouveau tempo d'après le temps réel écoulé et la distance musicale entre les deux notes.
   * Confirmation visuelle discrète : léger flash sur la note et badge temporaire (ex. `♩ = 84`).

### F5 — Contrôles de répétition
* **Lecture / Pause / Stop** et retour rapide au début ou à la mesure précédente.
* **Réglage manuel du tempo** (`- / +` et saisie directe en BPM).
* **Boucle A–B** : sélection d'une mesure de début et d'une mesure de fin.
* **Transposition globale** en demi-tons.
* **Métronome optionnel** avec décompte d'une mesure avant le départ.

### F6 — Correction rapide après import PDF
* Mode **Édition** permettant de toucher une note pour la monter/descendre d'un demi-ton ou d'un degré, changer sa durée, la supprimer ou la transformer en silence.
* Les corrections sont enregistrées définitivement dans le fichier `.choral`.

### F7 — Création et gestion des Books
* **Créer un Book** : nommer un programme (ex. *Répétition mardi*, *Concert de Noël*) et y ajouter des partitions déjà importées.
* **Organisation** : réordonner par glisser-déposer (ou flèches sur mobile), retirer une partition du Book sans la supprimer de la bibliothèque.
* **Mémo par morceau** : courte note visible dans le panneau (ex. *« Attention à la reprise mesure 16 »*).
* **Duplication et export `.choralbook`** pour partager tout un programme en un seul fichier.

### F8 — Panneau d'accès rapide en répétition
* **Panneau latéral rétractable** (desktop / tablette) ou **volet coulissant** (smartphone) accessible sans quitter la partition.
* Liste numérotée du Book avec titre, tempo mémorisé, transposition, mémo et surbrillance du morceau actif.
* Boutons **« Précédent / Suivant »** dans la barre de transport (compatible pédale Bluetooth).
* Filtre rapide par titre.
* Option **« Garder mon pupitre »** : conserve automatiquement le mode d'écoute (*Solo* ou *En avant*) sur son propre pupitre lors du passage au morceau suivant.

### F9 — Intégration Google Drive (import & partage)
* **Connexion facultative** : l'application reste 100 % utilisable hors ligne sans compte Google.
* **Récupérer des partitions** : parcourir ses dossiers Drive (y compris un dossier partagé de chorale) et importer un PDF, `.choral` ou `.choralbook`. Tout fichier importé est mis en cache localement.
* **Partager un Book** : bouton **« Partager via Drive »** qui empaquette le programme en `.choralbook`, l'envoie dans `Mon Drive/ChoralReader/` et génère un lien partageable (lecture seule ou modification).
* **Synchronisation simple** : préparer sur Mac/PC → pousser vers Drive → ouvrir sur Android ou Web PWA.

---

## 4. Règles de gestion
* Les taps trop rapprochés sur la même note, les retours en arrière, les pauses de plus de **12 secondes** entre deux taps ou les tempos calculés hors plage (**30–220 BPM**) déclenchent uniquement un **recalage de position** sans modifier le tempo courant.
* Le changement d'octave par portée n'altère pas l'affichage visuel de la partition, uniquement le son produit.
* Aucun compte ni connexion Internet n'est requis pour l'usage local hors ligne.

---

## 5. Feuille de route
* **Version 1 (MVP bureau — macOS / Windows)** : import PDF (OMR local), affichage Verovio, mixeur par portée avec `-1/+1 octave`, moteur audio `cpal` + `rustysynth`, mode *Oreille* + accord de départ, mode *Suivi / Recalage*, sauvegarde `.choral`, Books (`book.json`) et panneau latéral.
* **Version 2 (Portage Android, Web PWA & Drive)** : `PlatformAdapter` + build `dist-web`, import/export `.choralbook`, volet coulissant tactile, boucle A–B, métronome, mode sombre et connexion Google Drive.
* **Version 3 (Autonomie mobile & Édition)** : OMR directement sur Android, palette de correction rapide des notes et export `MusicXML` / `MIDI`.