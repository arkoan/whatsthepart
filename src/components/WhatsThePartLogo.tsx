import logoPng from "../assets/whatsthepart-logo.png";

interface WhatsThePartLogoProps {
  compact?: boolean;
}

/**
 * Logo « What's The Part ! » : monogramme W vert émeraude mêlé à une clef de sol et une clef de fa.
 */
export function WhatsThePartLogo({ compact = false }: WhatsThePartLogoProps) {
  const size = compact ? 26 : 32;
  return (
    <div
      className={`wtp-brand ${compact ? "compact" : ""}`}
      title="What's The Part !"
    >
      <img
        className="wtp-logo-mark"
        src={logoPng}
        alt="What's The Part!"
        width={size}
        height={size}
        draggable={false}
      />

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
