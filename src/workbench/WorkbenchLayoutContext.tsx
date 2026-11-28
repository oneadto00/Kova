import React, { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import * as api from "../api/kova";

export type BottomPanelTab = "activity" | "terminal" | "problems" | "logs";
export type SplitOrientation = "none" | "horizontal" | "vertical";

/** Extensible tab union — M2 plugs preview & diff, M3 plugs services workbench views. */
export type WorkbenchTabKind =
  | "overview"
  | "toolbox-home"
  | "module"
  | "modules-manager"
  | "file-preview"
  | "file-diff"
  | "services";

export interface WorkbenchDiffConfig {
  mode: "git" | "files";
  relPath?: string;
  baseRev?: string;
  targetRev?: string;
  leftPath?: string;
  rightPath?: string;
}

export interface WorkbenchTab {
  id: string;
  kind: WorkbenchTabKind;
  title: string;
  icon?: string;
  moduleId?: string;
  /** Project-relative path or absolute file/artifact path */
  filePath?: string;
  /** M3 hook: jump & highlight a 1-based line number in read-only code preview */
  highlightLine?: number | null;
  /** M2 diff tab configuration (Git revisions or two local files) */
  diffConfig?: WorkbenchDiffConfig;
  closable?: boolean;
}

export interface PersistedWorkbenchLayout {
  primarySidebarWidth: number;
  primarySidebarOpen: boolean;
  secondarySidebarWidth: number;
  secondarySidebarOpen: boolean;
  bottomPanelHeight: number;
  bottomPanelOpen: boolean;
  bottomPanelMaximized: boolean;
  activeBottomTab: BottomPanelTab;
  splitOrientation: SplitOrientation;
  splitRatio: number;
}

export const DEFAULT_WORKBENCH_LAYOUT: PersistedWorkbenchLayout = {
  primarySidebarWidth: 250,
  primarySidebarOpen: true,
  secondarySidebarWidth: 300,
  secondarySidebarOpen: false,
  bottomPanelHeight: 240,
  bottomPanelOpen: false,
  bottomPanelMaximized: false,
  activeBottomTab: "activity",
  splitOrientation: "none",
  splitRatio: 0.5,
};

const LAYOUT_SETTING_KEY = "workbench_layout";

interface WorkbenchLayoutContextValue {
  layout: PersistedWorkbenchLayout;
  updateLayout: (patch: Partial<PersistedWorkbenchLayout>) => void;
  togglePrimarySidebar: () => void;
  toggleSecondarySidebar: () => void;
  toggleBottomPanel: (tab?: BottomPanelTab) => void;
  toggleBottomMaximized: () => void;
  tabs: WorkbenchTab[];
  activeTabId: string | null;
  secondaryTabId: string | null;
  resetTabs: (initialTabs: WorkbenchTab[], activeId: string | null) => void;
  openTab: (tab: WorkbenchTab, group?: "primary" | "secondary") => void;
  closeTab: (tabId: string) => void;
  setActiveTab: (tabId: string) => void;
  setSecondaryTab: (tabId: string | null) => void;
  openInSplit: (tab: WorkbenchTab, orientation?: "horizontal" | "vertical") => void;
  toggleSplit: (orientation?: "horizontal" | "vertical") => void;
  closeSplit: () => void;
}

const WorkbenchLayoutContext = createContext<WorkbenchLayoutContextValue | null>(null);

function sanitizePersisted(raw: unknown): PersistedWorkbenchLayout {
  if (!raw || typeof raw !== "object") return DEFAULT_WORKBENCH_LAYOUT;
  const obj = raw as Partial<PersistedWorkbenchLayout>;
  const clamp = (v: unknown, min: number, max: number, fb: number) =>
    typeof v === "number" && Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : fb;

  const validBottomTabs: BottomPanelTab[] = ["activity", "terminal", "problems", "logs"];
  const validOrientations: SplitOrientation[] = ["none", "horizontal", "vertical"];

  return {
    primarySidebarWidth: clamp(obj.primarySidebarWidth, 180, 460, DEFAULT_WORKBENCH_LAYOUT.primarySidebarWidth),
    primarySidebarOpen:
      typeof obj.primarySidebarOpen === "boolean"
        ? obj.primarySidebarOpen
        : DEFAULT_WORKBENCH_LAYOUT.primarySidebarOpen,
    secondarySidebarWidth: clamp(
      obj.secondarySidebarWidth,
      220,
      500,
      DEFAULT_WORKBENCH_LAYOUT.secondarySidebarWidth
    ),
    secondarySidebarOpen:
      typeof obj.secondarySidebarOpen === "boolean"
        ? obj.secondarySidebarOpen
        : DEFAULT_WORKBENCH_LAYOUT.secondarySidebarOpen,
    bottomPanelHeight: clamp(obj.bottomPanelHeight, 140, 720, DEFAULT_WORKBENCH_LAYOUT.bottomPanelHeight),
    bottomPanelOpen:
      typeof obj.bottomPanelOpen === "boolean"
        ? obj.bottomPanelOpen
        : DEFAULT_WORKBENCH_LAYOUT.bottomPanelOpen,
    bottomPanelMaximized:
      typeof obj.bottomPanelMaximized === "boolean"
        ? obj.bottomPanelMaximized
        : DEFAULT_WORKBENCH_LAYOUT.bottomPanelMaximized,
    activeBottomTab: validBottomTabs.includes(obj.activeBottomTab as BottomPanelTab)
      ? (obj.activeBottomTab as BottomPanelTab)
      : DEFAULT_WORKBENCH_LAYOUT.activeBottomTab,
    splitOrientation: validOrientations.includes(obj.splitOrientation as SplitOrientation)
      ? (obj.splitOrientation as SplitOrientation)
      : DEFAULT_WORKBENCH_LAYOUT.splitOrientation,
    splitRatio: clamp(obj.splitRatio, 0.2, 0.8, DEFAULT_WORKBENCH_LAYOUT.splitRatio),
  };
}

export const WorkbenchLayoutProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const [layout, setLayout] = useState<PersistedWorkbenchLayout>(DEFAULT_WORKBENCH_LAYOUT);
  const [hydrated, setHydrated] = useState(false);

  const [tabs, setTabs] = useState<WorkbenchTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);
  const [secondaryTabId, setSecondaryTabId] = useState<string | null>(null);

  const saveTimerRef = useRef<number | null>(null);

  // Restore persisted layout from kernel SQLite settings on mount
  useEffect(() => {
    let active = true;
    api
      .getSetting<PersistedWorkbenchLayout>(LAYOUT_SETTING_KEY)
      .then((saved) => {
        if (active && saved) {
          setLayout(sanitizePersisted(saved));
        }
      })
      .catch(() => {})
      .finally(() => {
        if (active) setHydrated(true);
      });
    return () => {
      active = false;
    };
  }, []);

  // Debounced 300ms persistence on layout change
  useEffect(() => {
    if (!hydrated) return;
    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      api.setSetting(LAYOUT_SETTING_KEY, layout).catch(() => {});
    }, 300);
    return () => {
      if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    };
  }, [layout, hydrated]);

  const updateLayout = useCallback((patch: Partial<PersistedWorkbenchLayout>) => {
    setLayout((prev) => ({ ...prev, ...patch }));
  }, []);

  const togglePrimarySidebar = useCallback(() => {
    setLayout((prev) => ({ ...prev, primarySidebarOpen: !prev.primarySidebarOpen }));
  }, []);

  const toggleSecondarySidebar = useCallback(() => {
    setLayout((prev) => ({ ...prev, secondarySidebarOpen: !prev.secondarySidebarOpen }));
  }, []);

  const toggleBottomPanel = useCallback((tab?: BottomPanelTab) => {
    setLayout((prev) => {
      if (tab && prev.bottomPanelOpen && prev.activeBottomTab !== tab) {
        return { ...prev, activeBottomTab: tab };
      }
      if (tab && !prev.bottomPanelOpen) {
        return { ...prev, bottomPanelOpen: true, activeBottomTab: tab };
      }
      return { ...prev, bottomPanelOpen: !prev.bottomPanelOpen, bottomPanelMaximized: false };
    });
  }, []);

  const toggleBottomMaximized = useCallback(() => {
    setLayout((prev) => ({
      ...prev,
      bottomPanelOpen: true,
      bottomPanelMaximized: !prev.bottomPanelMaximized,
    }));
  }, []);

  // VS Code standard keyboard shortcuts: Cmd/Ctrl+B, Cmd/Ctrl+Alt+B, Cmd/Ctrl+J
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (!mod) return;
      const key = e.key.toLowerCase();
      if (key === "b" && e.altKey) {
        e.preventDefault();
        toggleSecondarySidebar();
      } else if (key === "b" && !e.shiftKey && !e.altKey) {
        e.preventDefault();
        togglePrimarySidebar();
      } else if (key === "j" && !e.shiftKey && !e.altKey) {
        e.preventDefault();
        toggleBottomPanel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [togglePrimarySidebar, toggleSecondarySidebar, toggleBottomPanel]);

  const resetTabs = useCallback((initialTabs: WorkbenchTab[], activeId: string | null) => {
    setTabs(initialTabs);
    setActiveTabId(activeId);
    setSecondaryTabId(null);
  }, []);

  const openTab = useCallback((tab: WorkbenchTab, group: "primary" | "secondary" = "primary") => {
    setTabs((prev) => {
      if (prev.some((t) => t.id === tab.id)) {
        return prev.map((t) => (t.id === tab.id ? { ...t, ...tab } : t));
      }
      return [...prev, tab];
    });
    if (group === "secondary") {
      setSecondaryTabId(tab.id);
      setLayout((prev) =>
        prev.splitOrientation === "none" ? { ...prev, splitOrientation: "horizontal" } : prev
      );
    } else {
      setActiveTabId(tab.id);
    }
  }, []);

  const closeTab = useCallback((tabId: string) => {
    setTabs((prev) => {
      const idx = prev.findIndex((t) => t.id === tabId);
      if (idx < 0) return prev;
      const next = prev.filter((t) => t.id !== tabId);

      setActiveTabId((cur) => {
        if (cur !== tabId) return cur;
        if (next.length === 0) return null;
        return next[Math.min(idx, next.length - 1)].id;
      });

      setSecondaryTabId((cur) => {
        if (cur !== tabId) return cur;
        const fallback = next.find((t) => t.id !== activeTabId) ?? null;
        if (!fallback) {
          setLayout((l) => ({ ...l, splitOrientation: "none" }));
        }
        return fallback?.id ?? null;
      });

      return next;
    });
  }, [activeTabId]);

  const openInSplit = useCallback(
    (tab: WorkbenchTab, orientation: "horizontal" | "vertical" = "horizontal") => {
      setTabs((prev) => {
        if (prev.some((t) => t.id === tab.id)) return prev;
        return [...prev, tab];
      });
      setSecondaryTabId(tab.id);
      setLayout((prev) => ({ ...prev, splitOrientation: orientation }));
    },
    []
  );

  const toggleSplit = useCallback(
    (orientation: "horizontal" | "vertical" = "horizontal") => {
      setLayout((prev) => {
        if (prev.splitOrientation === orientation) {
          setSecondaryTabId(null);
          return { ...prev, splitOrientation: "none" };
        }
        if (!secondaryTabId) {
          const candidate = tabs.find((t) => t.id !== activeTabId) ?? tabs[0] ?? null;
          if (candidate) setSecondaryTabId(candidate.id);
        }
        return { ...prev, splitOrientation: orientation };
      });
    },
    [tabs, activeTabId, secondaryTabId]
  );

  const closeSplit = useCallback(() => {
    setSecondaryTabId(null);
    setLayout((prev) => ({ ...prev, splitOrientation: "none" }));
  }, []);

  return (
    <WorkbenchLayoutContext.Provider
      value={{
        layout,
        updateLayout,
        togglePrimarySidebar,
        toggleSecondarySidebar,
        toggleBottomPanel,
        toggleBottomMaximized,
        tabs,
        activeTabId,
        secondaryTabId,
        resetTabs,
        openTab,
        closeTab,
        setActiveTab: setActiveTabId,
        setSecondaryTab: setSecondaryTabId,
        openInSplit,
        toggleSplit,
        closeSplit,
      }}
    >
      {children}
    </WorkbenchLayoutContext.Provider>
  );
};

export function useWorkbenchLayout(): WorkbenchLayoutContextValue {
  const ctx = useContext(WorkbenchLayoutContext);
  if (!ctx) {
    throw new Error("useWorkbenchLayout must be used inside WorkbenchLayoutProvider");
  }
  return ctx;
}
