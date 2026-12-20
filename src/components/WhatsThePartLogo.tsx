interface WhatsThePartLogoProps {
  compact?: boolean;
}

/**
 * Logo plat moderne « What's The Part ! » inspiré de l'univers pop a cappella
 * de la chorale « What the Pop ! » de Séné (bulle vocale pop + double croche verte).
 */
export function WhatsThePartLogo({ compact = false }: WhatsThePartLogoProps) {
  return (
    <div className={`wtp-brand ${compact ? "compact" : ""}`} title="What's The Part !">
      <svg
        className="wtp-logo-mark"
        viewBox="0 0 40 40"
        width={compact ? 24 : 28}
        height={compact ? 24 : 28}
        aria-hidden="true"
      >
        {/* Bulle pop a cappella (coin inférieur gauche en pointe) */}
        <path
          d="M9 5h22a6 6 0 0 1 6 6v16a6 6 0 0 1-6 6H15l-7 4v-4.2A6 6 0 0 1 3 27V11a6 6 0 0 1 6-6Z"
          fill="#10b981"
        />
        {/* Ondes vocales légères en arrière-plan */}
        <path
          d="M8 14h24M8 20h24M8 26h24"
          stroke="#ffffff"
          strokeOpacity="0.18"
          strokeWidth="1.2"
          strokeLinecap="round"
        />
        {/* Double croche pop stylisée (2 pupitres en harmonie) */}
        <path
          d="M17.5 24.5V13.8l10.5-2.6v10.2"
          fill="none"
          stroke="#ffffff"
          strokeWidth="2.4"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path
          d="M17.5 16.4l10.5-2.6"
          fill="none"
          stroke="#a7f3d0"
          strokeWidth="2"
          strokeLinecap="round"
        />
        <ellipse
          cx="14.6"
          cy="24.8"
          rx="3.3"
          ry="2.5"
          transform="rotate(-18 14.6 24.8)"
          fill="#ffffff"
        />
        <ellipse
          cx="25.1"
          cy="21.8"
          rx="3.3"
          ry="2.5"
          transform="rotate(-18 25.1 21.8)"
          fill="#a7f3d0"
        />
      </svg>

      {!compact && (
        <div className="wtp-wordmark">
          <span className="wtp-title">
            What&apos;s The <strong>Part!</strong>
          </span>
        </div>
      )}
    </div>
  );
}
