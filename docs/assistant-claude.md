# Assistant Claude (connecteur Claude Desktop)

Claude Desktop, connecté au compte claude.ai de l'utilisateur, agit sur la partition ouverte dans
What's The Part! au moyen d'un connecteur MCP local. L'application ne voit jamais le compte Claude.

## Chemin d'un appel

```
Claude Desktop ──stdio JSON-RPC──► exécutable de l'application lancé avec --mcp
                                   (src-tauri/src/mcp_stdio.rs, aucune fenêtre)
   ──TCP 127.0.0.1 + jeton──► pont de l'application ouverte (src-tauri/src/assistant_bridge.rs)
   ──événement assistant-tool-call──► interface (src/assistant/tools.ts)
   ──éditeur de partition (affichage immédiat, enregistrement, ⌘Z)──► résultat MCP
```

- Définitions des outils : `src/assistant/tools.json`, unique source pour le mode `--mcp` (inclus à
  la compilation) et pour l'interface.
- Adresse du pont : `<données de l'application>/assistant-bridge.json` (`port`, `token`, `pid`,
  lisible par l'utilisateur seul), réécrite à chaque lancement.
- Les modifications passent par `useScoreEditor().runExternalEdit` : une entrée d'annulation par mesure.

## Outils

Définis dans `src/assistant/tools.json` (avec les annotations MCP `readOnlyHint` / `destructiveHint`),
exécutés par `src/assistant/tools.ts`. Les identifiants donnés à Claude sont des `book_id`, `score_id`
et `part_id`, jamais des chemins de fichier.

| Outil | Rôle |
|---|---|
| `list_books` | Books, Book actif |
| `get_book` | Morceaux dans l'ordre : pupitres, mesures, tempo, repères, note, verrou, nombre de mesures douteuses |
| `find_lyric_issues` | Mesures aux paroles douteuses de tout un Book (ou d'un morceau) |
| `search_lyrics` | Recherche d'un mot dans les paroles du Book (sans accents ni majuscules) |
| `get_score_overview` | Titre, pupitres, mesures aux paroles douteuses d'un morceau |
| `read_measures` | Notes, rythmes, liaisons et paroles (forme imprimée) d'au plus 16 mesures |
| `get_measure_image` | Image de l'original (portée + ligne de paroles), une par ligne de portée |
| `open_score` | Affiche un morceau (et une mesure) ; refusé si le Book actif a des modifications non enregistrées et qu'il faut changer de Book |
| `set_measure_lyrics` | Paroles du 1er couplet d'une mesure du morceau affiché, une entrée par note chantée ; refusé si le morceau est verrouillé |
| `list_lyric_changes` / `revert_lyric_change` | Journal des corrections de Claude et rétablissement |
| `update_score_info` | Titre, note de répétition et repères d'un morceau du Book |
| `rehearse` / `stop_playback` | Plage, boucle, tempo et lecture du morceau affiché |
| `set_voice_mix` | En avant, Solo, Égal, Muet pour un pupitre |
| `play_starting_chord` | Accord de départ |

Les outils de lecture marchent sur n'importe quel morceau via `score_id` : `src/assistant/scoreSources.ts`
lit le fichier sans l'ouvrir (`PlatformAdapter.readProject`) et le garde en mémoire tant que sa date de
modification ne change pas. Les écritures de paroles ne portent que sur le morceau affiché, pour passer
par l'éditeur (affichage, enregistrement, ⌘Z).

## Journal des corrections

Chaque `set_measure_lyrics` est noté (`src/assistant/journal.ts`, stockage local) avec les paroles
d'avant et d'après. Le bouton cerveau du panneau latéral ouvre `AssistantPanel` : accès à Claude
Desktop, liste des corrections du Book actif, « Afficher » et « Rétablir ». Un rétablissement est refusé
si les paroles de la mesure ont changé depuis la correction.

## Raccordement depuis l'application

Préférences › Assistant Claude › « Raccorder à Claude » (ou le bouton cerveau du panneau latéral) :
`src-tauri/src/claude_desktop.rs` inscrit dans `claude_desktop_config.json` (macOS :
`~/Library/Application Support/Claude/`, Windows : `%APPDATA%\Claude\`)

```json
{ "mcpServers": { "whatsthepart": { "command": "<exécutable de l'application>", "args": ["--mcp"] } } }
```

Claude Desktop est fermé puis rouvert s'il était ouvert (il ne relit ses réglages qu'au lancement).
Une copie des réglages d'origine est gardée une fois : `claude_desktop_config.avant-whatsthepart.json`.
En développement, l'exécutable inscrit est `src-tauri/target/debug/choral-reader`.

## Reste à faire

- Couplets 2 et suivants (`EditableMeasureEvent.lyric` ne porte que le 1er couplet).
- Correction des notes (`reanalyze_measure` + `set_measure_notes`), préparation de concert (durées, tessitures).
