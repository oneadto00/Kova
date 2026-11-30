import { describe, expect, it } from "vitest";
import { en } from "./en";
import { zhCN, type TranslationKey } from "./zh-CN";
import { translate } from "./index";
import {
  DEFAULT_PREFERENCES,
  exportPreferencesJson,
  parseImportedPreferencesJson,
  resolveLocalePreference,
  sanitizePreferences,
} from "../state/preferences";

describe("Bilingual i18n dictionaries & DesktopPreferences", () => {
  it("keeps zh-CN and en dictionary keys 100% in sync with non-empty strings", () => {
    const zhKeys = Object.keys(zhCN).sort();
    const enKeys = Object.keys(en).sort();
    expect(enKeys).toEqual(zhKeys);

    for (const key of zhKeys as TranslationKey[]) {
      expect(zhCN[key].trim().length, `empty zh-CN key: ${key}`).toBeGreaterThan(0);
      expect(en[key].trim().length, `empty en key: ${key}`).toBeGreaterThan(0);
    }
  });

  it("defaults to Simplified Chinese and interpolates parameters in both languages", () => {
    expect(DEFAULT_PREFERENCES.locale).toBe("zh-CN");
    expect(resolveLocalePreference("zh-CN")).toBe("zh-CN");
    expect(resolveLocalePreference("en")).toBe("en");
    expect(translate("zh-CN", "topbar.servicesBadge", { running: 2, total: 3 })).toBe("2/3 服务");
    expect(translate("en", "topbar.servicesBadge", { running: 2, total: 3 })).toBe("2/3 svc");
  });

  it("round-trips exported preferences JSON and sanitizes out-of-range fields", () => {
    const custom = sanitizePreferences({
      ...DEFAULT_PREFERENCES,
      locale: "en",
      accent: "indigo",
      density: "compact",
      terminalFontSize: 99,
      terminalLineHeight: 0.2,
      dbDefaultPageSize: 500,
    });
    expect(custom.locale).toBe("en");
    expect(custom.accent).toBe("indigo");
    expect(custom.density).toBe("compact");
    expect(custom.terminalFontSize).toBe(20);
    expect(custom.terminalLineHeight).toBe(1.0);
    expect(custom.dbDefaultPageSize).toBe(500);

    const json = exportPreferencesJson(custom);
    const restored = parseImportedPreferencesJson(json);
    expect(restored).toEqual(custom);
  });
});
