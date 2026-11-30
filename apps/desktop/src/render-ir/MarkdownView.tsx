import React, { useEffect, useMemo, useRef, useState } from "react";
import { marked } from "marked";
import DOMPurify from "dompurify";
import katex from "katex";
import "katex/dist/katex.min.css";
import { BookOpen, ListTree } from "lucide-react";
import { useI18n } from "../i18n";
import type { MarkdownHeading } from "../types/protocol";

export interface MarkdownViewProps {
  content: string;
  title?: string;
  toc: MarkdownHeading[];
}

function slugify(text: string): string {
  return text
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9\u4e00-\u9fa5\s-]/g, "")
    .replace(/\s+/g, "-");
}

function renderMathExpressions(md: string): string {
  // Preserve fenced code blocks before substituting KaTeX delimiters
  const codeBlocks: string[] = [];
  let masked = md.replace(/```[\s\S]*?```/g, (block) => {
    const idx = codeBlocks.length;
    codeBlocks.push(block);
    return `@@KOVA_CODE_BLOCK_${idx}@@`;
  });

  // Display math $$...$$
  masked = masked.replace(/\$\$([\s\S]+?)\$\$/g, (_, expr: string) => {
    try {
      return `<div class="kova-katex-display">${katex.renderToString(expr.trim(), {
        displayMode: true,
        throwOnError: false,
      })}</div>`;
    } catch {
      return `$$${expr}$$`;
    }
  });

  // Inline math $...$ (avoid currency like $100)
  masked = masked.replace(/(?<!\\)\$([^\n$]+?)(?<!\\)\$/g, (full, expr: string) => {
    if (/^\d/.test(expr.trim()) && !/[a-zA-Z\\^_+=<>]/.test(expr)) {
      return full;
    }
    try {
      return katex.renderToString(expr.trim(), {
        displayMode: false,
        throwOnError: false,
      });
    } catch {
      return full;
    }
  });

  return masked.replace(/@@KOVA_CODE_BLOCK_(\d+)@@/g, (_, idxStr: string) => {
    return codeBlocks[Number(idxStr)] ?? "";
  });
}

function extractFallbackToc(md: string): MarkdownHeading[] {
  const headings: MarkdownHeading[] = [];
  let inCode = false;
  for (const line of md.split(/\r?\n/)) {
    if (line.trim().startsWith("```")) {
      inCode = !inCode;
      continue;
    }
    if (inCode) continue;
    const match = /^(#{1,4})\s+(.+)$/.exec(line.trim());
    if (match) {
      const title = match[2].trim();
      headings.push({
        level: match[1].length,
        title,
        anchor: slugify(title),
      });
    }
  }
  return headings;
}

export const MarkdownView: React.FC<MarkdownViewProps> = ({ content, title, toc }) => {
  const { t } = useI18n();
  const [showToc, setShowToc] = useState(true);
  const bodyRef = useRef<HTMLDivElement | null>(null);

  const headings = useMemo(
    () => (toc && toc.length > 0 ? toc : extractFallbackToc(content)),
    [content, toc],
  );

  const renderedHtml = useMemo(() => {
    const withMath = renderMathExpressions(content);
    const raw = marked.parse(withMath, { gfm: true, breaks: false }) as string;
    // Inject stable heading IDs matching anchors
    const withIds = raw.replace(
      /<h([1-6])>([\s\S]*?)<\/h\1>/g,
      (_m, level: string, inner: string) => {
        const plain = inner.replace(/<[^>]+>/g, "");
        const anchor = slugify(plain);
        return `<h${level} id="${anchor}">${inner}</h${level}>`;
      },
    );
    return DOMPurify.sanitize(withIds, {
      ADD_TAGS: [
        "math",
        "semantics",
        "mrow",
        "mi",
        "mo",
        "mn",
        "msup",
        "msub",
        "mfrac",
        "msqrt",
        "mtable",
        "mtr",
        "mtd",
        "annotation",
        "input",
      ],
      ADD_ATTR: ["aria-hidden", "style", "type", "checked", "disabled", "id"],
    });
  }, [content]);

  // Render Mermaid code blocks asynchronously whenever markdown DOM updates
  useEffect(() => {
    const container = bodyRef.current;
    if (!container) return;
    const mermaidBlocks = Array.from(
      container.querySelectorAll("pre > code.language-mermaid"),
    );
    if (mermaidBlocks.length === 0) return;

    let cancelled = false;
    void (async () => {
      try {
        const mermaid = (await import("mermaid")).default;
        const theme =
          document.documentElement.getAttribute("data-theme") === "light" ? "default" : "dark";
        mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme });
        for (let i = 0; i < mermaidBlocks.length; i += 1) {
          if (cancelled) return;
          const codeEl = mermaidBlocks[i];
          const pre = codeEl.parentElement;
          const source = codeEl.textContent?.trim();
          if (!pre || !source) continue;
          try {
            const { svg } = await mermaid.render(`kova-mmd-${Date.now()}-${i}`, source);
            if (cancelled) return;
            const wrapper = document.createElement("div");
            wrapper.className = "ir-mermaid-box";
            wrapper.innerHTML = DOMPurify.sanitize(svg, {
              USE_PROFILES: { svg: true, svgFilters: true },
            });
            pre.replaceWith(wrapper);
          } catch {
            // Leave raw mermaid source block readable if syntax is incomplete
          }
        }
      } catch {
        // Ignore mermaid load errors in minimal test environments
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [renderedHtml]);

  const jumpToAnchor = (anchor: string) => {
    const container = bodyRef.current;
    if (!container) return;
    const el = container.querySelector(`[id="${CSS.escape(anchor)}"]`);
    if (el) {
      el.scrollIntoView({ behavior: "smooth", block: "start" });
    }
  };

  return (
    <div className="ir-container" data-testid="ir-markdown">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <BookOpen size={14} />
          <span style={{ fontWeight: 600 }}>{title || t("ir.md.defaultTitle")}</span>
          <span className="badge">GFM · KaTeX · Mermaid</span>
        </div>
        {headings.length > 0 && (
          <button
            type="button"
            className={`btn btn-xs${showToc ? " btn-primary" : ""}`}
            onClick={() => setShowToc((prev) => !prev)}
          >
            <ListTree size={12} />
            {t("ir.md.outline", { count: headings.length })}
          </button>
        )}
      </div>

      <div className="ir-md-layout">
        {showToc && headings.length > 0 && (
          <aside className="ir-md-toc" aria-label={t("ir.md.outlineAria")}>
            {headings.map((h, idx) => (
              <button
                key={`${h.anchor}-${idx}`}
                type="button"
                className="ir-md-toc-item"
                style={{ paddingLeft: `${Math.max(0, h.level - 1) * 10 + 6}px` }}
                onClick={() => jumpToAnchor(h.anchor)}
                title={h.title}
              >
                {h.title}
              </button>
            ))}
          </aside>
        )}
        <div
          ref={bodyRef}
          className="ir-md-body"
          dangerouslySetInnerHTML={{ __html: renderedHtml }}
        />
      </div>
    </div>
  );
};
