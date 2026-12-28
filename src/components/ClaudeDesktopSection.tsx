import { useCallback, useEffect, useState } from "react";
import { Brain, ExternalLink, Link2, Unlink } from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { ClaudeDesktopStatus } from "../types/choral";

export interface ClaudeDesktopSectionProps {
  adapter: PlatformAdapter;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Préférences : raccordement à Claude Desktop, qui peut alors lire et corriger la partition ouverte. */
export function ClaudeDesktopSection({ adapter }: ClaudeDesktopSectionProps) {
  const [status, setStatus] = useState<ClaudeDesktopStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await adapter.claudeDesktopStatus());
    } catch (err) {
      setError(errorText(err));
    }
  }, [adapter]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const run = async (action: () => Promise<ClaudeDesktopStatus | void>) => {
    setBusy(true);
    setError(null);
    try {
      const next = await action();
      if (next) setStatus(next);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  if (!status) return null;

  let body: React.ReactNode;
  if (!status.supported) {
    body = (
      <span className="muted-hint">Claude Desktop n&apos;est pas disponible sur ce système.</span>
    );
  } else if (!status.claude_installed) {
    body = (
      <span className="muted-hint">
        Installez l&apos;application Claude Desktop (claude.ai/download) et connectez-vous à votre
        compte Claude, puis revenez ici.
      </span>
    );
  } else if (status.connected) {
    body = (
      <div className="prefs-bank-row">
        <span className="muted-hint">
          <strong className="claude-desktop-ok">Raccordé</strong> — dans Claude, demandez par exemple
          « vérifie les paroles des mesures 1 à 12 d&apos;après l&apos;original ». Gardez la
          partition ouverte ici.
        </span>
        <div className="claude-desktop-actions">
          <button
            type="button"
            className="primary-btn"
            disabled={busy}
            onClick={() => void run(() => adapter.claudeDesktopOpen())}
          >
            <ExternalLink size={13} />
            <span>Ouvrir Claude</span>
          </button>
          <button
            type="button"
            className="secondary-btn"
            disabled={busy}
            onClick={() => void run(() => adapter.claudeDesktopDisconnect())}
          >
            <Unlink size={13} />
            <span>Retirer</span>
          </button>
        </div>
      </div>
    );
  } else {
    body = (
      <div className="prefs-bank-row">
        <span className="muted-hint">
          {status.connected_elsewhere
            ? "Claude est raccordé à un autre exemplaire de What's The Part! : raccordez celui-ci. "
            : "Claude pourra lire la partition ouverte et en corriger les paroles. "}
          {status.claude_running ? "Claude va redémarrer." : null}
        </span>
        <button
          type="button"
          className="primary-btn"
          disabled={busy}
          onClick={() => void run(() => adapter.claudeDesktopConnect())}
        >
          <Link2 size={13} />
          <span>{busy ? "Raccordement…" : "Raccorder à Claude"}</span>
        </button>
      </div>
    );
  }

  return (
    <div className="prefs-section">
      <div className="prefs-label-row">
        <strong>
          <Brain size={13} className="claude-desktop-icon" /> Assistant Claude
        </strong>
        <span className="muted-hint">Avec votre compte Claude, dans Claude Desktop</span>
      </div>
      {body}
      {error && <div className="omr-warning-box error">{error}</div>}
    </div>
  );
}
