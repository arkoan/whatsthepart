/**
 * Icône de métronome mécanique (corps pyramidal, balancier incliné et son curseur),
 * dessinée dans le style des icônes `lucide-react` (trait `currentColor`, grille 24 × 24).
 */
export function MetronomeIcon({ size = 16, strokeWidth = 2 }: { size?: number; strokeWidth?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={strokeWidth}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {/* Corps pyramidal et socle */}
      <path d="M7.6 21 10.2 3h3.6L16.4 21" />
      <path d="M5.5 21h13" />
      {/* Balancier incliné depuis le pivot, avec son curseur */}
      <path d="M12 16.5 17 4.5" />
      <path d="m13.9 10 2.8 1.2" />
      <circle cx="12" cy="16.5" r="0.35" fill="currentColor" />
    </svg>
  );
}
