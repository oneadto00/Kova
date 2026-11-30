import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  Blocks,
  Check,
  Copy,
  Database,
  Download,
  ExternalLink,
  Globe,
  KeyRound,
  Palette,
  Plus,
  RefreshCw,
  RotateCcw,
  SlidersHorizontal,
  TerminalSquare,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { isTauriRuntime, kovaApi, nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";
import {
  exportPreferencesJson,
  getXtermTheme,
  parseImportedPreferencesJson,
  type AccentPreset,
  type LocalePreference,
  type NullDisplayStyle,
  type SqlEnterMode,
  type StartupScopeBehavior,
  type TerminalCursorStyle,
  type TerminalLinkAction,
  type TerminalRendererPref,
  type TerminalThemePreset,
  type ThemePreference,
  type TimeDisplayFormat,
  type UiDensity,
  type WindowCloseBehavior,
} from "../state/preferences";
import { useKovaStore, type WorkspaceTab } from "../state/store";
import type { DetectedIdeInfo } from "../types/protocol";

type SettingsSection = "general" | "appearance" | "terminal" | "database" | "tools" | "modules";

const ACCENT_OPTIONS: Array<{ id: AccentPreset; swatch: string }> = [
  { id: "teal", swatch: "#2dd4bf" },
  { id: "blue", swatch: "#38bdf8" },
  { id: "indigo", swatch: "#818cf8" },
  { id: "amber", swatch: "#f59e0b" },
  { id: "emerald", swatch: "#34d399" },
];

const NERD_FONT_PRESETS = [
  "MesloLGS NF",
  "JetBrainsMono Nerd Font",
  "FiraCode Nerd Font",
  "Hack Nerd Font",
];

const FALLBACK_IDE_PRESETS: DetectedIdeInfo[] = [
  { id: "vscode", label: "VS Code", command: "code", installed: false },
  { id: "cursor", label: "Cursor", command: "cursor", installed: false },
  { id: "windsurf", label: "Windsurf", command: "windsurf", installed: false },
  { id: "zed", label: "Zed", command: "zed", installed: false },
  { id: "rustrover", label: "RustRover", command: "rustrover", installed: false },
  { id: "idea", label: "IntelliJ IDEA", command: "idea", installed: false },
  { id: "webstorm", label: "WebStorm", command: "webstorm", installed: false },
  { id: "pycharm", label: "PyCharm", command: "pycharm", installed: false },
  { id: "goland", label: "GoLand", command: "goland", installed: false },
  { id: "nvim", label: "Neovim", command: "nvim", installed: false },
];

export const ModulesSettingsModal: React.FC = () => {
  const {
    modulesModalOpen,
    setModulesModalOpen,
    modules,
    syncSnapshot,
    pushToast,
    preferences,
    updatePreferences,
    replacePreferences,
    resetPreferences,
    theme,
    daemonStatus,
    lastSeq,
  } = useKovaStore();
  const { t, moduleDesc } = useI18n();

  const [section, setSection] = useState<SettingsSection>("general");
  const [secretKeys, setSecretKeys] = useState<string[]>([]);
  const [newKey, setNewKey] = useState("");
  const [newVal, setNewVal] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [detectedIdes, setDetectedIdes] = useState<DetectedIdeInfo[]>(FALLBACK_IDE_PRESETS);
  const [scanningIdes, setScanningIdes] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [importDraft, setImportDraft] = useState("");
  const [copiedPrefs, setCopiedPrefs] = useState(false);

  const scanIdes = useCallback(async () => {
    if (!isTauriRuntime()) {
      setDetectedIdes(FALLBACK_IDE_PRESETS);
      return;
    }
    setScanningIdes(true);
    try {
      const res = await nativeBridge.detectInstalledIdes();
      if (res.length > 0) setDetectedIdes(res);
    } catch {
      setDetectedIdes(FALLBACK_IDE_PRESETS);
    } finally {
      setScanningIdes(false);
    }
  }, []);

  useEffect(() => {
    if (!modulesModalOpen) return;
    if (section === "modules") {
      void kovaApi
        .secretList()
        .then((res) => setSecretKeys(res.keys))
        .catch(() => {});
    } else if (section === "tools") {
      void scanIdes();
    }
  }, [modulesModalOpen, section, scanIdes]);

  // Esc closes settings modal
  useEffect(() => {
    if (!modulesModalOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setModulesModalOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [modulesModalOpen, setModulesModalOpen]);

  const previewXtermPalette = useMemo(
    () => getXtermTheme(preferences.terminalTheme, theme),
    [preferences.terminalTheme, theme],
  );

  const previewTerminalFontFamily = useMemo(() => {
    return [
      preferences.terminalFont.trim(),
      '"MesloLGS NF"',
      '"JetBrainsMono Nerd Font"',
      '"FiraCode Nerd Font"',
      '"SymbolsNerdFontMono"',
      "ui-monospace",
      "monospace",
    ]
      .filter(Boolean)
      .join(", ");
  }, [preferences.terminalFont]);

  const knownIdeCommands = useMemo(
    () => new Set(detectedIdes.map((item) => item.command)),
    [detectedIdes],
  );
  const ideSelectValue = !preferences.preferredIde
    ? ""
    : knownIdeCommands.has(preferences.preferredIde)
      ? preferences.preferredIde
      : "__custom__";

  if (!modulesModalOpen) return null;

  const toggleModule = async (id: string, currentlyEnabled: boolean) => {
    setBusyId(id);
    try {
      if (currentlyEnabled) {
        await kovaApi.moduleDisable(id);
      } else {
        await kovaApi.moduleEnable(id);
      }
      await syncSnapshot();
      pushToast(
        "ok",
        t("settings.modules.toggleOk", {
          action: t(currentlyEnabled ? "common.disable" : "common.enable"),
          id,
        }),
      );
    } catch (err) {
      pushToast(
        "err",
        t("settings.modules.toggleFail", { id }),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusyId(null);
    }
  };

  const handleAddSecret = async () => {
    if (!newKey.trim() || !newVal) return;
    try {
      await kovaApi.secretSet(newKey.trim(), newVal);
      setNewKey("");
      setNewVal("");
      const res = await kovaApi.secretList();
      setSecretKeys(res.keys);
      pushToast("ok", t("settings.vault.storedToast"));
    } catch (err) {
      pushToast(
        "err",
        t("settings.vault.storeFailed"),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handleDeleteSecret = async (key: string) => {
    try {
      await kovaApi.secretDelete(key);
      setSecretKeys((prev) => prev.filter((k) => k !== key));
      pushToast("warn", t("settings.vault.deletedToast", { key }));
    } catch (err) {
      pushToast(
        "err",
        t("settings.vault.deleteFailed"),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handleExportPrefs = () => {
    const raw = exportPreferencesJson(preferences);
    void navigator.clipboard?.writeText(raw).catch(() => {});
    setCopiedPrefs(true);
    setTimeout(() => setCopiedPrefs(false), 1500);
    pushToast("ok", t("settings.backup.exportedToast"));
  };

  const handleImportPrefs = () => {
    try {
      const parsed = parseImportedPreferencesJson(importDraft);
      replacePreferences(parsed);
      setImportDraft("");
      setImportOpen(false);
      pushToast("ok", t("settings.backup.importedToast"));
    } catch (err) {
      pushToast(
        "err",
        t("settings.backup.importFailed"),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handleResetPrefs = () => {
    resetPreferences();
    pushToast("info", t("settings.backup.resetToast"));
  };

  const navItems: Array<{ id: SettingsSection; label: string; icon: React.ReactNode }> = [
    { id: "general", label: t("settings.tabGeneral"), icon: <Globe size={14} /> },
    { id: "appearance", label: t("settings.tabAppearance"), icon: <Palette size={14} /> },
    { id: "terminal", label: t("settings.tabTerminal"), icon: <TerminalSquare size={14} /> },
    { id: "database", label: t("settings.tabDatabase"), icon: <Database size={14} /> },
    { id: "tools", label: t("settings.tabTools"), icon: <ExternalLink size={14} /> },
    { id: "modules", label: t("settings.tabModules"), icon: <Blocks size={14} /> },
  ];

  const accentLabel = (id: AccentPreset) => {
    switch (id) {
      case "teal":
        return t("settings.appearance.accentTeal");
      case "blue":
        return t("settings.appearance.accentBlue");
      case "indigo":
        return t("settings.appearance.accentIndigo");
      case "amber":
        return t("settings.appearance.accentAmber");
      case "emerald":
        return t("settings.appearance.accentEmerald");
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => setModulesModalOpen(false)}>
      <div
        className="settings-modal-card"
        role="dialog"
        aria-modal="true"
        aria-label={t("settings.title")}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <div className="panel-title">
            <SlidersHorizontal size={15} style={{ color: "var(--accent)" }} />
            <span>{t("settings.title")}</span>
            <span style={{ fontSize: 11.5, color: "var(--text-muted)", fontWeight: 400 }}>
              {t("settings.subtitle")}
            </span>
          </div>
          <div className="ir-toolbar-group">
            <span className="kbd">⌘,</span>
            <button
              type="button"
              className="btn btn-ghost btn-icon"
              onClick={() => setModulesModalOpen(false)}
              aria-label={t("common.close")}
            >
              <X size={15} />
            </button>
          </div>
        </div>

        <div className="settings-layout">
          <aside className="settings-sidebar">
            {navItems.map((item) => (
              <button
                key={item.id}
                type="button"
                className={`nav-item${section === item.id ? " active" : ""}`}
                onClick={() => setSection(item.id)}
              >
                <span className="nav-item-label">
                  {item.icon}
                  <span>{item.label}</span>
                </span>
                {item.id === "modules" && <span className="badge">{modules.length}</span>}
              </button>
            ))}
          </aside>

          <div className="settings-content">
            {/* 1. General */}
            {section === "general" && (
              <>
                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.general.languageTitle")}</span>
                      <span className="settings-row-desc">{t("settings.general.languageDesc")}</span>
                    </div>
                    <div className="seg-control">
                      {(
                        [
                          ["zh-CN", t("settings.general.langZh")],
                          ["en", t("settings.general.langEn")],
                          ["system", t("settings.general.langSystem")],
                        ] as Array<[LocalePreference, string]>
                      ).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          className={`seg-btn${preferences.locale === val ? " active" : ""}`}
                          onClick={() => updatePreferences({ locale: val })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.general.startupScopeTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.general.startupScopeDesc")}
                      </span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 170 }}
                      value={preferences.startupScope}
                      onChange={(e) =>
                        updatePreferences({ startupScope: e.target.value as StartupScopeBehavior })
                      }
                    >
                      <option value="restore">{t("settings.general.startupRestore")}</option>
                      <option value="global">{t("settings.general.startupGlobal")}</option>
                    </select>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.general.defaultTabTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.general.defaultTabDesc")}
                      </span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 170 }}
                      value={preferences.defaultTab}
                      onChange={(e) =>
                        updatePreferences({ defaultTab: e.target.value as WorkspaceTab })
                      }
                    >
                      <option value="cockpit">{t("nav.cockpit")}</option>
                      <option value="runtime">{t("nav.runtime")}</option>
                      <option value="database">{t("nav.database")}</option>
                      <option value="terminal">{t("nav.terminal")}</option>
                      <option value="git">{t("nav.git")}</option>
                    </select>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.general.windowCloseTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.general.windowCloseDesc")}
                      </span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 220 }}
                      value={preferences.windowCloseBehavior}
                      onChange={(e) =>
                        updatePreferences({
                          windowCloseBehavior: e.target.value as WindowCloseBehavior,
                        })
                      }
                    >
                      <option value="keepDaemon">{t("settings.general.closeKeepDaemon")}</option>
                      <option value="ask">{t("settings.general.closeAsk")}</option>
                    </select>
                  </div>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.general.skipQuitIdleTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.general.skipQuitIdleDesc")}
                      </span>
                    </div>
                    <input
                      type="checkbox"
                      checked={preferences.skipQuitConfirmWhenIdle}
                      onChange={(e) =>
                        updatePreferences({ skipQuitConfirmWhenIdle: e.target.checked })
                      }
                    />
                  </label>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.general.timeFormatTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.general.timeFormatDesc")}
                      </span>
                    </div>
                    <div className="seg-control">
                      {(
                        [
                          ["absolute", t("settings.general.timeAbsolute")],
                          ["relative", t("settings.general.timeRelative")],
                        ] as Array<[TimeDisplayFormat, string]>
                      ).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          className={`seg-btn${preferences.timeFormat === val ? " active" : ""}`}
                          onClick={() => updatePreferences({ timeFormat: val })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>
              </>
            )}

            {/* 2. Appearance */}
            {section === "appearance" && (
              <>
                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.appearance.themeTitle")}</span>
                      <span className="settings-row-desc">{t("settings.appearance.themeDesc")}</span>
                    </div>
                    <div className="seg-control">
                      {(
                        [
                          ["system", t("settings.appearance.themeSystem")],
                          ["dark", t("settings.appearance.themeDark")],
                          ["light", t("settings.appearance.themeLight")],
                        ] as Array<[ThemePreference, string]>
                      ).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          className={`seg-btn${preferences.theme === val ? " active" : ""}`}
                          onClick={() => updatePreferences({ theme: val })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="form-field" style={{ gap: 6 }}>
                    <span className="settings-row-title">{t("settings.appearance.accentTitle")}</span>
                    <span className="settings-row-desc">{t("settings.appearance.accentDesc")}</span>
                    <div className="accent-swatch-row">
                      {ACCENT_OPTIONS.map((opt) => (
                        <button
                          key={opt.id}
                          type="button"
                          className={`accent-swatch${preferences.accent === opt.id ? " active" : ""}`}
                          onClick={() => updatePreferences({ accent: opt.id })}
                        >
                          <span
                            className="accent-swatch-dot"
                            style={{ background: opt.swatch }}
                          />
                          <span>{accentLabel(opt.id)}</span>
                        </button>
                      ))}
                    </div>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.appearance.densityTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.appearance.densityDesc")}
                      </span>
                    </div>
                    <div className="seg-control">
                      {(
                        [
                          ["compact", t("settings.appearance.densityCompact")],
                          ["comfortable", t("settings.appearance.densityComfortable")],
                          ["spacious", t("settings.appearance.densitySpacious")],
                        ] as Array<[UiDensity, string]>
                      ).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          className={`seg-btn${preferences.density === val ? " active" : ""}`}
                          onClick={() => updatePreferences({ density: val })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.appearance.scaleTitle")}</span>
                      <span className="settings-row-desc">{t("settings.appearance.scaleDesc")}</span>
                    </div>
                    <div className="seg-control">
                      {([90, 100, 110] as const).map((scale) => (
                        <button
                          key={scale}
                          type="button"
                          className={`seg-btn${preferences.uiScale === scale ? " active" : ""}`}
                          onClick={() => updatePreferences({ uiScale: scale })}
                        >
                          {scale}%
                        </button>
                      ))}
                    </div>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="form-field">
                    <span className="settings-row-title">
                      {t("settings.appearance.monoFontTitle")}
                    </span>
                    <span className="settings-row-desc">
                      {t("settings.appearance.monoFontDesc")}
                    </span>
                    <input
                      type="text"
                      className="input mono"
                      placeholder={t("settings.appearance.monoFontPlaceholder")}
                      value={preferences.monoFont}
                      onChange={(e) => updatePreferences({ monoFont: e.target.value })}
                    />
                  </div>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.appearance.navCollapsedTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.appearance.navCollapsedDesc")}
                      </span>
                    </div>
                    <input
                      type="checkbox"
                      checked={preferences.navCollapsed}
                      onChange={(e) => updatePreferences({ navCollapsed: e.target.checked })}
                    />
                  </label>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.appearance.rememberDrawerTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.appearance.rememberDrawerDesc")}
                      </span>
                    </div>
                    <input
                      type="checkbox"
                      checked={preferences.rememberBottomDrawer}
                      onChange={(e) =>
                        updatePreferences({ rememberBottomDrawer: e.target.checked })
                      }
                    />
                  </label>
                </div>
              </>
            )}

            {/* 3. Terminal */}
            {section === "terminal" && (
              <>
                <div className="settings-group">
                  <div className="form-field" style={{ gap: 6 }}>
                    <span className="settings-row-title">{t("settings.terminal.fontTitle")}</span>
                    <span className="settings-row-desc">{t("settings.terminal.fontDesc")}</span>
                    <input
                      type="text"
                      className="input mono"
                      placeholder={t("settings.terminal.fontPlaceholder")}
                      value={preferences.terminalFont}
                      onChange={(e) => updatePreferences({ terminalFont: e.target.value })}
                    />
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 5 }}>
                      <button
                        type="button"
                        className={`btn btn-xs${!preferences.terminalFont ? " btn-primary" : ""}`}
                        onClick={() => updatePreferences({ terminalFont: "" })}
                      >
                        {t("common.default")}
                      </button>
                      {NERD_FONT_PRESETS.map((f) => (
                        <button
                          key={f}
                          type="button"
                          className={`btn btn-xs mono${
                            preferences.terminalFont === f ? " btn-primary" : ""
                          }`}
                          onClick={() => updatePreferences({ terminalFont: f })}
                        >
                          {f}
                        </button>
                      ))}
                    </div>
                  </div>

                  {/* Live Nerd Font & p10k glyph + palette preview */}
                  <div className="form-field" style={{ gap: 4 }}>
                    <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {t("settings.terminal.glyphPreviewLabel")}
                    </span>
                    <div
                      className="glyph-preview-box"
                      style={{
                        background: previewXtermPalette.background,
                        color: previewXtermPalette.foreground,
                        fontFamily: previewTerminalFontFamily,
                        fontSize: preferences.terminalFontSize,
                        lineHeight: preferences.terminalLineHeight,
                      }}
                    >
                      <span style={{ color: previewXtermPalette.cyan }}>~/workspace/Kova</span>{" "}
                      <span style={{ color: previewXtermPalette.green }}>{"\ue0a0"} main</span>{" "}
                      <span style={{ color: previewXtermPalette.yellow }}>{"\uf0e7"} kovad</span>{" "}
                      <span style={{ color: previewXtermPalette.magenta }}>❯</span>{" "}
                      <span>cargo test --workspace</span>
                      <span
                        style={{
                          display: "inline-block",
                          marginLeft: 4,
                          width: preferences.terminalCursorStyle === "bar" ? 2 : 7,
                          height: preferences.terminalCursorStyle === "underline" ? 2 : 12,
                          verticalAlign: "middle",
                          background: previewXtermPalette.cursor,
                        }}
                      />
                    </div>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.terminal.fontSizeTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.terminal.fontSizeDesc")}
                      </span>
                    </div>
                    <div className="ir-toolbar-group">
                      <label style={{ display: "inline-flex", alignItems: "center", gap: 5, fontSize: 11.5 }}>
                        {t("settings.terminal.fontSizeLabel")}
                        <input
                          type="number"
                          className="input input-sm mono"
                          style={{ width: 64 }}
                          min={11}
                          max={20}
                          value={preferences.terminalFontSize}
                          onChange={(e) =>
                            updatePreferences({ terminalFontSize: Number(e.target.value) || 13 })
                          }
                        />
                      </label>
                      <label style={{ display: "inline-flex", alignItems: "center", gap: 5, fontSize: 11.5 }}>
                        {t("settings.terminal.lineHeightLabel")}
                        <input
                          type="number"
                          className="input input-sm mono"
                          style={{ width: 64 }}
                          min={1.0}
                          max={1.6}
                          step={0.1}
                          value={preferences.terminalLineHeight}
                          onChange={(e) =>
                            updatePreferences({
                              terminalLineHeight: Number(e.target.value) || 1.2,
                            })
                          }
                        />
                      </label>
                    </div>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.terminal.themeTitle")}</span>
                      <span className="settings-row-desc">{t("settings.terminal.themeDesc")}</span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 175 }}
                      value={preferences.terminalTheme}
                      onChange={(e) =>
                        updatePreferences({
                          terminalTheme: e.target.value as TerminalThemePreset,
                        })
                      }
                    >
                      <option value="auto">{t("settings.terminal.themeAuto")}</option>
                      <option value="kova-dark">Kova Dark</option>
                      <option value="kova-light">Kova Light</option>
                      <option value="tokyo-night">Tokyo Night</option>
                      <option value="catppuccin">Catppuccin Mocha</option>
                      <option value="one-dark">One Dark</option>
                    </select>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.terminal.cursorTitle")}</span>
                    </div>
                    <div className="ir-toolbar-group">
                      <div className="seg-control">
                        {(
                          [
                            ["block", t("settings.terminal.cursorBlock")],
                            ["bar", t("settings.terminal.cursorBar")],
                            ["underline", t("settings.terminal.cursorUnderline")],
                          ] as Array<[TerminalCursorStyle, string]>
                        ).map(([val, label]) => (
                          <button
                            key={val}
                            type="button"
                            className={`seg-btn${
                              preferences.terminalCursorStyle === val ? " active" : ""
                            }`}
                            onClick={() => updatePreferences({ terminalCursorStyle: val })}
                          >
                            {label}
                          </button>
                        ))}
                      </div>
                      <label style={{ display: "inline-flex", alignItems: "center", gap: 4, fontSize: 11.5 }}>
                        <input
                          type="checkbox"
                          checked={preferences.terminalCursorBlink}
                          onChange={(e) =>
                            updatePreferences({ terminalCursorBlink: e.target.checked })
                          }
                        />
                        {t("settings.terminal.cursorBlink")}
                      </label>
                    </div>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.terminal.shellTitle")}</span>
                      <span className="settings-row-desc">{t("settings.terminal.shellDesc")}</span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 175 }}
                      value={preferences.terminalDefaultShell}
                      onChange={(e) =>
                        updatePreferences({ terminalDefaultShell: e.target.value })
                      }
                    >
                      <option value="">{t("settings.terminal.shellSystem")}</option>
                      <option value="/bin/zsh">/bin/zsh (OMZ / p10k)</option>
                      <option value="/bin/bash">/bin/bash</option>
                      <option value="/bin/sh">/bin/sh</option>
                    </select>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.terminal.rendererTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.terminal.rendererDesc")}
                      </span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 215 }}
                      value={preferences.terminalRenderer}
                      onChange={(e) =>
                        updatePreferences({
                          terminalRenderer: e.target.value as TerminalRendererPref,
                        })
                      }
                    >
                      <option value="auto">{t("settings.terminal.rendererAuto")}</option>
                      <option value="dom">{t("settings.terminal.rendererDom")}</option>
                    </select>
                  </div>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.terminal.rawPtyTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.terminal.rawPtyDesc")}
                      </span>
                    </div>
                    <input
                      type="checkbox"
                      checked={preferences.terminalDefaultRawPty}
                      onChange={(e) =>
                        updatePreferences({ terminalDefaultRawPty: e.target.checked })
                      }
                    />
                  </label>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.terminal.showBlocksTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.terminal.showBlocksDesc")}
                      </span>
                    </div>
                    <input
                      type="checkbox"
                      checked={preferences.terminalShowBlocksDefault}
                      onChange={(e) =>
                        updatePreferences({ terminalShowBlocksDefault: e.target.checked })
                      }
                    />
                  </label>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <span style={{ fontSize: 12 }}>{t("settings.terminal.copyOnSelect")}</span>
                    <input
                      type="checkbox"
                      checked={preferences.terminalCopyOnSelect}
                      onChange={(e) =>
                        updatePreferences({ terminalCopyOnSelect: e.target.checked })
                      }
                    />
                  </label>

                  <label className="settings-row" style={{ cursor: "pointer" }}>
                    <span style={{ fontSize: 12 }}>{t("settings.terminal.macOptionMeta")}</span>
                    <input
                      type="checkbox"
                      checked={preferences.terminalMacOptionIsMeta}
                      onChange={(e) =>
                        updatePreferences({ terminalMacOptionIsMeta: e.target.checked })
                      }
                    />
                  </label>
                </div>
              </>
            )}

            {/* 4. Database */}
            {section === "database" && (
              <>
                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.db.pageSizeTitle")}</span>
                      <span className="settings-row-desc">{t("settings.db.pageSizeDesc")}</span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 130 }}
                      value={preferences.dbDefaultPageSize}
                      onChange={(e) =>
                        updatePreferences({
                          dbDefaultPageSize: Number(e.target.value) as 50 | 100 | 200 | 500 | 1000,
                        })
                      }
                    >
                      {([50, 100, 200, 500, 1000] as const).map((n) => (
                        <option key={n} value={n}>
                          {t("settings.db.rowsOption", { n })}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.db.timeoutTitle")}</span>
                      <span className="settings-row-desc">{t("settings.db.timeoutDesc")}</span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 130 }}
                      value={preferences.dbQueryTimeoutSecs}
                      onChange={(e) =>
                        updatePreferences({
                          dbQueryTimeoutSecs: Number(e.target.value) as 15 | 30 | 60 | 120,
                        })
                      }
                    >
                      {([15, 30, 60, 120] as const).map((n) => (
                        <option key={n} value={n}>
                          {t("settings.db.seconds", { n })}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.db.unlockDurationTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.db.unlockDurationDesc")}
                      </span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 130 }}
                      value={preferences.dbUnlockDurationSecs}
                      onChange={(e) =>
                        updatePreferences({
                          dbUnlockDurationSecs: Number(e.target.value) as 180 | 300 | 600,
                        })
                      }
                    >
                      <option value={180}>{t("settings.db.minutes", { n: 3 })}</option>
                      <option value={300}>{t("settings.db.minutes", { n: 5 })}</option>
                      <option value={600}>{t("settings.db.minutes", { n: 10 })}</option>
                    </select>
                  </div>
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.db.enterModeTitle")}</span>
                      <span className="settings-row-desc">{t("settings.db.enterModeDesc")}</span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 215 }}
                      value={preferences.dbEnterExecMode}
                      onChange={(e) =>
                        updatePreferences({ dbEnterExecMode: e.target.value as SqlEnterMode })
                      }
                    >
                      <option value="selectionOrAll">{t("settings.db.enterSelectionOrAll")}</option>
                      <option value="currentStatement">{t("settings.db.enterCurrentStmt")}</option>
                    </select>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.db.nullStyleTitle")}</span>
                      <span className="settings-row-desc">{t("settings.db.nullStyleDesc")}</span>
                    </div>
                    <div className="seg-control">
                      {(
                        [
                          ["NULL", "NULL"],
                          ["null", "null"],
                          ["dash", "—"],
                        ] as Array<[NullDisplayStyle, string]>
                      ).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          className={`seg-btn mono${
                            preferences.dbNullDisplay === val ? " active" : ""
                          }`}
                          onClick={() => updatePreferences({ dbNullDisplay: val })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.db.cellPreviewTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.db.cellPreviewDesc")}
                      </span>
                    </div>
                    <select
                      className="select select-sm"
                      style={{ width: 130 }}
                      value={preferences.dbMaxCellPreviewChars}
                      onChange={(e) =>
                        updatePreferences({
                          dbMaxCellPreviewChars: Number(e.target.value) as 80 | 160 | 320,
                        })
                      }
                    >
                      {([80, 160, 320] as const).map((n) => (
                        <option key={n} value={n}>
                          {t("settings.db.charsOption", { n })}
                        </option>
                      ))}
                    </select>
                  </div>
                </div>
              </>
            )}

            {/* 5. External Tools */}
            {section === "tools" && (
              <>
                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.tools.ideTitle")}</span>
                      <span className="settings-row-desc">{t("settings.tools.ideDesc")}</span>
                    </div>
                    <button
                      type="button"
                      className="btn btn-xs"
                      disabled={scanningIdes}
                      onClick={() => void scanIdes()}
                    >
                      <RefreshCw size={11} />
                      {t("settings.tools.detectAgain")}
                    </button>
                  </div>

                  <select
                    className="select"
                    value={ideSelectValue}
                    onChange={(e) => {
                      const val = e.target.value;
                      if (val === "__custom__") {
                        updatePreferences({
                          preferredIde: preferences.preferredIde || "code",
                        });
                      } else {
                        updatePreferences({ preferredIde: val });
                      }
                    }}
                  >
                    <option value="">{t("settings.tools.ideAuto")}</option>
                    {detectedIdes.map((ide) => (
                      <option key={ide.id} value={ide.command}>
                        {ide.label} ({ide.command}) —{" "}
                        {ide.installed ? t("common.installed") : t("common.notFound")}
                      </option>
                    ))}
                    <option value="__custom__">{t("settings.tools.ideCustom")}</option>
                  </select>

                  <input
                    type="text"
                    className="input mono"
                    placeholder={t("settings.tools.ideCustomPlaceholder")}
                    value={preferences.preferredIde}
                    onChange={(e) => updatePreferences({ preferredIde: e.target.value })}
                  />
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">
                        {t("settings.tools.linkActionTitle")}
                      </span>
                      <span className="settings-row-desc">
                        {t("settings.tools.linkActionDesc")}
                      </span>
                    </div>
                  </div>
                  <select
                    className="select"
                    value={preferences.terminalLinkAction}
                    onChange={(e) =>
                      updatePreferences({
                        terminalLinkAction: e.target.value as TerminalLinkAction,
                      })
                    }
                  >
                    <option value="preview">{t("settings.tools.linkPreview")}</option>
                    <option value="ide">{t("settings.tools.linkIde")}</option>
                  </select>
                </div>
              </>
            )}

            {/* 6. Modules, Vault & Backup */}
            {section === "modules" && (
              <>
                <div className="settings-group">
                  <div className="settings-row-title">
                    {t("settings.modules.heading", { count: modules.length })}
                  </div>
                  {modules.length === 0 ? (
                    <div className="empty-state" style={{ padding: 14 }}>
                      {t("settings.modules.empty")}
                    </div>
                  ) : (
                    modules.map((m) => (
                      <div
                        key={m.manifest.id}
                        style={{
                          padding: 10,
                          borderRadius: 7,
                          background: "var(--bg-surface)",
                          border: "1px solid var(--border-subtle)",
                          display: "flex",
                          flexDirection: "column",
                          gap: 6,
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            justifyContent: "space-between",
                            alignItems: "center",
                          }}
                        >
                          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                            <strong className="mono">{m.manifest.id}</strong>
                            <span className="badge">v{m.manifest.version}</span>
                            <span className="badge badge-info">{m.manifest.runtime}</span>
                            {m.runningSidecar && (
                              <span className="badge badge-ok">
                                {t("settings.modules.sidecarLive")}
                              </span>
                            )}
                          </div>
                          <button
                            type="button"
                            className={`btn btn-xs ${m.enabled ? "" : "btn-primary"}`}
                            disabled={busyId === m.manifest.id}
                            onClick={() => void toggleModule(m.manifest.id, m.enabled)}
                          >
                            {m.enabled ? t("common.disable") : t("common.enable")}
                          </button>
                        </div>
                        <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                          {moduleDesc(m.manifest.id, m.manifest.description)}
                        </div>
                        <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                          {m.manifest.capabilities.map((cap) => (
                            <span key={cap} className="badge mono" style={{ fontSize: 10.5 }}>
                              {cap}
                            </span>
                          ))}
                        </div>
                      </div>
                    ))
                  )}
                </div>

                <div className="settings-group">
                  <div className="settings-row-title" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                    <KeyRound size={13} style={{ color: "var(--accent)" }} />
                    {t("settings.vault.heading")}
                  </div>
                  <div className="settings-row-desc">
                    {t("settings.vault.backendNote", {
                      backend: daemonStatus?.vaultBackend ?? "OS Keychain / Vault",
                    })}
                  </div>

                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      type="text"
                      className="input mono"
                      placeholder={t("settings.vault.keyPlaceholder")}
                      value={newKey}
                      onChange={(e) => setNewKey(e.target.value)}
                    />
                    <input
                      type="password"
                      className="input mono"
                      placeholder={t("settings.vault.valPlaceholder")}
                      value={newVal}
                      onChange={(e) => setNewVal(e.target.value)}
                    />
                    <button
                      type="button"
                      className="btn btn-primary"
                      disabled={!newKey.trim() || !newVal}
                      onClick={() => void handleAddSecret()}
                    >
                      <Plus size={13} />
                      {t("settings.vault.store")}
                    </button>
                  </div>

                  {secretKeys.length === 0 ? (
                    <div className="empty-state" style={{ padding: 12 }}>
                      {t("settings.vault.empty")}
                    </div>
                  ) : (
                    <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                      {secretKeys.map((k) => (
                        <div
                          key={k}
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            padding: "6px 10px",
                            borderRadius: 6,
                            background: "var(--bg-surface)",
                            border: "1px solid var(--border-subtle)",
                          }}
                        >
                          <span className="mono">
                            ${"{secret:"}
                            {k}
                            {"}"}
                          </span>
                          <button
                            type="button"
                            className="btn btn-xs btn-danger"
                            onClick={() => void handleDeleteSecret(k)}
                          >
                            <Trash2 size={11} />
                            {t("common.delete")}
                          </button>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                <div className="settings-group">
                  <div className="settings-row">
                    <div className="settings-row-info">
                      <span className="settings-row-title">{t("settings.backup.heading")}</span>
                      <span className="settings-row-desc">{t("settings.backup.desc")}</span>
                    </div>
                    <span className="badge mono">
                      {t("settings.backup.daemonInfo", {
                        version: daemonStatus?.version ?? "—",
                        pid: daemonStatus?.pid ?? "—",
                        seq: lastSeq,
                      })}
                    </span>
                  </div>

                  <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                    <button type="button" className="btn btn-xs" onClick={handleExportPrefs}>
                      {copiedPrefs ? <Check size={11} /> : <Copy size={11} />}
                      {t("settings.backup.exportBtn")}
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => setImportOpen((o) => !o)}
                    >
                      <Upload size={11} />
                      {t("settings.backup.importBtn")}
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs btn-danger"
                      onClick={handleResetPrefs}
                    >
                      <RotateCcw size={11} />
                      {t("settings.backup.resetBtn")}
                    </button>
                  </div>

                  {importOpen && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      <textarea
                        className="textarea mono"
                        rows={4}
                        placeholder={t("settings.backup.importPlaceholder")}
                        value={importDraft}
                        onChange={(e) => setImportDraft(e.target.value)}
                      />
                      <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => setImportOpen(false)}
                        >
                          {t("common.cancel")}
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          disabled={!importDraft.trim()}
                          onClick={handleImportPrefs}
                        >
                          <Download size={11} />
                          {t("settings.backup.applyImport")}
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              </>
            )}
          </div>
        </div>

        <div className="modal-footer">
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setModulesModalOpen(false)}
          >
            {t("common.done")}
          </button>
        </div>
      </div>
    </div>
  );
};
