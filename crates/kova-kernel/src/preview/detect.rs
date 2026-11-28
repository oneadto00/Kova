use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error::{KernelError, KernelResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileCategory {
    Code,
    StructuredData,
    Html,
    Markdown,
    DocMarkup,
    Pdf,
    OfficeDocument,
    Spreadsheet,
    Presentation,
    Image,
    Svg,
    FirmwareHex,
    Elf,
    Stm32Ioc,
    HardwareCad,
    Sqlite,
    Archive,
    UnsupportedSpecial,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedFile {
    pub category: FileCategory,
    pub language: String,
    pub mime: String,
    pub encoding: String,
    pub is_binary: bool,
    pub is_encrypted: bool,
    pub special_reason: Option<String>,
    pub byte_size: u64,
}

pub fn detect_file(path: &Path) -> KernelResult<DetectedFile> {
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            KernelError::NotFound(format!("文件不存在：{}", path.display()))
        } else {
            KernelError::Io(e)
        }
    })?;
    if !meta.is_file() {
        return Err(KernelError::InvalidInput(format!(
            "路径不是常规文件：{}",
            path.display()
        )));
    }

    let mut file = File::open(path)?;
    let mut head = vec![0u8; 8192];
    let n = file.read(&mut head)?;
    head.truncate(n);

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    Ok(detect_from_name_and_head(&file_name, &head, meta.len()))
}

pub fn detect_from_name_and_head(file_name: &str, head: &[u8], byte_size: u64) -> DetectedFile {
    let lower_name = file_name.to_lowercase();
    let ext = Path::new(&lower_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let mime = mime_for_extension(ext).to_string();

    let encoding = detect_encoding(head);

    // 1. Explicit proprietary / encrypted special files
    if let Some(reason) = special_proprietary_reason(ext) {
        return DetectedFile {
            category: FileCategory::UnsupportedSpecial,
            language: ext.to_string(),
            mime,
            encoding,
            is_binary: true,
            is_encrypted: matches!(ext, "drm" | "aes" | "gpg" | "pgp" | "p12" | "pfx" | "kdbx"),
            special_reason: Some(reason.to_string()),
            byte_size,
        };
    }

    // 2. Magic-byte checks (strongest signals)
    if head.starts_with(b"\x7fELF") {
        return DetectedFile {
            category: FileCategory::Elf,
            language: "elf".to_string(),
            mime: "application/x-elf".to_string(),
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if head.starts_with(b"SQLite format 3\0") {
        return DetectedFile {
            category: FileCategory::Sqlite,
            language: "sqlite".to_string(),
            mime: "application/vnd.sqlite3".to_string(),
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if head.starts_with(b"%PDF-") {
        return DetectedFile {
            category: FileCategory::Pdf,
            language: "pdf".to_string(),
            mime: "application/pdf".to_string(),
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    // OLE2 compound file header: could be legacy Office (.doc/.xls/.ppt) or encrypted OOXML!
    if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        if matches!(ext, "docx" | "xlsx" | "pptx")
            || contains_subslice(head, b"E\0n\0c\0r\0y\0p\0t\0e\0d")
            || contains_subslice(head, b"EncryptedPackage")
        {
            return DetectedFile {
                category: FileCategory::UnsupportedSpecial,
                language: ext.to_string(),
                mime,
                encoding: "binary".to_string(),
                is_binary: true,
                is_encrypted: true,
                special_reason: Some(
                    "检测到加密或受密码保护的 Office 文档，出于安全边界 Kova 不做暴力解密，请使用外部办公软件打开。"
                        .to_string(),
                ),
                byte_size,
            };
        }
        if ext == "xls" {
            return DetectedFile {
                category: FileCategory::Spreadsheet,
                language: "xls".to_string(),
                mime: "application/vnd.ms-excel".to_string(),
                encoding: "binary".to_string(),
                is_binary: true,
                is_encrypted: false,
                special_reason: None,
                byte_size,
            };
        }
        if ext == "doc" {
            return DetectedFile {
                category: FileCategory::OfficeDocument,
                language: "doc".to_string(),
                mime: "application/msword".to_string(),
                encoding: "binary".to_string(),
                is_binary: true,
                is_encrypted: false,
                special_reason: None,
                byte_size,
            };
        }
        if ext == "ppt" {
            return DetectedFile {
                category: FileCategory::Presentation,
                language: "ppt".to_string(),
                mime: "application/vnd.ms-powerpoint".to_string(),
                encoding: "binary".to_string(),
                is_binary: true,
                is_encrypted: false,
                special_reason: None,
                byte_size,
            };
        }
    }

    // ZIP container magic (PK\x03\x04 or empty zip PK\x05\x06)
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        match ext {
            "docx" | "odt" | "epub" => {
                return DetectedFile {
                    category: FileCategory::OfficeDocument,
                    language: ext.to_string(),
                    mime,
                    encoding: "binary".to_string(),
                    is_binary: true,
                    is_encrypted: false,
                    special_reason: None,
                    byte_size,
                };
            }
            "xlsx" | "ods" => {
                return DetectedFile {
                    category: FileCategory::Spreadsheet,
                    language: ext.to_string(),
                    mime,
                    encoding: "binary".to_string(),
                    is_binary: true,
                    is_encrypted: false,
                    special_reason: None,
                    byte_size,
                };
            }
            "pptx" => {
                return DetectedFile {
                    category: FileCategory::Presentation,
                    language: "pptx".to_string(),
                    mime,
                    encoding: "binary".to_string(),
                    is_binary: true,
                    is_encrypted: false,
                    special_reason: None,
                    byte_size,
                };
            }
            _ => {
                return DetectedFile {
                    category: FileCategory::Archive,
                    language: if ext.is_empty() { "zip" } else { ext }.to_string(),
                    mime: "application/zip".to_string(),
                    encoding: "binary".to_string(),
                    is_binary: true,
                    is_encrypted: false,
                    special_reason: None,
                    byte_size,
                };
            }
        }
    }

    // Image magic detection
    if is_image_magic(head) || matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "avif" | "tif" | "tiff") {
        return DetectedFile {
            category: FileCategory::Image,
            language: ext.to_string(),
            mime: if mime == "application/octet-stream" {
                detect_image_mime(head).to_string()
            } else {
                mime
            },
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    // 3. Extension-based categorization
    if ext == "svg" {
        return DetectedFile {
            category: FileCategory::Svg,
            language: "xml".to_string(),
            mime: "image/svg+xml".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "html" | "htm" | "xhtml") {
        return DetectedFile {
            category: FileCategory::Html,
            language: "html".to_string(),
            mime: "text/html; charset=utf-8".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "md" | "markdown" | "mdx") {
        return DetectedFile {
            category: FileCategory::Markdown,
            language: "markdown".to_string(),
            mime: "text/markdown; charset=utf-8".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "typ" | "tex" | "latex" | "rst" | "adoc" | "asciidoc") {
        return DetectedFile {
            category: FileCategory::DocMarkup,
            language: ext.to_string(),
            mime: "text/plain; charset=utf-8".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "json" | "jsonc" | "yaml" | "yml" | "toml" | "xml" | "csv" | "tsv") {
        return DetectedFile {
            category: FileCategory::StructuredData,
            language: ext.to_string(),
            mime,
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "docx" | "odt" | "rtf" | "doc" | "epub") {
        return DetectedFile {
            category: FileCategory::OfficeDocument,
            language: ext.to_string(),
            mime,
            encoding,
            is_binary: ext != "rtf",
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "xlsx" | "xls" | "ods") {
        return DetectedFile {
            category: FileCategory::Spreadsheet,
            language: ext.to_string(),
            mime,
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "pptx" | "ppt") {
        return DetectedFile {
            category: FileCategory::Presentation,
            language: ext.to_string(),
            mime,
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if ext == "pdf" {
        return DetectedFile {
            category: FileCategory::Pdf,
            language: "pdf".to_string(),
            mime: "application/pdf".to_string(),
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if ext == "elf" {
        return DetectedFile {
            category: FileCategory::Elf,
            language: "elf".to_string(),
            mime: "application/x-elf".to_string(),
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if ext == "ioc" {
        return DetectedFile {
            category: FileCategory::Stm32Ioc,
            language: "ini".to_string(),
            mime: "text/plain; charset=utf-8".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(
        ext,
        "gbr"
            | "gtl"
            | "gbl"
            | "gts"
            | "gbs"
            | "gto"
            | "gbo"
            | "gko"
            | "gm1"
            | "drl"
            | "xln"
            | "kicad_sch"
            | "kicad_pcb"
            | "kicad_pro"
            | "kicad_mod"
    ) {
        return DetectedFile {
            category: FileCategory::HardwareCad,
            language: ext.to_string(),
            mime: "text/plain; charset=utf-8".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "bin" | "hex" | "ihex" | "srec" | "s19" | "s28" | "s37" | "rom" | "fw") {
        return DetectedFile {
            category: FileCategory::FirmwareHex,
            language: ext.to_string(),
            mime: "application/octet-stream".to_string(),
            encoding: if ext == "bin" || ext == "rom" || ext == "fw" {
                "binary".to_string()
            } else {
                encoding
            },
            is_binary: matches!(ext, "bin" | "rom" | "fw"),
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if matches!(ext, "db" | "sqlite" | "sqlite3") {
        return DetectedFile {
            category: FileCategory::Sqlite,
            language: "sqlite".to_string(),
            mime: "application/vnd.sqlite3".to_string(),
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    if lower_name.ends_with(".tar.gz")
        || matches!(ext, "zip" | "tar" | "gz" | "tgz" | "jar" | "whl")
        || head.starts_with(&[0x1f, 0x8b])
    {
        return DetectedFile {
            category: FileCategory::Archive,
            language: if lower_name.ends_with(".tar.gz") {
                "tar.gz"
            } else if ext.is_empty() {
                "gz"
            } else {
                ext
            }
            .to_string(),
            mime,
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    // 4. Known source code or special text filenames
    if let Some(lang) = code_language_for_name(&lower_name, ext) {
        return DetectedFile {
            category: FileCategory::Code,
            language: lang.to_string(),
            mime: "text/plain; charset=utf-8".to_string(),
            encoding,
            is_binary: false,
            is_encrypted: false,
            special_reason: None,
            byte_size,
        };
    }

    // 5. Heuristic binary vs plain text check
    if looks_binary(head) {
        return DetectedFile {
            category: FileCategory::UnsupportedSpecial,
            language: ext.to_string(),
            mime,
            encoding: "binary".to_string(),
            is_binary: true,
            is_encrypted: false,
            special_reason: Some(
                "检测到未知或专有二进制格式，为避免乱码已自动降级为摘要展示，可使用外部专业软件打开。"
                    .to_string(),
            ),
            byte_size,
        };
    }

    DetectedFile {
        category: FileCategory::Code,
        language: "plaintext".to_string(),
        mime: "text/plain; charset=utf-8".to_string(),
        encoding,
        is_binary: false,
        is_encrypted: false,
        special_reason: None,
        byte_size,
    }
}

pub fn is_document_or_structured_path(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "docx"
            | "odt"
            | "epub"
            | "rtf"
            | "doc"
            | "xlsx"
            | "xls"
            | "ods"
            | "pptx"
            | "ppt"
            | "pdf"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "csv"
            | "tsv"
            | "md"
            | "markdown"
    )
}

pub fn mime_for_extension(ext: &str) -> &'static str {
    match ext.to_lowercase().as_str() {
        "html" | "htm" | "xhtml" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "application/javascript; charset=utf-8",
        "json" | "jsonc" | "map" => "application/json; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wasm" => "application/wasm",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "txt" | "log" | "csv" | "tsv" | "yaml" | "yml" | "toml" => "text/plain; charset=utf-8",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

fn special_proprietary_reason(ext: &str) -> Option<&'static str> {
    match ext {
        "pcbdoc" | "schdoc" | "prjpcb" => {
            Some("Altium Designer 闭源专有工程文件，请使用 Altium Designer 打开。")
        }
        "dwg" | "dxf" => Some("CAD 专有工程图纸文件，请使用 AutoCAD / LibreCAD 打开。"),
        "psd" | "psb" => Some("Adobe Photoshop 专有分层设计稿，请使用 Photoshop 打开。"),
        "ai" => Some("Adobe Illustrator 专有矢量文件，请使用 Illustrator 打开。"),
        "sketch" => Some("Sketch 专有设计稿文件，请使用 Sketch 打开。"),
        "fig" => Some("Figma 专有本地导出文件，请使用 Figma 打开。"),
        "indd" | "prproj" | "aep" => Some("Adobe 专有工程文件，请使用对应 Adobe 软件打开。"),
        "blend" | "max" | "c4d" | "rfa" | "rvt" => {
            Some("3D / BIM 专有工程文件，请使用对应专业建模软件打开。")
        }
        "drm" | "aes" | "gpg" | "pgp" | "kdbx" | "p12" | "pfx" => {
            Some("加密或受 DRM/密钥保护的敏感文件，Kova 不执行解密预览。")
        }
        "mp4" | "mov" | "mkv" | "avi" | "prores" | "flac" | "wav" => {
            Some("大型音视频媒体工程文件，建议使用系统原生播放器或专业剪辑软件打开。")
        }
        _ => None,
    }
}

fn code_language_for_name(lower_name: &str, ext: &str) -> Option<&'static str> {
    match lower_name {
        "dockerfile" | "containerfile" => return Some("dockerfile"),
        "makefile" | "gnumakefile" => return Some("makefile"),
        "cmakelists.txt" => return Some("cmake"),
        "cargo.lock" => return Some("toml"),
        ".gitignore" | ".dockerignore" | ".npmignore" | ".editorconfig" => return Some("ini"),
        ".env" | ".env.local" | ".env.example" | ".env.development" | ".env.production" => {
            return Some("dotenv")
        }
        _ => {}
    }

    let lang = match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "py" | "pyi" => "python",
        "c" => "c",
        "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "go" => "go",
        "swift" => "swift",
        "rb" => "ruby",
        "php" => "php",
        "cs" => "csharp",
        "sh" | "bash" | "zsh" | "fish" => "bash",
        "ps1" | "psm1" => "powershell",
        "bat" | "cmd" => "batch",
        "sql" => "sql",
        "css" => "css",
        "scss" | "sass" | "less" => "scss",
        "vue" => "vue",
        "svelte" => "svelte",
        "v" | "sv" | "svh" => "verilog",
        "vhd" | "vhdl" => "vhdl",
        "asm" | "s" => "asm",
        "ld" => "ld",
        "dts" | "dtsi" => "dts",
        "ini" | "conf" | "cfg" | "properties" => "ini",
        "env" => "dotenv",
        "txt" | "log" | "out" | "err" => "plaintext",
        "cmake" => "cmake",
        "gradle" | "groovy" => "groovy",
        "lua" => "lua",
        "r" => "r",
        "zig" => "zig",
        "nix" => "nix",
        "proto" => "protobuf",
        "graphql" | "gql" => "graphql",
        "diff" | "patch" => "diff",
        _ => return None,
    };
    Some(lang)
}

fn is_image_magic(head: &[u8]) -> bool {
    head.starts_with(b"\x89PNG\r\n\x1a\n")
        || head.starts_with(&[0xFF, 0xD8, 0xFF])
        || head.starts_with(b"GIF87a")
        || head.starts_with(b"GIF89a")
        || (head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP")
        || head.starts_with(b"BM")
        || head.starts_with(&[0x00, 0x00, 0x01, 0x00])
        || (head.len() >= 12 && &head[4..8] == b"ftyp" && &head[8..12] == b"avif")
}

fn detect_image_mime(head: &[u8]) -> &'static str {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if head.starts_with(b"GIF8") {
        "image/gif"
    } else if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        "image/webp"
    } else if head.starts_with(b"BM") {
        "image/bmp"
    } else if head.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        "image/x-icon"
    } else {
        "application/octet-stream"
    }
}

fn detect_encoding(head: &[u8]) -> String {
    if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        "utf-8-bom".to_string()
    } else if head.starts_with(&[0xFF, 0xFE]) {
        "utf-16le".to_string()
    } else if head.starts_with(&[0xFE, 0xFF]) {
        "utf-16be".to_string()
    } else if std::str::from_utf8(head).is_ok() {
        "utf-8".to_string()
    } else if looks_binary(head) {
        "binary".to_string()
    } else {
        "latin1/gbk".to_string()
    }
}

fn looks_binary(head: &[u8]) -> bool {
    if head.is_empty() {
        return false;
    }
    if head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    if head.contains(&0) {
        return true;
    }
    let suspicious = head
        .iter()
        .filter(|&&b| b < 0x09 || (b > 0x0D && b < 0x20 && b != 0x1B))
        .count();
    suspicious * 100 / head.len() > 15
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}
