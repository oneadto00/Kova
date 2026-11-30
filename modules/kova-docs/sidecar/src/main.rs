mod diff;
mod office;
mod preview;
mod toolchains;
mod transpile;

use std::io::Write;
use std::path::{Path, PathBuf};

use kova_protocol::manifest::{
    SidecarCancelParams, SidecarHealthResult, SidecarInitResult, SidecarInvokeParams,
};
use kova_protocol::rpc::{RpcError, RpcRequest, RpcResponse};
use kova_protocol::KOVA_VERSION;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::diff::diff_documents;
use crate::office::extract_pdf_summary_bytes;
use crate::preview::{preview_file, resolve_input_path};
use crate::toolchains::{convert_with_external_tool, default_doc_tools, probe_doc_toolchains};
use crate::transpile::transpile_file;

const MODULE_ID: &str = "kova-docs";

#[tokio::main]
async fn main() {
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("kova-docs-sidecar invalid JSON-RPC request: {err}");
                continue;
            }
        };

        let should_exit = req.method == "shutdown";
        let resp = handle_request(req);
        if let Err(err) = write_stdout_response(&resp) {
            eprintln!("kova-docs-sidecar stdout write failed: {err}");
            break;
        }
        if should_exit {
            break;
        }
    }
}

fn write_stdout_response(resp: &RpcResponse) -> Result<(), String> {
    let encoded = serde_json::to_string(resp).map_err(|e| e.to_string())?;
    let mut out = std::io::stdout().lock();
    out.write_all(encoded.as_bytes())
        .and_then(|_| out.write_all(b"\n"))
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())
}

fn handle_request(req: RpcRequest) -> RpcResponse {
    match req.method.as_str() {
        "initialize" => {
            let init = SidecarInitResult {
                module_id: MODULE_ID.to_string(),
                version: KOVA_VERSION.to_string(),
                methods: vec![
                    "docs.preview".into(),
                    "docs.extract_pdf_text".into(),
                    "docs.diff".into(),
                    "docs.transpile".into(),
                    "docs.probe_toolchains".into(),
                    "docs.convert".into(),
                    "docs.batch_convert".into(),
                    "mcp.docs_preview_summary".into(),
                ],
            };
            RpcResponse::ok(req.id, serde_json::to_value(init).unwrap())
        }
        "health" => {
            let health = SidecarHealthResult {
                healthy: true,
                details: Some(format!(
                    "pid={} os={}",
                    std::process::id(),
                    std::env::consts::OS
                )),
            };
            RpcResponse::ok(req.id, serde_json::to_value(health).unwrap())
        }
        "shutdown" => RpcResponse::ok(req.id, json!({ "ok": true })),
        "stream.cancel" => {
            let _cancel: Result<SidecarCancelParams, _> = serde_json::from_value(req.params);
            RpcResponse::ok(req.id, json!({ "cancelled": true }))
        }
        "invoke" => match serde_json::from_value::<SidecarInvokeParams>(req.params) {
            Ok(inv) => match dispatch_invoke(inv) {
                Ok(val) => RpcResponse::ok(req.id, val),
                Err(err) => RpcResponse::err(req.id, err),
            },
            Err(e) => RpcResponse::err(
                req.id,
                RpcError::invalid_params(format!("invalid invoke params: {e}")),
            ),
        },
        other => RpcResponse::err(
            req.id,
            RpcError::not_found(format!("unknown sidecar method `{other}`")),
        ),
    }
}

fn dispatch_invoke(inv: SidecarInvokeParams) -> Result<Value, RpcError> {
    let p = &inv.params;
    let ws_root = p
        .get("_host")
        .and_then(|h| h.get("workspaceRoot"))
        .and_then(|v| v.as_str());

    match inv.method.as_str() {
        "docs.preview" => {
            let ir = preview_file(p)?;
            Ok(serde_json::to_value(ir).unwrap())
        }
        "docs.extract_pdf_text" => {
            let raw_path = p
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `path`"))?;
            let (abs, _) = resolve_input_path(raw_path, ws_root)?;
            let bytes = std::fs::read(&abs)
                .map_err(|e| RpcError::internal(format!("failed reading PDF: {e}")))?;
            extract_pdf_summary_bytes(&bytes)
        }
        "docs.diff" => {
            let ir = diff_documents(p)?;
            Ok(serde_json::to_value(ir).unwrap())
        }
        "docs.transpile" => {
            let input_str = p
                .get("inputPath")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `inputPath`"))?;
            let output_str = p
                .get("outputPath")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `outputPath`"))?;
            let target_fmt = p
                .get("targetFormat")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `targetFormat`"))?;
            let source_fmt = p.get("sourceFormat").and_then(|v| v.as_str());
            let title = p.get("title").and_then(|v| v.as_str());
            let overwrite = p
                .get("overwrite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let (in_abs, _) = resolve_input_path(input_str, ws_root)?;
            let out_abs = resolve_output_path(output_str, ws_root);
            let outcome =
                transpile_file(&in_abs, &out_abs, source_fmt, target_fmt, title, overwrite)?;

            Ok(json!({
                "ok": true,
                "outputPath": outcome.output_path.to_string_lossy(),
                "mime": outcome.mime,
                "kind": outcome.kind,
                "sizeBytes": outcome.size_bytes,
                "registerArtifacts": [{
                    "path": outcome.output_path.to_string_lossy(),
                    "kind": outcome.kind,
                    "mime": outcome.mime,
                    "metadata": {
                        "sourcePath": in_abs.to_string_lossy(),
                        "targetFormat": target_fmt,
                    }
                }]
            }))
        }
        "docs.probe_toolchains" => {
            let custom: Vec<String> = p
                .get("tools")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let statuses = if custom.is_empty() {
                let defaults = default_doc_tools();
                probe_doc_toolchains(&defaults)
            } else {
                let refs: Vec<&str> = custom.iter().map(String::as_str).collect();
                probe_doc_toolchains(&refs)
            };
            Ok(json!({
                "os": std::env::consts::OS,
                "toolchains": statuses,
            }))
        }
        "docs.convert" => {
            let input_str = p
                .get("inputPath")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `inputPath`"))?;
            let output_str = p
                .get("outputPath")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `outputPath`"))?;
            let target_fmt = p
                .get("targetFormat")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `targetFormat`"))?;
            let overwrite = p
                .get("overwrite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            run_single_convert(input_str, output_str, target_fmt, overwrite, ws_root)
        }
        "docs.batch_convert" => {
            let items = p
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| RpcError::invalid_params("missing `items` array"))?;
            let mut results = Vec::new();
            let mut artifacts = Vec::new();
            let mut succeeded = 0usize;
            let mut failed = 0usize;

            for item in items {
                let input = item.get("inputPath").and_then(|v| v.as_str()).unwrap_or("");
                let output = item
                    .get("outputPath")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let fmt = item
                    .get("targetFormat")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let overwrite = item
                    .get("overwrite")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                match run_single_convert(input, output, fmt, overwrite, ws_root) {
                    Ok(val) => {
                        succeeded += 1;
                        if let Some(arr) = val.get("registerArtifacts").and_then(|v| v.as_array()) {
                            artifacts.extend(arr.iter().cloned());
                        }
                        results.push(val);
                    }
                    Err(err) => {
                        failed += 1;
                        results.push(json!({
                            "ok": false,
                            "inputPath": input,
                            "outputPath": output,
                            "error": err.message,
                            "code": err.code,
                            "data": err.data,
                        }));
                    }
                }
            }

            Ok(json!({
                "total": items.len(),
                "succeeded": succeeded,
                "failed": failed,
                "results": results,
                "registerArtifacts": artifacts,
            }))
        }
        "mcp.docs_preview_summary" => {
            let raw_path = p
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| RpcError::invalid_params("missing `path`"))?;
            let (abs, _) = resolve_input_path(raw_path, ws_root)?;
            let ext = abs
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext == "pdf" {
                let bytes = std::fs::read(&abs)
                    .map_err(|e| RpcError::internal(format!("failed reading PDF: {e}")))?;
                return extract_pdf_summary_bytes(&bytes);
            }
            let ir = preview_file(p)?;
            Ok(serde_json::to_value(ir).unwrap())
        }
        other => Err(RpcError::not_found(format!(
            "unknown kova-docs invoke method `{other}`"
        ))),
    }
}

fn run_single_convert(
    input_str: &str,
    output_str: &str,
    target_fmt: &str,
    overwrite: bool,
    ws_root: Option<&str>,
) -> Result<Value, RpcError> {
    let (in_abs, _) = resolve_input_path(input_str, ws_root)?;
    let out_abs = resolve_output_path(output_str, ws_root);

    let in_ext = in_abs
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let norm_target = target_fmt.trim_start_matches('.').to_ascii_lowercase();

    // Prefer pure-Rust zero-dependency transpiler whenever input & target are natively supported.
    let pure_rust_in = matches!(
        in_ext.as_str(),
        "json" | "yaml" | "yml" | "toml" | "csv" | "tsv" | "sql" | "md" | "markdown" | "txt"
    );
    let pure_rust_out = matches!(
        norm_target.as_str(),
        "md" | "markdown" | "html" | "docx" | "json" | "yaml" | "yml" | "toml" | "csv"
    );

    if pure_rust_in && pure_rust_out {
        let outcome = transpile_file(&in_abs, &out_abs, None, &norm_target, None, overwrite)?;
        return Ok(json!({
            "ok": true,
            "engine": "pure-rust",
            "outputPath": outcome.output_path.to_string_lossy(),
            "mime": outcome.mime,
            "sizeBytes": outcome.size_bytes,
            "registerArtifacts": [{
                "path": outcome.output_path.to_string_lossy(),
                "kind": outcome.kind,
                "mime": outcome.mime,
            }]
        }));
    }

    // Fallback to OS-probed external document toolchain (`typst`, `pandoc`, `textutil`, `soffice`).
    let (engine, written) = convert_with_external_tool(&in_abs, &out_abs, &norm_target, overwrite)?;
    let mime = guess_mime(&norm_target);
    let size = std::fs::metadata(&written).map(|m| m.len()).unwrap_or(0);
    Ok(json!({
        "ok": true,
        "engine": engine,
        "outputPath": written.to_string_lossy(),
        "mime": mime,
        "sizeBytes": size,
        "registerArtifacts": [{
            "path": written.to_string_lossy(),
            "kind": format!("converted-{norm_target}"),
            "mime": mime,
        }]
    }))
}

fn resolve_output_path(raw: &str, ws_root: Option<&str>) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(ws) = ws_root {
        Path::new(ws).join(p)
    } else {
        p.to_path_buf()
    }
}

fn guess_mime(ext: &str) -> &'static str {
    match ext {
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pdf" => "application/pdf",
        "json" => "application/json; charset=utf-8",
        "yaml" | "yml" => "application/yaml; charset=utf-8",
        "toml" => "application/toml; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::{extract_docx_bytes, extract_pptx_bytes, write_docx_bytes, DocBlock};
    use kova_protocol::render_ir::RenderIr;
    use kova_protocol::rpc::RpcErrorCode;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    /// Dynamically generates a valid minimal `.xlsx` archive in memory (zero committed binary fixtures!).
    fn build_minimal_xlsx_bytes() -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();

        zip.start_file("[Content_Types].xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>
</Types>"#,
        )
        .unwrap();

        zip.start_file("_rels/.rels", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
        )
        .unwrap();

        zip.start_file("xl/workbook.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Metrics" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
        )
        .unwrap();

        zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#,
        )
        .unwrap();

        zip.start_file("xl/sharedStrings.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="3" uniqueCount="3">
  <si><t>service</t></si>
  <si><t>latency_ms</t></si>
  <si><t>api-gateway</t></si>
</sst>"#,
        )
        .unwrap();

        zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
    <row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>42</v></c></row>
  </sheetData>
</worksheet>"#,
        )
        .unwrap();

        zip.finish().unwrap();
        cursor.into_inner()
    }

    fn build_minimal_pptx_bytes() -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        zip.start_file("ppt/slides/slide1.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>Kova Architecture Deck</a:t></a:r></a:p>
    <a:p><a:r><a:t>Zero Domain Logic Microkernel</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
        )
        .unwrap();
        zip.finish().unwrap();
        cursor.into_inner()
    }

    fn build_minimal_pdf_bytes(text: &str) -> Vec<u8> {
        use lopdf::{
            content::{Content, Operation},
            dictionary, Document, Object, Stream,
        };
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        });
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 14.into()]),
                Operation::new("Td", vec![72.into(), 720.into()]),
                Operation::new("Tj", vec![Object::string_literal(text)]),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        buf
    }

    #[test]
    fn pure_rust_office_previews_docx_xlsx_pptx_pdf_and_structured_formats() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. DOCX roundtrip (generate -> parse -> Markdown IR)
        let docx_bytes = write_docx_bytes(
            "Release Notes",
            &[
                DocBlock::Heading {
                    level: 1,
                    text: "Release Notes".into(),
                },
                DocBlock::Paragraph("Phase 2 benchmark modules shipped.".into()),
                DocBlock::Table {
                    headers: vec!["Module".into(), "Tier".into()],
                    rows: vec![vec!["kova-docs".into(), "L3".into()]],
                },
            ],
        )
        .unwrap();
        let docx_path = tmp.path().join("notes.docx");
        std::fs::write(&docx_path, &docx_bytes).unwrap();
        let docx_ir = preview_file(&json!({ "path": docx_path.to_string_lossy() })).unwrap();
        match docx_ir {
            RenderIr::Markdown { content, toc, .. } => {
                assert!(content.contains("Phase 2 benchmark modules shipped."));
                assert!(content.contains("| Module | Tier |"));
                assert_eq!(toc.len(), 1);
            }
            other => panic!("expected Markdown for DOCX, got {other:?}"),
        }

        // 2. XLSX multi-sheet DataTable IR
        let xlsx_path = tmp.path().join("metrics.xlsx");
        std::fs::write(&xlsx_path, build_minimal_xlsx_bytes()).unwrap();
        let xlsx_ir = preview_file(&json!({ "path": xlsx_path.to_string_lossy() })).unwrap();
        match xlsx_ir {
            RenderIr::DataTable { title, page, .. } => {
                assert!(title.unwrap().contains("Metrics"));
                assert_eq!(page.columns[0].name, "service");
                assert_eq!(page.rows[0][0], json!("api-gateway"));
            }
            other => panic!("expected DataTable for XLSX, got {other:?}"),
        }

        // 3. PPTX slide outline Markdown IR
        let pptx_bytes = build_minimal_pptx_bytes();
        let extracted_ppt = extract_pptx_bytes(&pptx_bytes).unwrap();
        assert!(extracted_ppt.markdown.contains("Kova Architecture Deck"));
        assert!(extracted_ppt
            .markdown
            .contains("Zero Domain Logic Microkernel"));

        // 4. PDF SafeHtml bridge + lopdf text extraction
        let pdf_path = tmp.path().join("spec.pdf");
        let pdf_bytes = build_minimal_pdf_bytes("Kova PDF Hello World");
        std::fs::write(&pdf_path, &pdf_bytes).unwrap();
        let pdf_ir = preview_file(&json!({ "path": pdf_path.to_string_lossy() })).unwrap();
        match pdf_ir {
            RenderIr::SafeHtml {
                preview_url, mime, ..
            } => {
                assert!(preview_url.starts_with("kova-bridge://"));
                assert_eq!(mime, "application/pdf");
            }
            other => panic!("expected SafeHtml for PDF, got {other:?}"),
        }
        let pdf_txt = extract_pdf_summary_bytes(&pdf_bytes).unwrap();
        assert_eq!(pdf_txt["pageCount"], 1);
        assert!(pdf_txt["summaryText"]
            .as_str()
            .unwrap()
            .contains("Kova PDF Hello World"));

        // 5. HTML returns SafeHtml bridge reference (never raw unsandboxed inline HTML)
        let html_path = tmp.path().join("report.html");
        std::fs::write(&html_path, "<h1>Report</h1><script>alert(1)</script>").unwrap();
        let html_ir = preview_file(&json!({ "path": html_path.to_string_lossy() })).unwrap();
        match html_ir {
            RenderIr::SafeHtml {
                preview_url, mime, ..
            } => {
                assert!(preview_url.starts_with("kova-bridge://"));
                assert!(mime.contains("text/html"));
            }
            other => panic!("expected SafeHtml for HTML, got {other:?}"),
        }
    }

    #[test]
    fn transpile_openapi_and_sql_to_docx_md_html_and_enforce_overwrite_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let openapi_path = tmp.path().join("openapi.json");
        std::fs::write(
            &openapi_path,
            json!({
                "openapi": "3.0.3",
                "info": { "title": "Orders API", "version": "2.1.0", "description": "Order service spec" },
                "paths": {
                    "/orders": {
                        "get": { "summary": "List orders", "responses": { "200": { "description": "OK" } } },
                        "post": { "summary": "Create order", "responses": { "201": { "description": "Created" } } }
                    }
                },
                "components": {
                    "schemas": {
                        "Order": {
                            "required": ["id"],
                            "properties": {
                                "id": { "type": "string", "description": "Unique ID" },
                                "total": { "type": "number" }
                            }
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let docx_out = tmp.path().join("orders-api.docx");
        let md_out = tmp.path().join("orders-api.md");
        let html_out = tmp.path().join("orders-api.html");

        transpile_file(&openapi_path, &docx_out, None, "docx", None, false).unwrap();
        transpile_file(&openapi_path, &md_out, None, "md", None, false).unwrap();
        transpile_file(&openapi_path, &html_out, None, "html", None, false).unwrap();

        // Generated DOCX MUST be re-parseable by our own DOCX reader!
        let parsed_back = extract_docx_bytes(&std::fs::read(&docx_out).unwrap()).unwrap();
        assert!(parsed_back.markdown.contains("Orders API (v2.1.0)"));
        assert!(parsed_back.markdown.contains("/orders"));
        assert!(std::fs::read_to_string(&md_out)
            .unwrap()
            .contains("List orders"));
        assert!(std::fs::read_to_string(&html_out)
            .unwrap()
            .contains("<table>"));

        // Overwrite guard MUST refuse replacing existing file when `overwrite == false`!
        let conflict =
            transpile_file(&openapi_path, &docx_out, None, "docx", None, false).unwrap_err();
        assert_eq!(conflict.code, RpcErrorCode::Conflict);
        // Succeeds when `overwrite == true`.
        transpile_file(&openapi_path, &docx_out, None, "docx", None, true).unwrap();

        // SQL DDL -> Markdown + JSON <-> YAML <-> TOML <-> CSV interchange
        let sql_path = tmp.path().join("schema.sql");
        std::fs::write(
            &sql_path,
            "CREATE TABLE users (\n  id INTEGER PRIMARY KEY,\n  email TEXT NOT NULL UNIQUE\n);\n",
        )
        .unwrap();
        let sql_md = tmp.path().join("schema.md");
        transpile_file(&sql_path, &sql_md, None, "md", None, false).unwrap();
        let sql_md_text = std::fs::read_to_string(&sql_md).unwrap();
        assert!(sql_md_text.contains("Table `users`"));
        assert!(sql_md_text.contains("email"));

        let csv_path = tmp.path().join("items.csv");
        std::fs::write(&csv_path, "id,name\n1,alpha\n2,beta\n").unwrap();
        let yaml_out = tmp.path().join("items.yaml");
        let json_out = tmp.path().join("items.json");
        let toml_out = tmp.path().join("items.toml");
        transpile_file(&csv_path, &yaml_out, None, "yaml", None, false).unwrap();
        transpile_file(&yaml_out, &json_out, None, "json", None, false).unwrap();
        transpile_file(&json_out, &toml_out, None, "toml", None, false).unwrap();
        assert!(std::fs::read_to_string(&toml_out)
            .unwrap()
            .contains("alpha"));
    }

    #[test]
    fn structured_json_and_docx_polymorphic_diffs() {
        let tmp = tempfile::tempdir().unwrap();
        let d1 = tmp.path().join("v1.docx");
        let d2 = tmp.path().join("v2.docx");
        std::fs::write(
            &d1,
            write_docx_bytes(
                "Policy",
                &[
                    DocBlock::Heading {
                        level: 1,
                        text: "Policy".into(),
                    },
                    DocBlock::Paragraph("Retention: 30 days".into()),
                ],
            )
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            &d2,
            write_docx_bytes(
                "Policy",
                &[
                    DocBlock::Heading {
                        level: 1,
                        text: "Policy".into(),
                    },
                    DocBlock::Paragraph("Retention: 90 days".into()),
                ],
            )
            .unwrap(),
        )
        .unwrap();

        let ir = diff_documents(&json!({
            "left": { "path": d1.to_string_lossy() },
            "right": { "path": d2.to_string_lossy() },
            "ext": "docx"
        }))
        .unwrap();
        match ir {
            RenderIr::DiffView {
                structured_changes,
                hunks,
                ..
            } => {
                assert_eq!(structured_changes.len(), 1);
                assert_eq!(structured_changes[0].change, "modified");
                assert!(!hunks.is_empty());
            }
            other => panic!("expected DiffView, got {other:?}"),
        }

        let json_ir = diff_documents(&json!({
            "left": { "content": "{\"port\": 3000, \"debug\": true}", "label": "v1.json" },
            "right": { "content": "{\"port\": 8080, \"debug\": true, \"tls\": true}", "label": "v2.json" },
            "ext": "json"
        }))
        .unwrap();
        match json_ir {
            RenderIr::DiffView {
                structured_changes, ..
            } => {
                assert!(structured_changes
                    .iter()
                    .any(|c| c.path == "$.port" && c.change == "modified"));
                assert!(structured_changes
                    .iter()
                    .any(|c| c.path == "$.tls" && c.change == "added"));
            }
            other => panic!("expected DiffView, got {other:?}"),
        }
    }
}
