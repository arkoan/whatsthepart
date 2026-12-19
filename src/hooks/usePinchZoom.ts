import { useEffect, useRef, type RefObject } from "react";

export interface UsePinchZoomOptions {
  /** Valeur courante du zoom en pourcentage (ex. 100) */
  zoom: number;
  /** Callback de mise à jour du zoom (en pourcentage entier) */
  onZoomChange: (nextZoom: number) => void;
  min?: number;
  max?: number;
  /** Active ou désactive l'écoute du pincement */
  enabled?: boolean;
  /** Clé de montage pour réattacher les listeners quand le conteneur DOM change */
  mountKey?: string | number;
}

interface SafariGestureEvent extends UIEvent {
  scale: number;
  clientX: number;
  clientY: number;
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function touchDistance(t1: Touch, t2: Touch): number {
  const dx = t1.clientX - t2.clientX;
  const dy = t1.clientY - t2.clientY;
  return Math.hypot(dx, dy);
}

/**
 * Active le zoom par pincement (pinch-to-zoom) sur un conteneur scrollable :
 * - Trackpad macOS / Chromium / Firefox / Tauri WKWebView : `wheel` avec `ctrlKey === true`.
 * - WebKit / macOS WKWebView natif : `gesturestart` / `gesturechange` / `gestureend`.
 * - Écran tactile (tablette / mobile) : pincement à 2 doigts (`touchstart` / `touchmove`).
 *
 * Garde une valeur flottante interne pour ne pas perdre les micro-incréments du trackpad
 * et maintient le point sous le curseur à la même position lors du zoom.
 */
export function usePinchZoom(
  containerRef: RefObject<HTMLElement | null>,
  {
    zoom,
    onZoomChange,
    min = 50,
    max = 300,
    enabled = true,
    mountKey,
  }: UsePinchZoomOptions,
): void {
  const exactZoomRef = useRef<number>(zoom);
  const onZoomChangeRef = useRef(onZoomChange);
  onZoomChangeRef.current = onZoomChange;

  // Resynchronise la valeur flottante lorsque le zoom change via les boutons +/-/Reset.
  useEffect(() => {
    if (Math.abs(exactZoomRef.current - zoom) >= 0.75) {
      exactZoomRef.current = zoom;
    }
  }, [zoom]);

  useEffect(() => {
    if (!enabled) return;
    const el = containerRef.current;
    if (!el) return;

    let webkitGestureActive = false;
    let webkitGestureStartZoom = exactZoomRef.current;

    let touchPinchActive = false;
    let touchStartDist = 0;
    let touchStartZoom = exactZoomRef.current;

    const applyZoomAtPoint = (
      nextExactZoom: number,
      clientX: number,
      clientY: number,
    ) => {
      const clamped = clamp(nextExactZoom, min, max);
      const prevZoom = exactZoomRef.current;
      if (Math.abs(clamped - prevZoom) < 0.05) return;

      const rect = el.getBoundingClientRect();
      const relX = clientX - rect.left;
      const relY = clientY - rect.top;
      const ratio = clamped / prevZoom;
      const prevScrollLeft = el.scrollLeft;
      const prevScrollTop = el.scrollTop;

      exactZoomRef.current = clamped;
      const rounded = Math.round(clamped);
      onZoomChangeRef.current(rounded);

      // Recale le scroll autour du pointeur après la mise à jour du DOM.
      requestAnimationFrame(() => {
        el.scrollLeft = (prevScrollLeft + relX) * ratio - relX;
        el.scrollTop = (prevScrollTop + relY) * ratio - relY;
      });
    };

    const handleWheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
      if (webkitGestureActive) return;

      // Sur trackpad macOS, deltaY est généralement entre -15 et +15 par tick.
      const clampedDelta = clamp(event.deltaY, -40, 40);
      const factor = Math.exp(-clampedDelta * 0.01);
      applyZoomAtPoint(
        exactZoomRef.current * factor,
        event.clientX,
        event.clientY,
      );
    };

    const handleGestureStart = (raw: Event) => {
      const event = raw as SafariGestureEvent;
      event.preventDefault();
      webkitGestureActive = true;
      webkitGestureStartZoom = exactZoomRef.current;
    };

    const handleGestureChange = (raw: Event) => {
      const event = raw as SafariGestureEvent;
      event.preventDefault();
      if (!webkitGestureActive) {
        webkitGestureActive = true;
        webkitGestureStartZoom = exactZoomRef.current;
      }
      const next = webkitGestureStartZoom * event.scale;
      applyZoomAtPoint(next, event.clientX, event.clientY);
    };

    const handleGestureEnd = (raw: Event) => {
      raw.preventDefault();
      webkitGestureActive = false;
    };

    const handleTouchStart = (event: TouchEvent) => {
      if (event.touches.length === 2) {
        touchPinchActive = true;
        touchStartDist = touchDistance(event.touches[0], event.touches[1]);
        touchStartZoom = exactZoomRef.current;
      }
    };

    const handleTouchMove = (event: TouchEvent) => {
      if (!touchPinchActive || event.touches.length !== 2 || touchStartDist <= 0) {
        return;
      }
      event.preventDefault();
      const dist = touchDistance(event.touches[0], event.touches[1]);
      const midX = (event.touches[0].clientX + event.touches[1].clientX) * 0.5;
      const midY = (event.touches[0].clientY + event.touches[1].clientY) * 0.5;
      applyZoomAtPoint(touchStartZoom * (dist / touchStartDist), midX, midY);
    };

    const handleTouchEnd = (event: TouchEvent) => {
      if (event.touches.length < 2) {
        touchPinchActive = false;
      }
    };

    el.addEventListener("wheel", handleWheel, { passive: false });
    el.addEventListener("gesturestart", handleGestureStart, { passive: false });
    el.addEventListener("gesturechange", handleGestureChange, { passive: false });
    el.addEventListener("gestureend", handleGestureEnd, { passive: false });
    el.addEventListener("touchstart", handleTouchStart, { passive: true });
    el.addEventListener("touchmove", handleTouchMove, { passive: false });
    el.addEventListener("touchend", handleTouchEnd, { passive: true });
    el.addEventListener("touchcancel", handleTouchEnd, { passive: true });

    return () => {
      el.removeEventListener("wheel", handleWheel);
      el.removeEventListener("gesturestart", handleGestureStart);
      el.removeEventListener("gesturechange", handleGestureChange);
      el.removeEventListener("gestureend", handleGestureEnd);
      el.removeEventListener("touchstart", handleTouchStart);
      el.removeEventListener("touchmove", handleTouchMove);
      el.removeEventListener("touchend", handleTouchEnd);
      el.removeEventListener("touchcancel", handleTouchEnd);
    };
  }, [containerRef, min, max, enabled, mountKey]);
}
