use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::convert::transpile::{
    atomic_write_bytes, build_markdown_model, render_ooxml_docx, render_standalone_html,
    transpile_structured, TranspileRequest,
};
use crate::error::{KernelError, KernelResult};
use crate::platform;
use crate::preview::extract::extract_canonical_for_diff;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainInfo {
    pub id: String,
    pub name: String,
    pub category: String, // "document" | "pdf" | "media"
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub supported_os: Vec<String>,
    pub install_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertRequest {
    pub input_paths: Vec<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    pub target_format: String,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub options: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertItemResult {
    pub input_path: String,
    pub output_path: Option<String>,
    pub ok: bool,
    pub engine: String,
    pub message: String,
    pub byte_size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertResponse {
    pub ok: bool,
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub items: Vec<ConvertItemResult>,
}

/// Probes conversion toolchains supported on the current operating system.
pub fn detect_convert_toolchains() -> Vec<ToolchainInfo> {
    let os = platform::current_os();
    let mut list = vec![
        // Always-available pure Rust built-in engine
        ToolchainInfo {
            id: "kova-rust-native".into(),
            name: "Kova 内置 Rust 转译引擎".into(),
            category: "document".into(),
            available: true,
            path: Some("builtin".into()),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            supported_os: vec!["macos".into(), "linux".into(), "windows".into()],
            install_hint: "内核原生内置，零外部依赖（支持 JSON/YAML/TOML/CSV/SQL/OpenAPI/MD -> MD/HTML/DOCX）".into(),
        },
        probe_tool(
            "pandoc",
            "Pandoc",
            "document",
            &["pandoc"],
            &["--version"],
            &["macos", "linux", "windows"],
            os_hint(os, "brew install pandoc", "winget install JohnMacFarlane.Pandoc", "sudo apt install pandoc"),
        ),
        probe_tool(
            "typst",
            "Typst",
            "document",
            &["typst"],
            &["--version"],
            &["macos", "linux", "windows"],
            os_hint(os, "brew install typst", "winget install Typst.Typst", "cargo install typst-cli"),
        ),
        probe_soffice(os),
    ];

    if os == "macos" {
        list.push(probe_tool(
            "textutil",
            "macOS textutil",
            "document",
            &["textutil"],
            &["-help"],
            &["macos"],
            "macOS 系统内置文档转换工具",
        ));
    }

    list.push(probe_tool(
        "qpdf",
        "QPDF",
        "pdf",
        &["qpdf"],
        &["--version"],
        &["macos", "linux", "windows"],
        os_hint(os, "brew install qpdf", "winget install QPDF.QPDF", "sudo apt install qpdf"),
    ));

    list.push(probe_tool(
        "pdftoppm",
        "Poppler pdftoppm",
        "pdf",
        &["pdftoppm"],
        &["-v"],
        &["macos", "linux", "windows"],
        os_hint(os, "brew install poppler", "scoop install poppler", "sudo apt install poppler-utils"),
    ));

    list.push(probe_tool(
        "pdftotext",
        "Poppler pdftotext",
        "pdf",
        &["pdftotext"],
        &["-v"],
        &["macos", "linux", "windows"],
        os_hint(os, "brew install poppler", "scoop install poppler", "sudo apt install poppler-utils"),
    ));

    list.push(probe_tool(
        "ffmpeg",
        "FFmpeg",
        "media",
        &["ffmpeg"],
        &["-version"],
        &["macos", "linux", "windows"],
        os_hint(os, "brew install ffmpeg", "winget install Gyan.FFmpeg", "sudo apt install ffmpeg"),
    ));

    // On Windows, NEVER fall back to `convert` because `C:\Windows\System32\convert.exe`
    // is the built-in FAT-to-NTFS disk conversion utility, not ImageMagick.
    let magick_bins: &[&str] = if os == "windows" {
        &["magick"]
    } else {
        &["magick", "convert"]
    };
    list.push(probe_tool(
        "magick",
        "ImageMagick",
        "media",
        magick_bins,
        &["-version"],
        &["macos", "linux", "windows"],
        os_hint(os, "brew install imagemagick", "winget install ImageMagick.ImageMagick", "sudo apt install imagemagick"),
    ));

    if os == "macos" {
        list.push(probe_tool(
            "sips",
            "macOS sips",
            "media",
            &["sips"],
            &["--help"],
            &["macos"],
            "macOS 系统内置图片批量处理工具",
        ));
    }

    list
}

/// Converts one or multiple files to a target format with atomic write and overwrite guard.
pub fn convert_document(req: &ConvertRequest) -> KernelResult<ConvertResponse> {
    if req.input_paths.is_empty() {
        return Err(KernelError::InvalidInput("请至少选择一个输入文件".into()));
    }
    let target_ext = req
        .target_format
        .trim()
        .trim_start_matches('.')
        .to_lowercase();
    if target_ext.is_empty() {
        return Err(KernelError::InvalidInput("目标格式不能为空".into()));
    }

    let mut items = Vec::with_capacity(req.input_paths.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    for (idx, raw_in) in req.input_paths.iter().enumerate() {
        let input_path = Path::new(raw_in.trim());
        if !input_path.is_file() {
            failed += 1;
            items.push(ConvertItemResult {
                input_path: raw_in.clone(),
                output_path: None,
                ok: false,
                engine: "none".into(),
                message: format!("源文件不存在：{raw_in}"),
                byte_size: None,
            });
            continue;
        }

        let target_path = resolve_target_path(
            input_path,
            &target_ext,
            if req.input_paths.len() == 1 && idx == 0 {
                req.output_path.as_deref()
            } else {
                None
            },
            req.output_dir.as_deref(),
        );

        match convert_single_file(input_path, &target_path, &target_ext, req.overwrite, &req.options)
        {
            Ok((engine, byte_size)) => {
                succeeded += 1;
                items.push(ConvertItemResult {
                    input_path: raw_in.clone(),
                    output_path: Some(target_path.to_string_lossy().into_owned()),
                    ok: true,
                    engine,
                    message: "转换成功".into(),
                    byte_size: Some(byte_size),
                });
            }
            Err(err) => {
                failed += 1;
                items.push(ConvertItemResult {
                    input_path: raw_in.clone(),
                    output_path: Some(target_path.to_string_lossy().into_owned()),
                    ok: false,
                    engine: "error".into(),
                    message: err.to_string(),
                    byte_size: None,
                });
            }
        }
    }

    Ok(ConvertResponse {
        ok: failed == 0,
        total: items.len(),
        succeeded,
        failed,
        items,
    })
}

fn convert_single_file(
    input_path: &Path,
    target_path: &Path,
    target_ext: &str,
    overwrite: bool,
    options: &Value,
) -> KernelResult<(String, u64)> {
    if target_path.exists() && !overwrite {
        return Err(KernelError::InvalidInput(format!(
            "目标文件已存在：{}（如需覆盖请勾选「允许覆盖」）",
            target_path.display()
        )));
    }

    let in_ext = input_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // Route 1: Pure-Rust structured data transpile & interop
    if matches!(
        in_ext.as_str(),
        "json" | "jsonc" | "yaml" | "yml" | "toml" | "csv" | "tsv" | "sql"
    ) && matches!(
        target_ext,
        "md" | "markdown" | "html" | "htm" | "docx" | "json" | "yaml" | "yml" | "toml" | "csv"
    ) {
        let title = options
            .get("title")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let res = transpile_structured(&TranspileRequest {
            input_path: Some(input_path.to_string_lossy().into_owned()),
            input_text: None,
            input_format: Some("auto".into()),
            target_format: target_ext.to_string(),
            output_path: Some(target_path.to_string_lossy().into_owned()),
            title,
            overwrite,
        })?;
        return Ok(("kova-rust-native".into(), res.byte_size));
    }

    // Route 2: Markdown -> HTML / DOCX (pandoc if available, else pure-Rust built-in!)
    if matches!(in_ext.as_str(), "md" | "markdown") && matches!(target_ext, "html" | "docx") {
        if let Some(pandoc) = platform::find_executable_in_path("pandoc") {
            if let Ok(size) = run_pandoc(&pandoc, input_path, target_path, target_ext, overwrite) {
                return Ok(("pandoc".into(), size));
            }
        }
        let raw = fs::read_to_string(input_path)?;
        let stem = input_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Document".into());
        let model = build_markdown_model(&raw, &stem);
        let bytes = if target_ext == "html" {
            render_standalone_html(&model).into_bytes()
        } else {
            render_ooxml_docx(&model)?
        };
        atomic_write_bytes(target_path, &bytes, overwrite)?;
        return Ok(("kova-rust-native".into(), bytes.len() as u64));
    }

    // Route 3: Typst -> PDF / SVG / PNG
    if in_ext == "typ" && matches!(target_ext, "pdf" | "svg" | "png") {
        let typst = platform::find_executable_in_path("typst").ok_or_else(|| {
            KernelError::NotFound("未检测到 typst CLI，请先安装 Typst 后再转换 .typ 文件".into())
        })?;
        let tmp = tempfile::tempdir()?;
        let tmp_out = tmp.path().join(format!("out.{target_ext}"));
        run_checked_cmd(&typst, &["compile", &input_path.to_string_lossy(), &tmp_out.to_string_lossy()])?;
        let bytes = fs::read(&tmp_out)?;
        atomic_write_bytes(target_path, &bytes, overwrite)?;
        return Ok(("typst".into(), bytes.len() as u64));
    }

    // Route 4: Image formats
    if is_image_ext(&in_ext) && is_image_ext(target_ext) {
        return convert_image(input_path, target_path, target_ext, overwrite, options);
    }

    // Route 5: Office / PDF / Document -> Markdown / TXT / HTML (pure-Rust extract fallback!)
    if matches!(
        in_ext.as_str(),
        "docx" | "odt" | "epub" | "rtf" | "xlsx" | "xls" | "ods" | "pptx" | "pdf"
    ) && matches!(target_ext, "md" | "markdown" | "txt" | "html")
    {
        // Try pandoc first for docx/odt/epub/rtf -> md/html
        if matches!(in_ext.as_str(), "docx" | "odt" | "epub" | "rtf") {
            if let Some(pandoc) = platform::find_executable_in_path("pandoc") {
                if let Ok(size) = run_pandoc(&pandoc, input_path, target_path, target_ext, overwrite) {
                    return Ok(("pandoc".into(), size));
                }
            }
        }
        let vname = input_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let doc = extract_canonical_for_diff(input_path, &vname)?;
        if doc.text.trim().is_empty() {
            return Err(KernelError::Execution(
                "无法从源文档提取可读文本，请安装 Pandoc / Poppler / LibreOffice".into(),
            ));
        }
        let bytes = if target_ext == "html" {
            let stem = input_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Document".into());
            let model = build_markdown_model(&doc.text, &stem);
            render_standalone_html(&model).into_bytes()
        } else {
            doc.text.into_bytes()
        };
        atomic_write_bytes(target_path, &bytes, overwrite)?;
        return Ok(("kova-rust-native".into(), bytes.len() as u64));
    }

    // Route 6: macOS textutil for txt/html/rtf/docx/odt/doc
    #[cfg(target_os = "macos")]
    if matches!(in_ext.as_str(), "txt" | "html" | "rtf" | "docx" | "odt" | "doc")
        && matches!(target_ext, "txt" | "html" | "rtf" | "docx" | "odt")
    {
        if let Some(textutil) = platform::find_executable_in_path("textutil") {
            let tmp = tempfile::tempdir()?;
            let tmp_out = tmp.path().join(format!("out.{target_ext}"));
            if run_checked_cmd(
                &textutil,
                &[
                    "-convert",
                    target_ext,
                    &input_path.to_string_lossy(),
                    "-output",
                    &tmp_out.to_string_lossy(),
                ],
            )
            .is_ok()
            {
                let bytes = fs::read(&tmp_out)?;
                atomic_write_bytes(target_path, &bytes, overwrite)?;
                return Ok(("textutil".into(), bytes.len() as u64));
            }
        }
    }

    // Route 7: Pandoc general document conversion
    if let Some(pandoc) = platform::find_executable_in_path("pandoc") {
        if matches!(
            target_ext,
            "md" | "markdown" | "html" | "docx" | "odt" | "rtf" | "epub" | "txt" | "rst" | "tex"
        ) {
            if let Ok(size) = run_pandoc(&pandoc, input_path, target_path, target_ext, overwrite) {
                return Ok(("pandoc".into(), size));
            }
        }
    }

    // Route 8: LibreOffice soffice headless (especially Office -> PDF / DOCX / ODT)
    if let Some(soffice) = find_soffice_path() {
        let tmp = tempfile::tempdir()?;
        run_checked_cmd(
            &soffice,
            &[
                "--headless",
                "--convert-to",
                target_ext,
                "--outdir",
                &tmp.path().to_string_lossy(),
                &input_path.to_string_lossy(),
            ],
        )?;
        let stem = input_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let expected = tmp.path().join(format!("{stem}.{target_ext}"));
        let produced = if expected.is_file() {
            expected
        } else {
            fs::read_dir(tmp.path())?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.is_file())
                .ok_or_else(|| KernelError::Execution("LibreOffice 未产生输出文件".into()))?
        };
        let bytes = fs::read(&produced)?;
        atomic_write_bytes(target_path, &bytes, overwrite)?;
        return Ok(("soffice".into(), bytes.len() as u64));
    }

    Err(KernelError::NotFound(format!(
        "当前系统缺少将 .{in_ext} 转换为 .{target_ext} 的工具链（建议安装 Pandoc 或 LibreOffice）"
    )))
}

fn convert_image(
    input_path: &Path,
    target_path: &Path,
    target_ext: &str,
    overwrite: bool,
    options: &Value,
) -> KernelResult<(String, u64)> {
    let max_dim = options.get("maxSize").and_then(|v| v.as_u64()).filter(|&n| n > 0);
    let tmp = tempfile::tempdir()?;
    let tmp_out = tmp.path().join(format!("img.{target_ext}"));

    #[cfg(target_os = "macos")]
    {
        let sips_fmt = match target_ext {
            "jpg" | "jpeg" => Some("jpeg"),
            "png" => Some("png"),
            "bmp" => Some("bmp"),
            "tif" | "tiff" => Some("tiff"),
            "gif" => Some("gif"),
            _ => None,
        };
        if let (Some(sips), Some(fmt)) = (platform::find_executable_in_path("sips"), sips_fmt) {
            let mut args: Vec<String> = vec!["-s".into(), "format".into(), fmt.into()];
            if let Some(dim) = max_dim {
                args.push("-Z".into());
                args.push(dim.to_string());
            }
            args.push(input_path.to_string_lossy().into_owned());
            args.push("--out".into());
            args.push(tmp_out.to_string_lossy().into_owned());
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            if run_checked_cmd(&sips, &arg_refs).is_ok() && tmp_out.is_file() {
                let bytes = fs::read(&tmp_out)?;
                atomic_write_bytes(target_path, &bytes, overwrite)?;
                return Ok(("sips".into(), bytes.len() as u64));
            }
        }
    }

    // On Windows, never fall back to `convert` (`System32\convert.exe` is the NTFS utility)
    let magick_exe = platform::find_executable_in_path("magick").or_else(|| {
        if cfg!(windows) {
            None
        } else {
            platform::find_executable_in_path("convert")
        }
    });
    if let Some(magick) = magick_exe {
        let mut args = vec![input_path.to_string_lossy().into_owned()];
        if let Some(dim) = max_dim {
            args.push("-resize".into());
            args.push(format!("{dim}x{dim}>"));
        }
        args.push(tmp_out.to_string_lossy().into_owned());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_checked_cmd(&magick, &arg_refs)?;
        let bytes = fs::read(&tmp_out)?;
        atomic_write_bytes(target_path, &bytes, overwrite)?;
        return Ok(("magick".into(), bytes.len() as u64));
    }

    if let Some(ffmpeg) = platform::find_executable_in_path("ffmpeg") {
        let mut args = vec!["-y".into(), "-i".into(), input_path.to_string_lossy().into_owned()];
        if let Some(dim) = max_dim {
            args.push("-vf".into());
            args.push(format!(
                "scale='min({dim},iw)':'min({dim},ih)':force_original_aspect_ratio=decrease"
            ));
        }
        args.push(tmp_out.to_string_lossy().into_owned());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_checked_cmd(&ffmpeg, &arg_refs)?;
        let bytes = fs::read(&tmp_out)?;
        atomic_write_bytes(target_path, &bytes, overwrite)?;
        return Ok(("ffmpeg".into(), bytes.len() as u64));
    }

    Err(KernelError::NotFound(
        "当前系统缺少图片转换引擎（请安装 ffmpeg 或 ImageMagick；macOS 可用内置 sips 处理常见格式）".into(),
    ))
}

fn run_pandoc(
    pandoc: &Path,
    input_path: &Path,
    target_path: &Path,
    target_ext: &str,
    overwrite: bool,
) -> KernelResult<u64> {
    let tmp = tempfile::tempdir()?;
    let tmp_out = tmp.path().join(format!("out.{target_ext}"));
    let mut args = vec![
        input_path.to_string_lossy().into_owned(),
        "-o".into(),
        tmp_out.to_string_lossy().into_owned(),
    ];
    if target_ext == "html" {
        args.push("--standalone".into());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_checked_cmd(pandoc, &refs)?;
    let bytes = fs::read(&tmp_out)?;
    atomic_write_bytes(target_path, &bytes, overwrite)?;
    Ok(bytes.len() as u64)
}

fn run_checked_cmd(bin: &Path, args: &[&str]) -> KernelResult<()> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env("PATH", platform::resolved_user_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::configure_command_for_process_tree(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| KernelError::Execution(format!("调用 {} 失败：{e}", bin.display())))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(KernelError::Execution(format!(
            "{} 转换失败 (exit {:?})：{msg}",
            bin.file_name().unwrap_or_default().to_string_lossy(),
            out.status.code()
        )));
    }
    Ok(())
}

fn resolve_target_path(
    input_path: &Path,
    target_ext: &str,
    explicit_output_path: Option<&str>,
    output_dir: Option<&str>,
) -> PathBuf {
    if let Some(p) = explicit_output_path.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    let stem = input_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    let file_ext = match target_ext {
        "markdown" => "md",
        other => other,
    };
    let dir = output_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            input_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        });

    let candidate = dir.join(format!("{stem}.{file_ext}"));
    if candidate == input_path {
        dir.join(format!("{stem}.converted.{file_ext}"))
    } else {
        candidate
    }
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff" | "gif" | "heic" | "avif"
    )
}

fn probe_tool(
    id: &str,
    name: &str,
    category: &str,
    bins: &[&str],
    version_args: &[&str],
    supported_os: &[&str],
    install_hint: &str,
) -> ToolchainInfo {
    let found = bins.iter().find_map(|b| platform::find_executable_in_path(b));
    let version = found.as_ref().and_then(|p| read_tool_version(p, version_args));
    ToolchainInfo {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        available: found.is_some(),
        path: found.map(|p| p.to_string_lossy().into_owned()),
        version,
        supported_os: supported_os.iter().map(|s| s.to_string()).collect(),
        install_hint: install_hint.into(),
    }
}

fn probe_soffice(os: &str) -> ToolchainInfo {
    let found = find_soffice_path();
    let version = found.as_ref().and_then(|p| read_tool_version(p, &["--version"]));
    ToolchainInfo {
        id: "soffice".into(),
        name: "LibreOffice (soffice)".into(),
        category: "document".into(),
        available: found.is_some(),
        path: found.map(|p| p.to_string_lossy().into_owned()),
        version,
        supported_os: vec!["macos".into(), "linux".into(), "windows".into()],
        install_hint: os_hint(
            os,
            "brew install --cask libreoffice",
            "winget install TheDocumentFoundation.LibreOffice",
            "sudo apt install libreoffice",
        )
        .into(),
    }
}

fn find_soffice_path() -> Option<PathBuf> {
    if let Some(p) = platform::find_executable_in_path("soffice")
        .or_else(|| platform::find_executable_in_path("libreoffice"))
    {
        return Some(p);
    }
    #[cfg(target_os = "macos")]
    {
        let mac_app = PathBuf::from("/Applications/LibreOffice.app/Contents/MacOS/soffice");
        if mac_app.is_file() {
            return Some(mac_app);
        }
    }
    #[cfg(target_os = "windows")]
    {
        for p in [
            r"C:\Program Files\LibreOffice\program\soffice.exe",
            r"C:\Program Files (x86)\LibreOffice\program\soffice.exe",
        ] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    None
}

fn read_tool_version(bin: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env("PATH", platform::resolved_user_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::configure_command_for_process_tree(&mut cmd);
    let out = cmd.output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let text = if !stdout.trim().is_empty() {
        stdout.as_ref()
    } else {
        stderr.as_ref()
    };
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(80).collect())
}

fn os_hint<'a>(os: &str, mac: &'a str, win: &'a str, linux: &'a str) -> &'a str {
    match os {
        "macos" => mac,
        "windows" => win,
        _ => linux,
    }
}
