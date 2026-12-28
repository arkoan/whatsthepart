import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Lock, LockOpen, MoreVertical, Pencil, Trash2 } from "lucide-react";
import type { BookItem } from "../types/choral";

export interface BookItemListProps {
  items: BookItem[];
  activeScoreId: string | null;
  /** Glisser-déposer possible (pas pendant un filtrage). */
  reorderable: boolean;
  onSelect: (item: BookItem) => void;
  onMove: (fromIndex: number, toIndex: number) => void;
  onEdit: (item: BookItem) => void;
  onToggleLock: (item: BookItem) => void;
  onRemove: (item: BookItem) => void;
}

/** Distance (px) au-delà de laquelle un appui devient un glisser plutôt qu'un clic. */
const DRAG_THRESHOLD = 6;

interface DragState {
  from: number;
  startY: number;
  pointerId: number;
  dragging: boolean;
  to: number;
}

/** Position d'insertion (0…n) d'après la hauteur du pointeur sur les cartes. */
function insertionIndex(cards: Array<HTMLElement | null>, y: number): number {
  for (let i = 0; i < cards.length; i += 1) {
    const r = cards[i]?.getBoundingClientRect();
    if (r && y < r.top + r.height / 2) return i;
  }
  return cards.length;
}

export function BookItemList({
  items,
  activeScoreId,
  reorderable,
  onSelect,
  onMove,
  onEdit,
  onToggleLock,
  onRemove,
}: BookItemListProps) {
  const cardRefs = useRef<Array<HTMLElement | null>>([]);
  const dragRef = useRef<DragState | null>(null);
  const suppressClickRef = useRef(false);
  const [drag, setDrag] = useState<{ from: number; to: number } | null>(null);
  const [menu, setMenu] = useState<{ item: BookItem; x: number; y: number } | null>(null);

  const onPointerDown = (e: React.PointerEvent<HTMLElement>, index: number) => {
    if (!reorderable || e.button !== 0) return;
    dragRef.current = { from: index, startY: e.clientY, pointerId: e.pointerId, dragging: false, to: index };
  };

  const onPointerMove = (e: React.PointerEvent<HTMLElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    if (!d.dragging) {
      if (Math.abs(e.clientY - d.startY) < DRAG_THRESHOLD) return;
      d.dragging = true;
      e.currentTarget.setPointerCapture(e.pointerId);
    }
    d.to = insertionIndex(cardRefs.current.slice(0, items.length), e.clientY);
    setDrag({ from: d.from, to: d.to });
  };

  const endDrag = (e: React.PointerEvent<HTMLElement>, cancelled: boolean) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    dragRef.current = null;
    setDrag(null);
    if (!d.dragging) return;
    suppressClickRef.current = true;
    // Insérer « avant la carte i » : après retrait de la carte déplacée, l'index cible recule d'un cran.
    const target = d.to > d.from ? d.to - 1 : d.to;
    if (!cancelled && target !== d.from) onMove(d.from, target);
  };

  return (
    <>
      {items.map((item, idx) => {
        const isActive = item.score_id === activeScoreId;
        const dropClass =
          drag && drag.to !== drag.from && drag.to !== drag.from + 1
            ? drag.to === idx
              ? "drop-before"
              : drag.to === items.length && idx === items.length - 1
                ? "drop-after"
                : ""
            : "";
        return (
          <div
            key={item.score_id}
            ref={(el) => {
              cardRefs.current[idx] = el;
            }}
            className={[
              "book-item-card",
              isActive ? "active" : "",
              drag?.from === idx ? "dragging" : "",
              dropClass,
            ].join(" ")}
          >
            <button
              type="button"
              className={`book-item-main ${reorderable ? "reorderable" : ""}`}
              onPointerDown={(e) => onPointerDown(e, idx)}
              onPointerMove={onPointerMove}
              onPointerUp={(e) => endDrag(e, false)}
              onPointerCancel={(e) => endDrag(e, true)}
              onClick={() => {
                if (suppressClickRef.current) {
                  suppressClickRef.current = false;
                  return;
                }
                onSelect(item);
              }}
              title={reorderable ? "Cliquer pour ouvrir, glisser pour changer l'ordre" : undefined}
            >
              <div className="book-item-head">
                <span className="book-item-index">{idx + 1}.</span>
                <span className="book-item-title">{item.custom_label || item.score_id}</span>
                {item.locked && (
                  <Lock size={14} className="book-item-lock" aria-label="Verrouillé" />
                )}
              </div>
              {(item.override_bpm || item.override_transposition) && (
                <div className="book-item-meta">
                  {item.override_bpm ? <span className="meta-pill">♩={item.override_bpm}</span> : null}
                  {item.override_transposition ? (
                    <span className="meta-pill">
                      {item.override_transposition > 0
                        ? `+${item.override_transposition}`
                        : item.override_transposition}{" "}
                      dt
                    </span>
                  ) : null}
                </div>
              )}
              {item.note ? <p className="book-item-note">{item.note}</p> : null}
            </button>

            <div className="book-item-actions">
              <button
                type="button"
                className="book-item-menu-btn"
                onClick={(e) => {
                  const r = e.currentTarget.getBoundingClientRect();
                  setMenu(menu?.item.score_id === item.score_id ? null : { item, x: r.right, y: r.bottom });
                }}
                title="Actions du morceau"
                aria-label="Actions du morceau"
                aria-haspopup="menu"
                aria-expanded={menu?.item.score_id === item.score_id}
              >
                <MoreVertical size={18} />
              </button>
            </div>
          </div>
        );
      })}
      {menu && (
        <ItemMenu
          item={menu.item}
          x={menu.x}
          y={menu.y}
          onClose={() => setMenu(null)}
          onEdit={onEdit}
          onToggleLock={onToggleLock}
          onRemove={onRemove}
        />
      )}
    </>
  );
}

interface ItemMenuProps {
  item: BookItem;
  x: number;
  y: number;
  onClose: () => void;
  onEdit: (item: BookItem) => void;
  onToggleLock: (item: BookItem) => void;
  onRemove: (item: BookItem) => void;
}

/** Menu « ⋮ » d'un morceau, rendu hors du panneau défilant (position fixe). */
function ItemMenu({ item, x, y, onClose, onEdit, onToggleLock, onRemove }: ItemMenuProps) {
  const ref = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement;
      // Le bouton « ⋮ » gère lui-même l'ouverture et la fermeture.
      if (target.closest?.('[aria-haspopup="menu"]')) return;
      if (ref.current && !ref.current.contains(target)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    // Le menu suit sa carte : il se ferme si la liste défile ou la fenêtre change de taille.
    const onScroll = () => onClose();
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    window.addEventListener("resize", onScroll);
    document.addEventListener("scroll", onScroll, true);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", onScroll);
      document.removeEventListener("scroll", onScroll, true);
    };
  }, [onClose]);

  const pick = (action: (item: BookItem) => void) => () => {
    onClose();
    action(item);
  };

  return createPortal(
    <div
      ref={ref}
      className="book-item-menu"
      role="menu"
      style={{ position: "fixed", top: y + 4, left: Math.max(8, x - 230), zIndex: 9999 }}
    >
      <button type="button" role="menuitem" onClick={pick(onEdit)}>
        <Pencil size={16} />
        <span>Éditer les informations du morceau</span>
      </button>
      <button type="button" role="menuitem" onClick={pick(onToggleLock)}>
        {item.locked ? <LockOpen size={16} /> : <Lock size={16} />}
        <span>{item.locked ? "Déverrouiller" : "Verrouiller"}</span>
      </button>
      <button
        type="button"
        role="menuitem"
        className="danger"
        disabled={item.locked}
        title={item.locked ? "Déverrouillez le morceau pour le supprimer du Book" : undefined}
        onClick={pick(onRemove)}
      >
        <Trash2 size={16} />
        <span>Supprimer du Book</span>
      </button>
    </div>,
    document.body,
  );
}
