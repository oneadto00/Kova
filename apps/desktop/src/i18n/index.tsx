import React, { createContext, useContext, useMemo } from "react";
import type { ClientKind, EnvTier, RiskLevel } from "../types/protocol";
import type { ResolvedLocale, TimeDisplayFormat } from "../state/preferences";
import { en } from "./en";
import { zhCN, type TranslationKey } from "./zh-CN";

export type { TranslationKey };

export type TranslateParams = Record<string, string | number>;

const DICTS: Record<ResolvedLocale, Record<TranslationKey, string>> = {
  "zh-CN": zhCN,
  en,
};

export function translate(
  locale: ResolvedLocale,
  key: TranslationKey,
  params?: TranslateParams,
): string {
  const dict = DICTS[locale] ?? zhCN;
  let text: string = dict[key] ?? zhCN[key] ?? key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.replaceAll(`{${k}}`, String(v));
    }
  }
  return text;
}

export function formatEnvTierLabel(tier: EnvTier, locale: ResolvedLocale): string {
  switch (tier) {
    case "local":
      return translate(locale, "env.local");
    case "dev":
      return translate(locale, "env.dev");
    case "staging":
      return translate(locale, "env.staging");
    case "prod":
      return translate(locale, "env.prod");
  }
}

export function formatEnvBannerTag(tier: EnvTier, locale: ResolvedLocale): string {
  if (locale === "zh-CN") {
    if (tier === "prod") return "生产 (Prod)";
    if (tier === "staging") return "预发 (Staging)";
  }
  return tier.toUpperCase();
}

export function formatRiskLabel(risk: RiskLevel, locale: ResolvedLocale): string {
  switch (risk) {
    case "read":
      return translate(locale, "risk.read");
    case "mutate":
      return translate(locale, "risk.mutate");
    case "destructive":
      return translate(locale, "risk.destructive");
  }
}

export function formatClientKindLabel(kind: ClientKind, locale: ResolvedLocale): string {
  switch (kind) {
    case "desktopTrusted":
      return translate(locale, "client.desktopTrusted");
    case "cliInteractive":
      return translate(locale, "client.cliInteractive");
    case "mcpAgent":
      return translate(locale, "client.mcpAgent");
  }
}

export function formatModuleDescription(
  moduleId: string,
  fallbackDesc: string,
  locale: ResolvedLocale,
): string {
  const key = `module.desc.${moduleId}` as TranslationKey;
  if (key in zhCN) {
    return translate(locale, key);
  }
  return fallbackDesc;
}

export function formatTimestamp(
  timestampMs: number,
  mode: TimeDisplayFormat,
  locale: ResolvedLocale,
): string {
  if (mode === "relative") {
    const diffSecs = Math.max(0, Math.floor((Date.now() - timestampMs) / 1000));
    if (diffSecs < 10) return translate(locale, "time.justNow");
    if (diffSecs < 60) return translate(locale, "time.secondsAgo", { n: diffSecs });
    const mins = Math.floor(diffSecs / 60);
    if (mins < 60) return translate(locale, "time.minutesAgo", { n: mins });
    const hours = Math.floor(mins / 60);
    if (hours < 24) return translate(locale, "time.hoursAgo", { n: hours });
    return translate(locale, "time.daysAgo", { n: Math.floor(hours / 24) });
  }
  return new Date(timestampMs).toLocaleTimeString(locale === "zh-CN" ? "zh-CN" : "en-US", {
    hour12: false,
  });
}

export interface I18nContextValue {
  locale: ResolvedLocale;
  t: (key: TranslationKey, params?: TranslateParams) => string;
  envLabel: (tier: EnvTier) => string;
  envBannerTag: (tier: EnvTier) => string;
  riskLabel: (risk: RiskLevel) => string;
  clientLabel: (kind: ClientKind) => string;
  moduleDesc: (moduleId: string, fallback: string) => string;
  formatTime: (timestampMs: number, mode?: TimeDisplayFormat) => string;
}

function buildI18nValue(locale: ResolvedLocale): I18nContextValue {
  return {
    locale,
    t: (key, params) => translate(locale, key, params),
    envLabel: (tier) => formatEnvTierLabel(tier, locale),
    envBannerTag: (tier) => formatEnvBannerTag(tier, locale),
    riskLabel: (risk) => formatRiskLabel(risk, locale),
    clientLabel: (kind) => formatClientKindLabel(kind, locale),
    moduleDesc: (id, fallback) => formatModuleDescription(id, fallback, locale),
    formatTime: (ts, mode = "absolute") => formatTimestamp(ts, mode, locale),
  };
}

const DEFAULT_I18N = buildI18nValue("zh-CN");

const I18nContext = createContext<I18nContextValue>(DEFAULT_I18N);

export const I18nProvider: React.FC<{
  locale: ResolvedLocale;
  children: React.ReactNode;
}> = ({ locale, children }) => {
  const value = useMemo(() => buildI18nValue(locale), [locale]);
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
};

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}
