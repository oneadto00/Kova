pub mod detect;
pub mod diff;
pub mod extract;
pub mod http_bridge;

pub use detect::{detect_file, detect_from_name_and_head, is_document_or_structured_path, mime_for_extension, DetectedFile, FileCategory};
pub use diff::{
    diff_files, diff_git_file, DiffLineItem, DiffResponse, InlineDiffSegment, StructuredDiffItem,
};
pub use extract::{
    extract_canonical_for_diff, preview_path, ArchiveEntry, ElfSection, ElfSymbol, HeadingItem,
    HexLine, IocPin, PresentationSlide, PreviewOptions, PreviewPayload, PreviewResponse,
    SpreadsheetSheet, SqliteTableInfo,
};
pub use http_bridge::PreviewHttpBridge;
