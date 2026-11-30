import React, { useEffect, useMemo, useRef, useState } from "react";
import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import c from "highlight.js/lib/languages/c";
import cpp from "highlight.js/lib/languages/cpp";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import makefile from "highlight.js/lib/languages/makefile";
import markdown from "highlight.js/lib/languages/markdown";
import nginx from "highlight.js/lib/languages/nginx";
import protobuf from "highlight.js/lib/languages/protobuf";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import scss from "highlight.js/lib/languages/scss";
import sql from "highlight.js/lib/languages/sql";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";
import DOMPurify from "dompurify";
import { Check, ChevronLeft, ChevronRight, Copy, ExternalLink, FileCode2 } from "lucide-react";
import { nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";

hljs.registerLanguage("bash", bash);
hljs.registerLanguage("sh", bash);
hljs.registerLanguage("zsh", bash);
hljs.registerLanguage("c", c);
hljs.registerLanguage("cpp", cpp);
hljs.registerLanguage("css", css);
hljs.registerLanguage("diff", diff);
hljs.registerLanguage("dockerfile", dockerfile);
hljs.registerLanguage("go", go);
hljs.registerLanguage("ini", ini);
hljs.registerLanguage("toml", ini);
hljs.registerLanguage("java", java);
hljs.registerLanguage("javascript", javascript);
hljs.registerLanguage("js", javascript);
hljs.registerLanguage("jsx", javascript);
hljs.registerLanguage("json", json);
hljs.registerLanguage("makefile", makefile);
hljs.registerLanguage("markdown", markdown);
hljs.registerLanguage("md", markdown);
hljs.registerLanguage("nginx", nginx);
hljs.registerLanguage("protobuf", protobuf);
hljs.registerLanguage("python", python);
hljs.registerLanguage("py", python);
hljs.registerLanguage("rust", rust);
hljs.registerLanguage("rs", rust);
hljs.registerLanguage("scss", scss);
hljs.registerLanguage("sql", sql);
hljs.registerLanguage("typescript", typescript);
hljs.registerLanguage("ts", typescript);
hljs.registerLanguage("tsx", typescript);
hljs.registerLanguage("xml", xml);
hljs.registerLanguage("html", xml);
hljs.registerLanguage("yaml", yaml);
hljs.registerLanguage("yml", yaml);

export interface CodeTextViewProps {
  content: string;
  language?: string;
  filePath?: string;
  startLine: number;
  totalLines: number;
  truncated: boolean;
  highlightLine?: number;
  pageSize?: number;
  onRequestPage?: (startLine: number) => void;
  onOpenInIde?: (filePath: string, line?: number) => void;
}

function highlightCodeLines(content: string, language?: string): string[] {
  const rawLines = content.split(/\r?\n/);
  try {
    let highlightedHtml: string;
    if (language && hljs.getLanguage(language)) {
      highlightedHtml = hljs.highlight(content, { language, ignoreIllegals: true }).value;
    } else if (content.length <= 200_000) {
      highlightedHtml = hljs.highlightAuto(content).value;
    } else {
      return rawLines.map((l) => escapeHtml(l));
    }
    const sanitized = DOMPurify.sanitize(highlightedHtml, {
      ALLOWED_TAGS: ["span"],
      ALLOWED_ATTR: ["class"],
    });
    const split = sanitized.split(/\r?\n/);
    return split.length === rawLines.length ? split : rawLines.map((l) => escapeHtml(l));
  } catch {
    return rawLines.map((l) => escapeHtml(l));
  }
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

export const CodeTextView: React.FC<CodeTextViewProps> = ({
  content,
  language,
  filePath,
  startLine,
  totalLines,
  truncated,
  highlightLine,
  pageSize = 200,
  onRequestPage,
  onOpenInIde,
}) => {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  const [selectedLine, setSelectedLine] = useState<number | undefined>(highlightLine);
  const targetRowRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setSelectedLine(highlightLine);
  }, [highlightLine]);

  useEffect(() => {
    if (selectedLine && targetRowRef.current) {
      targetRowRef.current.scrollIntoView({ block: "center", behavior: "smooth" });
    }
  }, [selectedLine, content]);

  const safeStart = Math.max(1, startLine || 1);
  const lines = useMemo(() => highlightCodeLines(content, language), [content, language]);
  const effectiveTotal = Math.max(totalLines || 0, safeStart + lines.length - 1);
  const canPrev = Boolean(onRequestPage && safeStart > 1);
  const canNext = Boolean(onRequestPage && (truncated || safeStart + lines.length - 1 < effectiveTotal));

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(content);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // ignore clipboard errors in headless tests
    }
  };

  const handleOpenIde = () => {
    if (!filePath) return;
    const line = selectedLine ?? highlightLine ?? safeStart;
    if (onOpenInIde) {
      onOpenInIde(filePath, line);
    } else {
      void nativeBridge.openInIde(filePath, line);
    }
  };

  return (
    <div className="ir-container" data-testid="ir-code-text">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <FileCode2 size={14} />
          <span className="mono" style={{ fontWeight: 600 }}>
            {filePath || t("ir.code.defaultTitle")}
          </span>
          {language && <span className="badge">{language}</span>}
          <span className="badge">
            L{safeStart}–{safeStart + lines.length - 1} / {effectiveTotal}
          </span>
          {truncated && <span className="badge badge-warn">{t("ir.code.truncated")}</span>}
        </div>
        <div className="ir-toolbar-group">
          {onRequestPage && (canPrev || canNext) && (
            <>
              <button
                type="button"
                className="btn btn-xs"
                disabled={!canPrev}
                onClick={() => onRequestPage(Math.max(1, safeStart - pageSize))}
                title={t("ir.code.prevTitle")}
              >
                <ChevronLeft size={13} />
                {t("ir.code.prev")}
              </button>
              <button
                type="button"
                className="btn btn-xs"
                disabled={!canNext}
                onClick={() => onRequestPage(safeStart + lines.length)}
                title={t("ir.code.nextTitle")}
              >
                {t("ir.code.next")}
                <ChevronRight size={13} />
              </button>
            </>
          )}
          <button type="button" className="btn btn-xs" onClick={handleCopy}>
            {copied ? <Check size={12} /> : <Copy size={12} />}
            {copied ? t("common.copied") : t("common.copy")}
          </button>
          {filePath && (
            <button type="button" className="btn btn-xs btn-primary" onClick={handleOpenIde}>
              <ExternalLink size={12} />
              {t("ir.code.openIde")}
            </button>
          )}
        </div>
      </div>

      <div className="ir-code-scroll">
        {lines.map((html, idx) => {
          const lineNum = safeStart + idx;
          const isHighlighted = selectedLine === lineNum;
          return (
            <div
              key={lineNum}
              ref={isHighlighted ? targetRowRef : undefined}
              className={`ir-code-row${isHighlighted ? " highlight" : ""}`}
              onClick={() => setSelectedLine(lineNum)}
            >
              <span className="ir-code-gutter">{lineNum}</span>
              <span
                className="ir-code-line"
                dangerouslySetInnerHTML={{ __html: html || " " }}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
};
