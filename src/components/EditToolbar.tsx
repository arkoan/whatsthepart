import {
  AlertTriangle,
  Check,
  Link2,
  MousePointer2,
  Music2,
  Redo2,
  SlidersHorizontal,
  Trash2,
  Type,
  Undo2,
} from "lucide-react";
import type { EditTool } from "../services/measureEditing";
import { DURATION_CHOICES, formatBeats, isTripletEvent } from "../services/measureEditing";
import type { useScoreEditor } from "../hooks/useScoreEditor";
import { DurationIcon } from "./DurationIcon";

type Editor = ReturnType<typeof useScoreEditor>;

const TOOLS: { id: EditTool; label: string; title: string; icon: React.ReactNode }[] = [
  {
    id: "select",
    label: "Sélection",
    title: "Clic : sélectionner une note ou un silence",
    icon: <MousePointer2 size={13} />,
  },
  {
    id: "note",
    label: "Note",
    title: "Clic sur la portée : ajouter une note de la durée choisie à cet endroit (Alt+clic sur une note : ajouter au même accord)",
    icon: <Music2 size={13} />,
  },
  {
    id: "rest",
    label: "Silence",
    title: "Clic sur la portée : ajouter un silence de la durée choisie à cet endroit",
    icon: <DurationIcon noteType="quarter" rest size={14} />,
  },
  {
    id: "lyrics",
    label: "Paroles",
    title: "Clic sur une note : saisir sa syllabe (Entrée : valider · Tab : note suivante)",
    icon: <Type size={13} />,
  },
];

const DURATION_KEY_HINT: Record<string, string> = {
  whole: "7",
  half: "6",
  quarter: "5",
  eighth: "4",
  "16th": "3",
};

export function EditToolbar({ editor }: { editor: Editor }) {
  const { tool, duration, selectedEvent, measureFill } = editor;
  const hasNote = Boolean(selectedEvent && !selectedEvent.is_rest);
  const durations = DURATION_CHOICES.filter((d) => d.noteType !== "32nd");
  const fillState = measureFill
    ? measureFill.ticks === measureFill.expected
      ? "ok"
      : measureFill.ticks < measureFill.expected
        ? "short"
        : "long"
    : null;

  return (
    <div className="edit-toolbar" role="toolbar" aria-label="Outils d'édition">
      <div className="segmented-control compact" role="group" aria-label="Outil">
        {TOOLS.map((t) => (
          <button
            key={t.id}
            type="button"
            className={`seg-btn ${tool === t.id ? "active" : ""}`}
            onClick={() => editor.setTool(t.id)}
            title={t.title}
          >
            {t.icon} {t.label}
          </button>
        ))}
      </div>

      <div className="edit-group" role="group" aria-label="Durée">
        {durations.map((d) => (
          <button
            key={d.noteType}
            type="button"
            className={`edit-btn ${duration.noteType === d.noteType ? "active" : ""}`}
            onClick={() => editor.chooseDuration({ noteType: d.noteType })}
            title={`${d.label} (touche ${DURATION_KEY_HINT[d.noteType] ?? ""})`}
          >
            <DurationIcon
              noteType={d.noteType}
              rest={tool === "rest" || Boolean(selectedEvent?.is_rest)}
            />
          </button>
        ))}
        <button
          type="button"
          className={`edit-btn ${duration.dots > 0 ? "active" : ""}`}
          onClick={() => editor.chooseDuration({ dots: duration.dots > 0 ? 0 : 1 })}
          title="Note pointée (touche .)"
        >
          •
        </button>
        <button
          type="button"
          className={`edit-btn ${duration.triplet ? "active" : ""}`}
          onClick={() => editor.chooseDuration({ triplet: !duration.triplet })}
          title="Triolet"
        >
          3
        </button>
      </div>

      <div className="edit-group" role="group" aria-label="Altération">
        {[
          { alter: 0, glyph: "♮", title: "Bécarre" },
          { alter: 1, glyph: "♯", title: "Dièse" },
          { alter: -1, glyph: "♭", title: "Bémol" },
        ].map((a) => (
          <button
            key={a.alter}
            type="button"
            className={`edit-btn music ${hasNote && selectedEvent?.alter === a.alter ? "active" : ""}`}
            disabled={!hasNote}
            onClick={() => editor.setAccidental(a.alter)}
            title={`${a.title} sur la note sélectionnée`}
          >
            {a.glyph}
          </button>
        ))}
        <button
          type="button"
          className={`edit-btn ${hasNote && selectedEvent?.tie_start ? "active" : ""}`}
          disabled={!hasNote}
          onClick={editor.toggleTie}
          title="Lier à la note suivante de même hauteur"
        >
          <Link2 size={13} />
        </button>
      </div>

      <div className="edit-group" role="group" aria-label="Sélection">
        <button
          type="button"
          className="edit-btn"
          disabled={!selectedEvent}
          onClick={editor.toggleRestSelection}
          title={selectedEvent?.is_rest ? "Changer le silence en note" : "Changer la note en silence"}
        >
          <DurationIcon noteType="quarter" rest={!selectedEvent?.is_rest} size={16} />
        </button>
        <button
          type="button"
          className="edit-btn"
          disabled={!hasNote || Boolean(selectedEvent?.is_chord)}
          onClick={editor.openLyrics}
          title="Saisir la syllabe de la note sélectionnée (Entrée, ou double-clic sur la note)"
        >
          <Type size={13} />
        </button>
        <button
          type="button"
          className="edit-btn danger"
          disabled={!selectedEvent}
          onClick={editor.deleteSelection}
          title="Supprimer la sélection (Suppr)"
        >
          <Trash2 size={13} />
        </button>
      </div>

      <div className="edit-group" role="group" aria-label="Historique">
        <button
          type="button"
          className="edit-btn"
          disabled={!editor.canUndo}
          onClick={() => void editor.undo()}
          title="Annuler (⌘Z)"
        >
          <Undo2 size={13} />
        </button>
        <button
          type="button"
          className="edit-btn"
          disabled={!editor.canRedo}
          onClick={() => void editor.redo()}
          title="Rétablir (⇧⌘Z)"
        >
          <Redo2 size={13} />
        </button>
      </div>

      {measureFill && (
        <span
          className={`edit-measure-fill ${fillState}`}
          title={
            fillState === "ok"
              ? "La mesure est complète"
              : fillState === "short"
                ? "Il manque des temps dans cette mesure"
                : "Cette mesure contient trop de temps"
          }
        >
          Mes. {measureFill.measureNumber} · {measureFill.partLabel} :{" "}
          {formatBeats(measureFill.ticks, measureFill.timeBeatType)} /{" "}
          {formatBeats(measureFill.expected, measureFill.timeBeatType)} temps
          {selectedEvent && isTripletEvent(selectedEvent) ? " · triolet" : ""}
        </span>
      )}

      {editor.warning && (
        <span className="edit-warning" title={editor.warning}>
          <AlertTriangle size={13} /> {editor.warning}
        </span>
      )}

      <div className="edit-toolbar-end">
        <button
          type="button"
          className="btn-secondary-sm"
          onClick={editor.openDetailedEditor}
          title="Ouvrir la mesure sélectionnée dans l'éditeur détaillé : clef, armure, chiffrage, comparaison avec l'original et relecture"
        >
          <SlidersHorizontal size={12} /> Mesure détaillée…
        </button>
        <button
          type="button"
          className="btn-secondary-sm"
          onClick={() => editor.setEditMode(false)}
          title="Revenir en mode lecture (Échap)"
        >
          <Check size={12} /> Terminer
        </button>
      </div>
    </div>
  );
}
