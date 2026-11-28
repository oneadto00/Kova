function extForFormat(fmt) {
  const f = String(fmt || "md").toLowerCase();
  return f === "markdown" ? "md" : f;
}

function defaultSiblingOutput(inputPath, targetFormat) {
  const ext = extForFormat(targetFormat);
  const slashIdx = Math.max(inputPath.lastIndexOf("/"), inputPath.lastIndexOf("\\"));
  const dir = slashIdx >= 0 ? inputPath.slice(0, slashIdx + 1) : "";
  const file = slashIdx >= 0 ? inputPath.slice(slashIdx + 1) : inputPath;
  const dotIdx = file.lastIndexOf(".");
  const stem = dotIdx > 0 ? file.slice(0, dotIdx) : file;
  const candidate = `${dir}${stem}.${ext}`;
  return candidate === inputPath ? `${dir}${stem}.converted.${ext}` : candidate;
}

function fileBaseName(p) {
  const parts = String(p || "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || p;
}

exports.actions = {
  transpileFile({ input }) {
    const inputPath = String(input.inputPath || "").trim();
    const targetFormat = String(input.targetFormat || "markdown").trim();
    const outputPath = String(input.outputPath || "").trim() || defaultSiblingOutput(inputPath, targetFormat);
    const title = String(input.title || "").trim() || undefined;
    const overwrite = Boolean(input.overwrite);

    const res = kova.convert.transpile({
      inputPath,
      targetFormat,
      outputPath,
      title,
      overwrite,
    });

    const artifacts = res.outputPath
      ? [{ path: res.outputPath, label: fileBaseName(res.outputPath), kind: res.targetFormat }]
      : [];

    return {
      ok: Boolean(res.ok),
      summary: res.summary,
      stdout: "",
      stderr: "",
      artifacts,
      previewMarkdown: res.targetFormat === "markdown" ? res.outputText : undefined,
      table: {
        columns: ["属性", "值"],
        rows: [
          ["识别源格式", String(res.detectedInputFormat || "").toUpperCase()],
          ["目标格式", String(res.targetFormat || "").toUpperCase()],
          ["输出路径", res.outputPath || "-"],
          ["产物大小", `${res.byteSize} 字节`],
        ],
      },
      data: res,
    };
  },

  transpileText({ input }) {
    const inputFormat = String(input.inputFormat || "auto").trim();
    const targetFormat = String(input.targetFormat || "markdown").trim();
    const inputText = String(input.inputText || "");
    const title = String(input.title || "").trim() || undefined;
    const outputPath = String(input.outputPath || "").trim() || undefined;
    const overwrite = Boolean(input.overwrite);

    const res = kova.convert.transpile({
      inputText,
      inputFormat,
      targetFormat,
      outputPath,
      title,
      overwrite,
    });

    const artifacts = res.outputPath
      ? [{ path: res.outputPath, label: fileBaseName(res.outputPath), kind: res.targetFormat }]
      : [];

    return {
      ok: Boolean(res.ok),
      summary: res.summary,
      stdout: res.targetFormat === "markdown" ? "" : (res.outputText || ""),
      stderr: "",
      artifacts,
      previewMarkdown: res.targetFormat === "markdown" ? res.outputText : undefined,
      data: res,
    };
  },

  convertBatch({ input }) {
    const inputPaths = Array.isArray(input.inputPaths) ? input.inputPaths : [];
    const targetFormat = String(input.targetFormat || "docx").trim();
    const outputDir = String(input.outputDir || "").trim() || undefined;
    const overwrite = Boolean(input.overwrite);

    const res = kova.convert.document({
      inputPaths,
      targetFormat,
      outputDir,
      overwrite,
    });

    const rows = (res.items || []).map((item) => [
      fileBaseName(item.inputPath),
      item.ok ? "成功" : "失败",
      item.engine || "-",
      item.outputPath ? fileBaseName(item.outputPath) : "-",
      item.ok ? `${item.byteSize || 0} B` : item.message,
    ]);

    const artifacts = (res.items || [])
      .filter((item) => item.ok && item.outputPath)
      .map((item) => ({
        path: item.outputPath,
        label: fileBaseName(item.outputPath),
        kind: targetFormat,
      }));

    return {
      ok: res.failed === 0,
      summary: `批量转换完成：成功 ${res.succeeded}/${res.total}，失败 ${res.failed}`,
      stdout: "",
      stderr: "",
      table: {
        columns: ["源文件", "状态", "引擎", "输出文件", "体积 / 说明"],
        rows,
      },
      artifacts,
      data: res,
    };
  },

  detectToolchains() {
    const tools = kova.convert.detectToolchains();
    const docTools = tools.filter((t) => t.category === "document" || t.id === "pdftotext");
    const availCount = docTools.filter((t) => t.available).length;
    const rows = docTools.map((t) => [
      t.name,
      t.available ? "可用" : "未安装",
      t.version || "-",
      t.available ? (t.path || "-") : t.installHint,
    ]);

    return {
      ok: true,
      summary: `当前系统 (${kova.os}) 检测到 ${availCount}/${docTools.length} 个文档转换引擎可用`,
      stdout: "",
      stderr: "",
      table: {
        columns: ["引擎", "状态", "版本", "路径 / 安装建议"],
        rows,
      },
      data: docTools,
    };
  },
};
