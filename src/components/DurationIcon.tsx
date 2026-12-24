import { renderToStaticMarkup } from "react-dom/server";

/**
 * Figures de notes et de silences dessinées en SVG : les caractères musicaux Unicode
 * (ronde, blanche, pause, soupir…) manquent dans la plupart des polices d'interface.
 */
interface DurationIconProps {
  noteType: string;
  rest?: boolean;
  /** Hauteur en pixels (la largeur suit). */
  size?: number;
  /** Position quand l'icône est placée dans un dessin SVG. */
  x?: number;
  y?: number;
  className?: string;
  /** Point de durée dessiné à droite de la figure. */
  dotted?: boolean;
}

const STROKE = 1.5;

function flags(count: number) {
  const out = [];
  for (let i = 0; i < count; i += 1) {
    const y = 3 + i * 3.2;
    out.push(
      <path
        key={i}
        d={`M9.6 ${y} C 10.4 ${y + 2.6}, 13.6 ${y + 3}, 12.4 ${y + 6.4}`}
        fill="none"
        stroke="currentColor"
        strokeWidth={STROKE}
        strokeLinecap="round"
      />,
    );
  }
  return out;
}

function noteShape(noteType: string) {
  if (noteType === "whole") {
    return (
      <ellipse
        cx={8}
        cy={12}
        rx={4.4}
        ry={3}
        fill="none"
        stroke="currentColor"
        strokeWidth={STROKE + 0.3}
      />
    );
  }
  const hollow = noteType === "half";
  const flagCount =
    noteType === "eighth" ? 1 : noteType === "16th" ? 2 : noteType === "32nd" ? 3 : 0;
  return (
    <>
      <ellipse
        cx={6.6}
        cy={15.6}
        rx={3.4}
        ry={2.4}
        transform="rotate(-22 6.6 15.6)"
        fill={hollow ? "none" : "currentColor"}
        stroke="currentColor"
        strokeWidth={hollow ? STROKE : 0.6}
      />
      <line x1={9.6} y1={15} x2={9.6} y2={2.6} stroke="currentColor" strokeWidth={STROKE} />
      {flags(flagCount)}
    </>
  );
}

function restShape(noteType: string) {
  switch (noteType) {
    case "whole":
      // Pause : rectangle suspendu sous la ligne.
      return (
        <>
          <line x1={2} y1={8} x2={14} y2={8} stroke="currentColor" strokeWidth={1} />
          <rect x={4.5} y={8} width={7} height={3.4} fill="currentColor" />
        </>
      );
    case "half":
      // Demi-pause : rectangle posé sur la ligne.
      return (
        <>
          <line x1={2} y1={12} x2={14} y2={12} stroke="currentColor" strokeWidth={1} />
          <rect x={4.5} y={8.6} width={7} height={3.4} fill="currentColor" />
        </>
      );
    case "quarter":
      // Soupir.
      return (
        <path
          d="M6.4 2.5 L10 7 L7.2 10.4 L10.6 14.6 C 8 13.6, 6.6 15, 8.4 17.6"
          fill="none"
          stroke="currentColor"
          strokeWidth={STROKE + 0.2}
          strokeLinejoin="round"
          strokeLinecap="round"
        />
      );
    default: {
      // Demi-soupir (1 crochet), quart de soupir (2), huitième de soupir (3).
      const count = noteType === "eighth" ? 1 : noteType === "16th" ? 2 : 3;
      const parts = [];
      for (let i = 0; i < count; i += 1) {
        const y = 5 + i * 3.6;
        parts.push(
          <g key={i}>
            <circle cx={6.4 - i * 0.8} cy={y} r={1.6} fill="currentColor" />
            <path
              d={`M6.4 ${y + 1.2 - i * 0} Q 9 ${y + 1.6}, ${11.2 - i * 0.8} ${y - 1}`}
              fill="none"
              stroke="currentColor"
              strokeWidth={STROKE - 0.2}
              strokeLinecap="round"
            />
          </g>,
        );
      }
      return (
        <>
          {parts}
          <line
            x1={11.2}
            y1={4}
            x2={7.6}
            y2={18}
            stroke="currentColor"
            strokeWidth={STROKE}
            strokeLinecap="round"
          />
        </>
      );
    }
  }
}

export function DurationIcon({
  noteType,
  rest = false,
  size = 18,
  x,
  y,
  className,
  dotted = false,
}: DurationIconProps) {
  return (
    <svg
      x={x}
      y={y}
      width={(size * 16) / 20}
      height={size}
      viewBox="0 0 16 20"
      className={className}
      aria-hidden="true"
      focusable="false"
    >
      {rest ? restShape(noteType) : noteShape(noteType)}
      {dotted && <circle cx={14.4} cy={rest ? 10 : 15} r={1.3} fill="currentColor" />}
    </svg>
  );
}

const cursorCache = new Map<string, string>();

/**
 * Pointeur de souris à la figure de l'outil (croche, noire, soupir…), pour le mode édition.
 * Le point actif est la tête de note (ou le centre du silence) ; liseré blanc pour rester
 * visible sur les lignes de la portée.
 */
export function durationCursor(noteType: string, rest: boolean, dotted: boolean): string {
  const key = `${noteType}|${rest}|${dotted}`;
  const cached = cursorCache.get(key);
  if (cached) return cached;
  const h = 32;
  const w = (h * 16) / 20;
  const scale = h / 20;
  const icon = (color: string, halo: boolean) =>
    renderToStaticMarkup(
      <g
        style={{ color }}
        stroke={halo ? "#ffffff" : undefined}
        strokeWidth={halo ? 2.2 : undefined}
        strokeLinejoin="round"
      >
        <DurationIcon noteType={noteType} rest={rest} dotted={dotted} size={h} />
      </g>,
    );
  // Le liseré : la même figure, en blanc et plus épaisse, dessinée dessous.
  const halo = icon("#ffffff", true)
    .replace(/stroke="currentColor"/g, 'stroke="#ffffff"')
    .replace(/stroke-width="([\d.]+)"/g, (_m, v) => `stroke-width="${Number(v) + 2}"`);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">${halo}${icon("#059669", false)}</svg>`;
  const [hx, hy] = rest
    ? [8, 10]
    : noteType === "whole"
      ? [8, 12]
      : [6.6, 15.6];
  const value = `url("data:image/svg+xml;utf8,${encodeURIComponent(svg)}") ${Math.round(hx * scale)} ${Math.round(hy * scale)}, crosshair`;
  cursorCache.set(key, value);
  return value;
}
