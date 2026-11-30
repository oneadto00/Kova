import type { WorkspaceTab } from "./store";

export type LocalePreference = "zh-CN" | "en" | "system";
export type ResolvedLocale = "zh-CN" | "en";
export type ThemePreference = "dark" | "light" | "system";
export type AccentPreset = "teal" | "blue" | "indigo" | "amber" | "emerald";
export type UiDensity = "compact" | "comfortable" | "spacious";
export type TimeDisplayFormat = "absolute" | "relative";
export type StartupScopeBehavior = "restore" | "global";
export type WindowCloseBehavior = "keepDaemon" | "ask";
export type TerminalThemePreset =
  | "auto"
  | "kova-dark"
  | "kova-light"
  | "tokyo-night"
  | "catppuccin"
  | "one-dark";
export type TerminalCursorStyle = "block" | "bar" | "underline";
export type TerminalRendererPref = "auto" | "dom";
export type TerminalLinkAction = "preview" | "ide";
export type SqlEnterMode = "selectionOrAll" | "currentStatement";
export type NullDisplayStyle = "NULL" | "null" | "dash";

export interface DesktopPreferences {
  // General
  locale: LocalePreference;
  startupScope: StartupScopeBehavior;
  defaultTab: WorkspaceTab;
  windowCloseBehavior: WindowCloseBehavior;
  skipQuitConfirmWhenIdle: boolean;
  timeFormat: TimeDisplayFormat;

  // Appearance
  theme: ThemePreference;
  accent: AccentPreset;
  density: UiDensity;
  uiScale: 90 | 100 | 110;
  monoFont: string;
  navCollapsed: boolean;
  rememberBottomDrawer: boolean;

  // Terminal (OMZ / Powerlevel10k)
  terminalFont: string;
  terminalFontSize: number;
  terminalLineHeight: number;
  terminalTheme: TerminalThemePreset;
  terminalCursorStyle: TerminalCursorStyle;
  terminalCursorBlink: boolean;
  terminalDefaultShell: string;
  terminalDefaultRawPty: boolean;
  terminalShowBlocksDefault: boolean;
  terminalRenderer: TerminalRendererPref;
  terminalCopyOnSelect: boolean;
  terminalMacOptionIsMeta: boolean;

  // Database
  dbDefaultPageSize: 50 | 100 | 200 | 500 | 1000;
  dbQueryTimeoutSecs: 15 | 30 | 60 | 120;
  dbUnlockDurationSecs: 180 | 300 | 600;
  dbEnterExecMode: SqlEnterMode;
  dbNullDisplay: NullDisplayStyle;
  dbMaxCellPreviewChars: 80 | 160 | 320;

  // External Tools
  preferredIde: string;
  terminalLinkAction: TerminalLinkAction;
}

export const PREFS_STORAGE_KEY = "kova.desktop.preferences.v1";
export const LAST_SCOPE_STORAGE_KEY = "kova.desktop.lastScope.v1";
export const LAST_DRAWER_STORAGE_KEY = "kova.desktop.drawerState.v1";

export const DEFAULT_PREFERENCES: DesktopPreferences = {
  // Default Simplified Chinese as requested
  locale: "zh-CN",
  startupScope: "restore",
  defaultTab: "cockpit",
  windowCloseBehavior: "keepDaemon",
  skipQuitConfirmWhenIdle: false,
  timeFormat: "absolute",

  theme: "dark",
  accent: "teal",
  density: "comfortable",
  uiScale: 100,
  monoFont: "",
  navCollapsed: false,
  rememberBottomDrawer: true,

  terminalFont: "",
  terminalFontSize: 13,
  terminalLineHeight: 1.2,
  terminalTheme: "auto",
  terminalCursorStyle: "block",
  terminalCursorBlink: true,
  terminalDefaultShell: "",
  terminalDefaultRawPty: false,
  terminalShowBlocksDefault: true,
  terminalRenderer: "auto",
  terminalCopyOnSelect: false,
  terminalMacOptionIsMeta: true,

  dbDefaultPageSize: 200,
  dbQueryTimeoutSecs: 30,
  dbUnlockDurationSecs: 300,
  dbEnterExecMode: "selectionOrAll",
  dbNullDisplay: "NULL",
  dbMaxCellPreviewChars: 160,

  preferredIde: "",
  terminalLinkAction: "preview",
};

const VALID_LOCALES = new Set<LocalePreference>(["zh-CN", "en", "system"]);
const VALID_THEMES = new Set<ThemePreference>(["dark", "light", "system"]);
const VALID_ACCENTS = new Set<AccentPreset>(["teal", "blue", "indigo", "amber", "emerald"]);
const VALID_DENSITIES = new Set<UiDensity>(["compact", "comfortable", "spacious"]);
const VALID_TABS = new Set<WorkspaceTab>(["cockpit", "runtime", "database", "terminal", "git"]);
const VALID_TIME_FORMATS = new Set<TimeDisplayFormat>(["absolute", "relative"]);
const VALID_STARTUP_SCOPE = new Set<StartupScopeBehavior>(["restore", "global"]);
const VALID_CLOSE_BEHAVIOR = new Set<WindowCloseBehavior>(["keepDaemon", "ask"]);
const VALID_TERM_THEMES = new Set<TerminalThemePreset>([
  "auto",
  "kova-dark",
  "kova-light",
  "tokyo-night",
  "catppuccin",
  "one-dark",
]);
const VALID_CURSOR_STYLES = new Set<TerminalCursorStyle>(["block", "bar", "underline"]);
const VALID_RENDERERS = new Set<TerminalRendererPref>(["auto", "dom"]);
const VALID_LINK_ACTIONS = new Set<TerminalLinkAction>(["preview", "ide"]);
const VALID_ENTER_MODES = new Set<SqlEnterMode>(["selectionOrAll", "currentStatement"]);
const VALID_NULL_STYLES = new Set<NullDisplayStyle>(["NULL", "null", "dash"]);

function clampNumber(val: unknown, min: number, max: number, fallback: number): number {
  if (typeof val !== "number" || !Number.isFinite(val)) return fallback;
  return Math.min(max, Math.max(min, val));
}

function pickOneOf<T extends string | number>(val: unknown, allowed: readonly T[], fallback: T): T {
  return (allowed as readonly unknown[]).includes(val) ? (val as T) : fallback;
}

export function sanitizePreferences(raw: unknown): DesktopPreferences {
  const obj = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  return {
    locale: VALID_LOCALES.has(obj.locale as LocalePreference)
      ? (obj.locale as LocalePreference)
      : DEFAULT_PREFERENCES.locale,
    startupScope: VALID_STARTUP_SCOPE.has(obj.startupScope as StartupScopeBehavior)
      ? (obj.startupScope as StartupScopeBehavior)
      : DEFAULT_PREFERENCES.startupScope,
    defaultTab: VALID_TABS.has(obj.defaultTab as WorkspaceTab)
      ? (obj.defaultTab as WorkspaceTab)
      : DEFAULT_PREFERENCES.defaultTab,
    windowCloseBehavior: VALID_CLOSE_BEHAVIOR.has(obj.windowCloseBehavior as WindowCloseBehavior)
      ? (obj.windowCloseBehavior as WindowCloseBehavior)
      : DEFAULT_PREFERENCES.windowCloseBehavior,
    skipQuitConfirmWhenIdle:
      typeof obj.skipQuitConfirmWhenIdle === "boolean"
        ? obj.skipQuitConfirmWhenIdle
        : DEFAULT_PREFERENCES.skipQuitConfirmWhenIdle,
    timeFormat: VALID_TIME_FORMATS.has(obj.timeFormat as TimeDisplayFormat)
      ? (obj.timeFormat as TimeDisplayFormat)
      : DEFAULT_PREFERENCES.timeFormat,

    theme: VALID_THEMES.has(obj.theme as ThemePreference)
      ? (obj.theme as ThemePreference)
      : DEFAULT_PREFERENCES.theme,
    accent: VALID_ACCENTS.has(obj.accent as AccentPreset)
      ? (obj.accent as AccentPreset)
      : DEFAULT_PREFERENCES.accent,
    density: VALID_DENSITIES.has(obj.density as UiDensity)
      ? (obj.density as UiDensity)
      : DEFAULT_PREFERENCES.density,
    uiScale: pickOneOf(obj.uiScale, [90, 100, 110] as const, DEFAULT_PREFERENCES.uiScale),
    monoFont: typeof obj.monoFont === "string" ? obj.monoFont : DEFAULT_PREFERENCES.monoFont,
    navCollapsed:
      typeof obj.navCollapsed === "boolean" ? obj.navCollapsed : DEFAULT_PREFERENCES.navCollapsed,
    rememberBottomDrawer:
      typeof obj.rememberBottomDrawer === "boolean"
        ? obj.rememberBottomDrawer
        : DEFAULT_PREFERENCES.rememberBottomDrawer,

    terminalFont:
      typeof obj.terminalFont === "string" ? obj.terminalFont : DEFAULT_PREFERENCES.terminalFont,
    terminalFontSize: Math.round(
      clampNumber(obj.terminalFontSize, 11, 20, DEFAULT_PREFERENCES.terminalFontSize),
    ),
    terminalLineHeight:
      Math.round(
        clampNumber(obj.terminalLineHeight, 1.0, 1.6, DEFAULT_PREFERENCES.terminalLineHeight) * 10,
      ) / 10,
    terminalTheme: VALID_TERM_THEMES.has(obj.terminalTheme as TerminalThemePreset)
      ? (obj.terminalTheme as TerminalThemePreset)
      : DEFAULT_PREFERENCES.terminalTheme,
    terminalCursorStyle: VALID_CURSOR_STYLES.has(obj.terminalCursorStyle as TerminalCursorStyle)
      ? (obj.terminalCursorStyle as TerminalCursorStyle)
      : DEFAULT_PREFERENCES.terminalCursorStyle,
    terminalCursorBlink:
      typeof obj.terminalCursorBlink === "boolean"
        ? obj.terminalCursorBlink
        : DEFAULT_PREFERENCES.terminalCursorBlink,
    terminalDefaultShell:
      typeof obj.terminalDefaultShell === "string"
        ? obj.terminalDefaultShell
        : DEFAULT_PREFERENCES.terminalDefaultShell,
    terminalDefaultRawPty:
      typeof obj.terminalDefaultRawPty === "boolean"
        ? obj.terminalDefaultRawPty
        : DEFAULT_PREFERENCES.terminalDefaultRawPty,
    terminalShowBlocksDefault:
      typeof obj.terminalShowBlocksDefault === "boolean"
        ? obj.terminalShowBlocksDefault
        : DEFAULT_PREFERENCES.terminalShowBlocksDefault,
    terminalRenderer: VALID_RENDERERS.has(obj.terminalRenderer as TerminalRendererPref)
      ? (obj.terminalRenderer as TerminalRendererPref)
      : DEFAULT_PREFERENCES.terminalRenderer,
    terminalCopyOnSelect:
      typeof obj.terminalCopyOnSelect === "boolean"
        ? obj.terminalCopyOnSelect
        : DEFAULT_PREFERENCES.terminalCopyOnSelect,
    terminalMacOptionIsMeta:
      typeof obj.terminalMacOptionIsMeta === "boolean"
        ? obj.terminalMacOptionIsMeta
        : DEFAULT_PREFERENCES.terminalMacOptionIsMeta,

    dbDefaultPageSize: pickOneOf(
      obj.dbDefaultPageSize,
      [50, 100, 200, 500, 1000] as const,
      DEFAULT_PREFERENCES.dbDefaultPageSize,
    ),
    dbQueryTimeoutSecs: pickOneOf(
      obj.dbQueryTimeoutSecs,
      [15, 30, 60, 120] as const,
      DEFAULT_PREFERENCES.dbQueryTimeoutSecs,
    ),
    dbUnlockDurationSecs: pickOneOf(
      obj.dbUnlockDurationSecs,
      [180, 300, 600] as const,
      DEFAULT_PREFERENCES.dbUnlockDurationSecs,
    ),
    dbEnterExecMode: VALID_ENTER_MODES.has(obj.dbEnterExecMode as SqlEnterMode)
      ? (obj.dbEnterExecMode as SqlEnterMode)
      : DEFAULT_PREFERENCES.dbEnterExecMode,
    dbNullDisplay: VALID_NULL_STYLES.has(obj.dbNullDisplay as NullDisplayStyle)
      ? (obj.dbNullDisplay as NullDisplayStyle)
      : DEFAULT_PREFERENCES.dbNullDisplay,
    dbMaxCellPreviewChars: pickOneOf(
      obj.dbMaxCellPreviewChars,
      [80, 160, 320] as const,
      DEFAULT_PREFERENCES.dbMaxCellPreviewChars,
    ),

    preferredIde:
      typeof obj.preferredIde === "string" ? obj.preferredIde : DEFAULT_PREFERENCES.preferredIde,
    terminalLinkAction: VALID_LINK_ACTIONS.has(obj.terminalLinkAction as TerminalLinkAction)
      ? (obj.terminalLinkAction as TerminalLinkAction)
      : DEFAULT_PREFERENCES.terminalLinkAction,
  };
}

export function loadStoredPreferences(): DesktopPreferences {
  try {
    const raw = localStorage.getItem(PREFS_STORAGE_KEY);
    if (raw) {
      return sanitizePreferences(JSON.parse(raw));
    }
    // Migrate legacy v2-alpha individual keys cleanly when upgrading
    const legacyTheme = localStorage.getItem("kova.theme");
    const legacyIde = localStorage.getItem("kova.preferredIde");
    const legacyFont = localStorage.getItem("kova.terminalFont");
    return sanitizePreferences({
      ...DEFAULT_PREFERENCES,
      ...(legacyTheme === "light" || legacyTheme === "dark" ? { theme: legacyTheme } : {}),
      ...(legacyIde ? { preferredIde: legacyIde } : {}),
      ...(legacyFont ? { terminalFont: legacyFont } : {}),
    });
  } catch {
    return { ...DEFAULT_PREFERENCES };
  }
}

export function saveStoredPreferences(prefs: DesktopPreferences): void {
  try {
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // ignore storage quota errors
  }
}

export function resolveLocalePreference(pref: LocalePreference): ResolvedLocale {
  if (pref === "zh-CN" || pref === "en") return pref;
  if (typeof navigator !== "undefined" && navigator.language) {
    return navigator.language.toLowerCase().startsWith("en") ? "en" : "zh-CN";
  }
  return "zh-CN";
}

export function resolveThemePreference(pref: ThemePreference): "dark" | "light" {
  if (pref === "dark" || pref === "light") return pref;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return "dark";
}

export interface XtermColorTheme {
  background: string;
  foreground: string;
  cursor: string;
  selectionBackground: string;
  black: string;
  red: string;
  green: string;
  yellow: string;
  blue: string;
  magenta: string;
  cyan: string;
  white: string;
}

export function getXtermTheme(
  preset: TerminalThemePreset,
  resolvedAppTheme: "dark" | "light",
): XtermColorTheme {
  const effective =
    preset === "auto" ? (resolvedAppTheme === "light" ? "kova-light" : "kova-dark") : preset;
  switch (effective) {
    case "kova-light":
      return {
        background: "#f8fafc",
        foreground: "#0f172a",
        cursor: "#0d9488",
        selectionBackground: "rgba(13, 148, 136, 0.25)",
        black: "#0f172a",
        red: "#dc2626",
        green: "#059669",
        yellow: "#d97706",
        blue: "#2563eb",
        magenta: "#7c3aed",
        cyan: "#0891b2",
        white: "#f1f5f9",
      };
    case "tokyo-night":
      return {
        background: "#1a1b26",
        foreground: "#c0caf5",
        cursor: "#7aa2f7",
        selectionBackground: "rgba(122, 162, 247, 0.26)",
        black: "#15161e",
        red: "#f7768e",
        green: "#9ece6a",
        yellow: "#e0af68",
        blue: "#7aa2f7",
        magenta: "#bb9af7",
        cyan: "#7dcfff",
        white: "#a9b1d6",
      };
    case "catppuccin":
      return {
        background: "#1e1e2e",
        foreground: "#cdd6f4",
        cursor: "#f5e0dc",
        selectionBackground: "rgba(137, 180, 250, 0.25)",
        black: "#45475a",
        red: "#f38ba8",
        green: "#a6e3a1",
        yellow: "#f9e2af",
        blue: "#89b4fa",
        magenta: "#f5c2e7",
        cyan: "#94e2d5",
        white: "#bac2de",
      };
    case "one-dark":
      return {
        background: "#1e2127",
        foreground: "#abb2bf",
        cursor: "#528bff",
        selectionBackground: "rgba(82, 139, 255, 0.25)",
        black: "#282c34",
        red: "#e06c75",
        green: "#98c379",
        yellow: "#e5c07b",
        blue: "#61afef",
        magenta: "#c678dd",
        cyan: "#56b6c2",
        white: "#dcdfe4",
      };
    case "kova-dark":
    default:
      return {
        background: "#0a0e14",
        foreground: "#e6edf3",
        cursor: "#2dd4bf",
        selectionBackground: "rgba(45, 212, 191, 0.24)",
        black: "#131922",
        red: "#f87171",
        green: "#34d399",
        yellow: "#fbbf24",
        blue: "#60a5fa",
        magenta: "#c084fc",
        cyan: "#2dd4bf",
        white: "#e6edf3",
      };
  }
}

export function exportPreferencesJson(prefs: DesktopPreferences): string {
  return JSON.stringify({ kovaDesktopPreferencesVersion: 1, preferences: prefs }, null, 2);
}

export function parseImportedPreferencesJson(raw: string): DesktopPreferences {
  const parsed = JSON.parse(raw) as unknown;
  if (
    parsed &&
    typeof parsed === "object" &&
    "preferences" in parsed &&
    parsed.preferences &&
    typeof parsed.preferences === "object"
  ) {
    return sanitizePreferences((parsed as { preferences: unknown }).preferences);
  }
  if (parsed && typeof parsed === "object") {
    return sanitizePreferences(parsed);
  }
  throw new Error("Invalid preferences JSON format");
}
