import React, { useCallback, useEffect, useRef, useState } from "react";

export type SplitDirection = "horizontal" | "vertical";
export type SplitMode = "first-px" | "second-px" | "ratio";

interface SplitPaneProps {
  direction: SplitDirection;
  mode: SplitMode;
  /** In px for first-px / second-px modes, or 0..1 fraction for ratio mode. */
  size: number;
  defaultSize: number;
  minSize: number;
  maxSize: number;
  /** Optional fraction cap relative to container (e.g. 0.75 for bottom panel 75% vh). */
  maxFraction?: number;
  first: React.ReactNode;
  second: React.ReactNode;
  firstHidden?: boolean;
  secondHidden?: boolean;
  onSizeChange: (nextSize: number) => void;
  className?: string;
}

export const SplitPane: React.FC<SplitPaneProps> = ({
  direction,
  mode,
  size,
  defaultSize,
  minSize,
  maxSize,
  maxFraction,
  first,
  second,
  firstHidden = false,
  secondHidden = false,
  onSizeChange,
  className = "",
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState(false);

  const clampValue = useCallback(
    (raw: number, total: number): number => {
      if (mode === "ratio") {
        return Math.min(maxSize, Math.max(minSize, raw));
      }
      const dynamicMax =
        maxFraction && total > 0 ? Math.min(maxSize, Math.floor(total * maxFraction)) : maxSize;
      const effectiveMax = Math.max(minSize, dynamicMax);
      return Math.round(Math.min(effectiveMax, Math.max(minSize, raw)));
    },
    [mode, minSize, maxSize, maxFraction]
  );

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const container = containerRef.current;
    if (!container) return;

    e.preventDefault();
    const rect = container.getBoundingClientRect();
    const total = direction === "horizontal" ? rect.width : rect.height;
    const startPos = direction === "horizontal" ? e.clientX : e.clientY;
    const startSize = size;

    setDragging(true);
    document.documentElement.classList.add("is-resizing");
    document.documentElement.classList.add(
      direction === "horizontal" ? "is-resizing-col" : "is-resizing-row"
    );

    const onMove = (ev: PointerEvent) => {
      const currentPos = direction === "horizontal" ? ev.clientX : ev.clientY;
      const delta = currentPos - startPos;
      let next: number;
      if (mode === "first-px") {
        next = startSize + delta;
      } else if (mode === "second-px") {
        next = startSize - delta;
      } else {
        const fractionDelta = total > 0 ? delta / total : 0;
        next = startSize + fractionDelta;
      }
      onSizeChange(clampValue(next, total));
    };

    const onUp = () => {
      setDragging(false);
      document.documentElement.classList.remove("is-resizing", "is-resizing-col", "is-resizing-row");
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

  useEffect(() => {
    return () => {
      document.documentElement.classList.remove("is-resizing", "is-resizing-col", "is-resizing-row");
    };
  }, []);

  const showHandle = !firstHidden && !secondHidden;

  const firstStyle: React.CSSProperties =
    firstHidden
      ? { display: "none" }
      : secondHidden
        ? { flex: "1 1 0%", minWidth: 0, minHeight: 0 }
        : mode === "first-px"
          ? direction === "horizontal"
            ? { width: `${size}px`, flex: "0 0 auto", minWidth: 0, minHeight: 0 }
            : { height: `${size}px`, flex: "0 0 auto", minWidth: 0, minHeight: 0 }
          : mode === "ratio"
            ? { flex: `${size} 1 0%`, minWidth: 0, minHeight: 0 }
            : { flex: "1 1 0%", minWidth: 0, minHeight: 0 };

  const secondStyle: React.CSSProperties =
    secondHidden
      ? { display: "none" }
      : firstHidden
        ? { flex: "1 1 0%", minWidth: 0, minHeight: 0 }
        : mode === "second-px"
          ? direction === "horizontal"
            ? { width: `${size}px`, flex: "0 0 auto", minWidth: 0, minHeight: 0 }
            : { height: `${size}px`, flex: "0 0 auto", minWidth: 0, minHeight: 0 }
          : mode === "ratio"
            ? { flex: `${1 - size} 1 0%`, minWidth: 0, minHeight: 0 }
            : { flex: "1 1 0%", minWidth: 0, minHeight: 0 };

  return (
    <div
      ref={containerRef}
      className={`split-pane split-${direction} ${dragging ? "dragging" : ""} ${className}`}
    >
      <div className="split-pane-child" style={firstStyle}>
        {first}
      </div>

      {showHandle && (
        <div
          role="separator"
          aria-orientation={direction === "horizontal" ? "vertical" : "horizontal"}
          className={`split-handle split-handle-${direction} ${dragging ? "active" : ""}`}
          onPointerDown={handlePointerDown}
          onDoubleClick={() => onSizeChange(defaultSize)}
          title="拖拽调整尺寸，双击恢复默认"
        />
      )}

      <div className="split-pane-child" style={secondStyle}>
        {second}
      </div>
    </div>
  );
};
