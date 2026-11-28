function dirOf(p) {
  const idx = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
  return idx >= 0 ? p.slice(0, idx) : ".";
}

function baseName(p) {
  const parts = String(p || "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || p;
}

function stemOf(p) {
  const name = baseName(p);
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}

function joinPath(dir, name) {
  const sep = dir.includes("\\") ? "\\" : "/";
  const clean = dir.replace(/[\\/]+$/, "");
  return `${clean}${sep}${name}`;
}

function findToolchain(id) {
  const tools = kova.convert.detectToolchains();
  return tools.find((t) => t.id === id);
}

exports.actions = {
  pdfMerge({ input }) {
    const files = Array.isArray(input.inputFiles) ? input.inputFiles : [];
    if (files.length < 2) {
      return { ok: false, summary: "请至少选择 2 个 PDF 文件进行合并", stdout: "", stderr: "" };
    }
    const qpdf = findToolchain("qpdf");
    if (!qpdf || !qpdf.available) {
      return {
        ok: false,
        summary: "本机未安装 qpdf，无法合并 PDF",
        stdout: "",
        stderr: `安装指引：${(qpdf && qpdf.installHint) || "brew install qpdf / winget install QPDF.QPDF"}`,
      };
    }

    const outPath =
      String(input.outputPath || "").trim() || joinPath(dirOf(files[0]), "merged.pdf");
    const overwrite = Boolean(input.overwrite);
    if (!overwrite && kova.fs.exists(outPath)) {
      return {
        ok: false,
        summary: "目标文件已存在，请勾选「允许覆盖」或更换输出路径",
        stdout: "",
        stderr: outPath,
      };
    }

    const args = ["--empty", "--pages", ...files, "--", outPath];
    const exec = kova.exec("qpdf", args, { title: "合并 PDF" });
    if (!exec.ok) {
      return {
        ok: false,
        summary: "qpdf 合并失败",
        stdout: exec.stdout,
        stderr: exec.stderr,
      };
    }

    return {
      ok: true,
      summary: `已合并 ${files.length} 个 PDF -> ${baseName(outPath)}`,
      stdout: exec.stdout,
      stderr: exec.stderr,
      artifacts: [{ path: outPath, label: baseName(outPath), kind: "pdf" }],
    };
  },

  pdfSplit({ input }) {
    const inputFile = String(input.inputFile || "").trim();
    const pages = String(input.pages || "1-3").trim();
    const qpdf = findToolchain("qpdf");
    if (!qpdf || !qpdf.available) {
      return {
        ok: false,
        summary: "本机未安装 qpdf，无法拆分 PDF",
        stdout: "",
        stderr: `安装指引：${(qpdf && qpdf.installHint) || "brew install qpdf"}`,
      };
    }

    const outPath =
      String(input.outputPath || "").trim() ||
      joinPath(dirOf(inputFile), `${stemOf(inputFile)}.pages-${pages.replace(/[^0-9a-zA-Z,-]/g, "_")}.pdf`);
    const overwrite = Boolean(input.overwrite);
    if (!overwrite && kova.fs.exists(outPath)) {
      return {
        ok: false,
        summary: "目标文件已存在，请勾选「允许覆盖」或更换输出路径",
        stdout: "",
        stderr: outPath,
      };
    }

    const exec = kova.exec("qpdf", [inputFile, "--pages", ".", pages, "--", outPath], {
      title: `提取 PDF 页码 ${pages}`,
    });
    if (!exec.ok) {
      return { ok: false, summary: "qpdf 拆分失败", stdout: exec.stdout, stderr: exec.stderr };
    }

    return {
      ok: true,
      summary: `已提取页码 ${pages} -> ${baseName(outPath)}`,
      stdout: exec.stdout,
      stderr: exec.stderr,
      artifacts: [{ path: outPath, label: baseName(outPath), kind: "pdf" }],
    };
  },

  pdfExtractText({ input }) {
    const inputFile = String(input.inputFile || "").trim();
    const outputPath = String(input.outputPath || "").trim();
    const extracted = kova.convert.extractText(inputFile);
    const text = String(extracted.text || "");
    const artifacts = [];

    if (outputPath) {
      kova.fs.writeText(outputPath, text);
      artifacts.push({ path: outputPath, label: baseName(outputPath), kind: "txt" });
    }

    const charCount = text.length;
    const warnings = Array.isArray(extracted.warnings) ? extracted.warnings : [];
    return {
      ok: charCount > 0,
      summary:
        charCount > 0
          ? `已提取 ${charCount} 字符文本${outputPath ? ` 并保存至 ${baseName(outputPath)}` : ""}`
          : "未提取到可读文本（该 PDF 可能为纯扫描图片，建议安装 poppler/OCR 工具）",
      stdout: text.slice(0, 12000),
      stderr: warnings.join("\n"),
      artifacts,
    };
  },

  pdfToImages({ input }) {
    const inputFile = String(input.inputFile || "").trim();
    const format = String(input.format || "png").trim();
    const dpi = String(input.dpi || "150").trim();
    const outDir = String(input.outputDir || "").trim() || dirOf(inputFile);

    const pdftoppm = findToolchain("pdftoppm");
    if (!pdftoppm || !pdftoppm.available) {
      return {
        ok: false,
        summary: "本机未安装 pdftoppm (poppler)",
        stdout: "",
        stderr: `安装指引：${(pdftoppm && pdftoppm.installHint) || "brew install poppler"}`,
      };
    }

    const prefix = joinPath(outDir, `${stemOf(inputFile)}_page`);
    const flag = format === "jpeg" ? "-jpeg" : "-png";
    const exec = kova.exec("pdftoppm", [flag, "-r", dpi, inputFile, prefix], {
      title: `PDF 渲染为 ${format.toUpperCase()}`,
    });

    if (!exec.ok) {
      return { ok: false, summary: "PDF 渲染图片失败", stdout: exec.stdout, stderr: exec.stderr };
    }

    return {
      ok: true,
      summary: `已将 ${baseName(inputFile)} 按 ${dpi} DPI 渲染至目录 ${outDir}`,
      stdout: exec.stdout,
      stderr: exec.stderr,
      artifacts: [{ path: outDir, label: `输出目录 (${baseName(outDir)})`, kind: "dir" }],
    };
  },

  imageBatchConvert({ input }) {
    const inputFiles = Array.isArray(input.inputFiles) ? input.inputFiles : [];
    const targetFormat = String(input.targetFormat || "png").trim();
    const outputDir = String(input.outputDir || "").trim() || undefined;
    const overwrite = Boolean(input.overwrite);
    const maxSizeRaw = parseInt(String(input.maxSize || "").trim(), 10);
    const options = Number.isFinite(maxSizeRaw) && maxSizeRaw > 0 ? { maxSize: maxSizeRaw } : {};

    const res = kova.convert.document({
      inputPaths: inputFiles,
      targetFormat,
      outputDir,
      overwrite,
      options,
    });

    const rows = (res.items || []).map((item) => [
      baseName(item.inputPath),
      item.ok ? "成功" : "失败",
      item.engine || "-",
      item.outputPath ? baseName(item.outputPath) : "-",
      item.ok ? `${item.byteSize || 0} B` : item.message,
    ]);

    const artifacts = (res.items || [])
      .filter((item) => item.ok && item.outputPath)
      .map((item) => ({
        path: item.outputPath,
        label: baseName(item.outputPath),
        kind: "image",
      }));

    return {
      ok: res.failed === 0,
      summary: `图片批处理完成：成功 ${res.succeeded}/${res.total}，失败 ${res.failed}`,
      stdout: "",
      stderr: "",
      table: {
        columns: ["源图片", "状态", "引擎", "输出文件", "体积 / 说明"],
        rows,
      },
      artifacts,
      data: res,
    };
  },

  mediaToolchains() {
    const tools = kova.convert
      .detectToolchains()
      .filter((t) => t.category === "pdf" || t.category === "media");
    const avail = tools.filter((t) => t.available).length;
    const rows = tools.map((t) => [
      t.name,
      t.category.toUpperCase(),
      t.available ? "可用" : "未安装",
      t.version || "-",
      t.available ? (t.path || "-") : t.installHint,
    ]);

    return {
      ok: true,
      summary: `当前系统 (${kova.os}) 检测到 ${avail}/${tools.length} 个 PDF / 媒体引擎可用`,
      stdout: "",
      stderr: "",
      table: {
        columns: ["工具", "类别", "状态", "版本", "路径 / 安装建议"],
        rows,
      },
      data: tools,
    };
  },
};
