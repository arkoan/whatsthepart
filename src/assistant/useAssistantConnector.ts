import { useEffect, useRef } from "react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import { runAssistantTool, type AssistantHost } from "./tools";

/**
 * Exécute sur la partition ouverte les appels d'outils de Claude (connecteur Claude Desktop).
 * `host` est relu à chaque appel : les outils voient toujours la partition affichée.
 */
export function useAssistantConnector(adapter: PlatformAdapter, host: AssistantHost): void {
  const hostRef = useRef(host);
  hostRef.current = host;

  useEffect(() => {
    if (!adapter.capabilities.supportsAssistantConnector) return;
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void adapter
      .onAssistantToolCall((call) => {
        void runAssistantTool(hostRef.current, call.tool, call.arguments).then((result) =>
          adapter.assistantToolResult(call.id, result).catch(() => undefined),
        );
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, [adapter]);
}
