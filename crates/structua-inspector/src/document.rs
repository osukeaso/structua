//! Read-only COS/page-stream diagnostics for the initial compiler foundation.
//! Content stream failures remain visible, including unsupported tagging or inline images.
use std::{collections::BTreeSet, fmt::Write};

use lopdf::{Document, Object, ObjectId, Stream};

use crate::{
    form_graph::{XObjectKind, inspect_page_forms},
    marked_scope::{Coverage, audit_page},
    path_vm::{VmError, execute},
    rewrite::RewriteError,
    syntax::{array_elements, dictionary_entries, parse_operations},
};

const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
const MAX_PAGE_CONTENT: usize = 64 * 1024 * 1024;
const MAX_TREE_DEPTH: usize = 128;
const MAX_PAGE_COUNT: usize = 10_000;

#[derive(Debug)]
pub struct PageInspection {
    pub page: usize,
    pub object: ObjectId,
    pub content_bytes: Option<usize>,
    pub operations: Option<usize>,
    pub paint_operations: Option<usize>,
    pub preclip_path_bounds: Option<usize>,
    pub syntax_issue: Option<String>,
    pub paint_analysis_issue: Option<String>,
    pub marked_counts: Option<[usize; 7]>,
    pub marked_audit_error: Option<String>,
    pub xobject_counts: Option<[usize; 2]>,
    pub form_graph_error: Option<String>,
}

#[derive(Debug)]
pub struct DocumentInspection {
    pub pages: Vec<PageInspection>,
}

impl DocumentInspection {
    /// Stable line-oriented output shared by the native and WebAssembly entry points.
    pub fn as_tsv(&self) -> String {
        let mut result = String::from(
            "page\tobject\tcontent_bytes\toperations\tpaint_operations\tpreclip_path_bounds\tsyntax_issue\tpaint_analysis_issue\tmarked_scopes\tmarked_mcid_paints\tmarked_artifact_paints\tmarked_unresolved_paints\tmarked_unmarked_paints\tmarked_conflict_paints\tmarked_audit_issues\tmarked_audit_error\tform_invocations\timage_invocations\tform_graph_error\n",
        );
        for row in &self.pages {
            write!(
                result,
                "{}\t{}:{}\t{}\t{}\t{}\t{}\t{}\t{}",
                row.page,
                row.object.0,
                row.object.1,
                display_count(row.content_bytes),
                display_count(row.operations),
                display_count(row.paint_operations),
                display_count(row.preclip_path_bounds),
                escape(row.syntax_issue.as_deref().unwrap_or("")),
                escape(row.paint_analysis_issue.as_deref().unwrap_or(""))
            )
            .expect("writing a String cannot fail");
            for index in 0..7 {
                write!(
                    result,
                    "\t{}",
                    display_count(row.marked_counts.map(|counts| counts[index]))
                )
                .expect("writing a String cannot fail");
            }
            write!(
                result,
                "\t{}",
                escape(row.marked_audit_error.as_deref().unwrap_or(""))
            )
            .expect("writing a String cannot fail");
            for index in 0..2 {
                write!(
                    result,
                    "\t{}",
                    display_count(row.xobject_counts.map(|counts| counts[index]))
                )
                .expect("writing a String cannot fail");
            }
            writeln!(
                result,
                "\t{}",
                escape(row.form_graph_error.as_deref().unwrap_or(""))
            )
            .expect("writing a String cannot fail");
        }
        result
    }
}

fn display_count(value: Option<usize>) -> String {
    value.map(|count| count.to_string()).unwrap_or_default()
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn failure(error: lopdf::Error) -> String {
    error.to_string()
}

fn dereference<'a>(doc: &'a Document, value: &'a Object) -> Result<&'a Object, String> {
    let mut current = value;
    let mut visited = BTreeSet::new();
    while let Object::Reference(id) = current {
        if visited.len() >= MAX_TREE_DEPTH || !visited.insert(*id) {
            return Err("cyclic or excessively deep indirect reference".into());
        }
        current = doc
            .objects
            .get(id)
            .ok_or_else(|| format!("missing object {id:?}"))?;
    }
    Ok(current)
}

fn traverse_pages(
    doc: &Document,
    id: ObjectId,
    depth: usize,
    seen: &mut BTreeSet<ObjectId>,
    pages: &mut Vec<ObjectId>,
) -> Result<(), String> {
    if depth > MAX_TREE_DEPTH || !seen.insert(id) {
        return Err(format!(
            "cyclic, repeated or excessively deep page tree node {id:?}"
        ));
    }
    let node = doc
        .objects
        .get(&id)
        .ok_or_else(|| format!("missing page tree node {id:?}"))?;
    let dict = node.as_dict().map_err(failure)?;
    let kind = dereference(doc, dict.get(b"Type").map_err(failure)?)?
        .as_name()
        .map_err(failure)?;
    match kind {
        b"Page" => {
            if pages.len() == MAX_PAGE_COUNT {
                return Err("page count exceeds diagnostic limit".into());
            }
            pages.push(id);
        }
        b"Pages" => {
            let declared = dereference(doc, dict.get(b"Count").map_err(failure)?)?
                .as_i64()
                .map_err(failure)?;
            let children = dereference(doc, dict.get(b"Kids").map_err(failure)?)?
                .as_array()
                .map_err(failure)?;
            let before = pages.len();
            for child in children {
                traverse_pages(
                    doc,
                    child.as_reference().map_err(failure)?,
                    depth + 1,
                    seen,
                    pages,
                )?;
            }
            if declared != (pages.len() - before) as i64 {
                return Err(format!("page count mismatch in tree node {id:?}"));
            }
        }
        _ => return Err(format!("invalid page tree node type {id:?}")),
    }
    Ok(())
}

pub(crate) fn page_ids(doc: &Document) -> Result<Vec<ObjectId>, String> {
    let root = doc
        .catalog()
        .map_err(failure)?
        .get(b"Pages")
        .map_err(failure)?
        .as_reference()
        .map_err(failure)?;
    let mut pages = Vec::new();
    traverse_pages(doc, root, 0, &mut BTreeSet::new(), &mut pages)?;
    if pages.is_empty() {
        return Err("document has no pages".into());
    }
    Ok(pages)
}

/// Count the actual page-tree leaves, requiring every declared count to agree.
pub fn page_count(input: &[u8]) -> Result<usize, String> {
    if input.len() > MAX_FILE_BYTES {
        return Err("input exceeds diagnostic file limit".into());
    }
    let doc = Document::load_mem(input).map_err(failure)?;
    if doc.is_encrypted() {
        return Err("encrypted PDF is outside the diagnostic subset".into());
    }
    Ok(page_ids(&doc)?.len())
}

fn decode_stream(stream: &Stream, remaining: usize) -> Result<Vec<u8>, String> {
    if [b"F".as_slice(), b"FFilter", b"FDecodeParms"]
        .iter()
        .any(|key| stream.dict.has(key))
    {
        return Err("external-file page stream is outside the local decoder".into());
    }
    // The library's page-content helper may silently fall back to compressed bytes.
    // Explicitly check the filter and propagate decompression errors instead.
    if stream.dict.has(b"Filter") {
        stream.filters().map_err(failure)?;
    }
    let decoded = stream
        .decompressed_content_with_limit(remaining)
        .map_err(failure)?;
    if decoded.len() > remaining {
        return Err("page content exceeds diagnostic limit".into());
    }
    Ok(decoded)
}

// ISO 32000-1:2008 Table 30, Contents: concatenate in order, cuts between
// lexical tokens (7.2). A complete operation is not required in each part.
// PDFium CPDF_ContentParser::PrepareContent inserts a space per array member.
// Prove such spacing would be trivia without actually injecting any bytes.
// Inspect only lexical gaps containing cuts. Strings, names, numbers, words,
// << and >>, and the entire binary BI...EI construct are indivisible here.
struct Cuts<'a> {
    input: &'a [u8],
    pending: &'a [usize],
    end: usize,
}

impl Cuts<'_> {
    fn gap(&mut self, to: usize) -> Result<(), String> {
        let mut pos = self.end;
        let mut comment = false;
        while let Some((&cut, rest)) = self.pending.split_first() {
            if cut > to {
                break;
            }
            for &byte in self.input.get(pos..cut).ok_or("invalid lexical span")? {
                match byte {
                    b'\n' | b'\r' => comment = false,
                    b'%' => comment = true,
                    0 | 9 | 12 | 32 => (),
                    _ if comment => (),
                    _ => return Err("unexpected non-trivia byte at stream boundary".into()),
                }
            }
            if comment {
                return Err(format!(
                    "unsafe Contents array boundary inside comment at byte {cut}"
                ));
            }
            self.pending = rest;
            pos = cut;
        }
        Ok(())
    }

    fn token(&mut self, raw: &[u8], composite: bool) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let start = (raw.as_ptr() as usize)
            .checked_sub(self.input.as_ptr() as usize)
            .filter(|&s| {
                s >= self.end && s <= self.input.len() && raw.len() <= self.input.len() - s
            })
            .ok_or("non-source token span")?;
        let end = start + raw.len();
        self.gap(start)?;
        let Some(&cut) = self.pending.first() else {
            return Ok(());
        };
        if cut >= end {
            self.end = end;
            return Ok(());
        }
        // The full stream parser has already checked the composite depth.
        if composite && raw.starts_with(b"[") {
            self.token(&raw[..1], false)?;
            for item in array_elements(raw).map_err(|e| format!("array boundary: {e:?}"))? {
                self.token(item, true)?;
            }
            self.token(&raw[raw.len() - 1..], false)
        } else if composite && raw.starts_with(b"<<") {
            self.token(&raw[..2], false)?;
            for (key, value) in
                dictionary_entries(raw).map_err(|e| format!("dictionary boundary: {e:?}"))?
            {
                self.token(key, false)?;
                self.token(value, true)?;
            }
            self.token(&raw[raw.len() - 2..], false)
        } else {
            Err(format!(
                "unsafe Contents array boundary inside token or inline image at byte {cut}"
            ))
        }
    }
}

fn check_cuts(input: &[u8], cuts: &[usize]) -> Result<(), String> {
    if cuts.is_empty() {
        return Ok(());
    }
    let mut guard = Cuts {
        input,
        pending: cuts,
        end: 0,
    };
    for op in parse_operations(input).map_err(|e| format!("unsafe Contents syntax: {e:?}"))? {
        if guard.pending.is_empty() {
            break;
        }
        if op.operator == b"BI" {
            guard.token(&input[op.span], false)?;
        } else {
            for operand in op.operands {
                guard.token(operand, true)?;
            }
            guard.token(op.operator, false)?;
        }
    }
    guard.gap(input.len())?;
    if !guard.pending.is_empty() {
        return Err("invalid stream boundary offset".into());
    }
    Ok(())
}

/// Read decoded page contents; arrays are checked for safe lexical boundaries.
pub(crate) fn page_content(doc: &Document, id: ObjectId) -> Result<Vec<u8>, String> {
    let page = doc.get_dictionary(id).map_err(failure)?;
    if !page.has(b"Contents") {
        return Ok(Vec::new());
    }
    let contents = dereference(doc, page.get(b"Contents").map_err(failure)?)?;
    let mut bytes = Vec::new();
    match contents {
        Object::Stream(stream) => bytes = decode_stream(stream, MAX_PAGE_CONTENT)?,
        Object::Array(streams) => {
            let mut cuts = Vec::new();
            for (index, content) in streams.iter().enumerate() {
                let stream = dereference(doc, content)?.as_stream().map_err(failure)?;
                let decoded = decode_stream(stream, MAX_PAGE_CONTENT - bytes.len())?;
                if index > 0 {
                    cuts.push(bytes.len());
                }
                bytes.extend_from_slice(&decoded);
            }
            check_cuts(&bytes, &cuts)?;
        }
        _ => return Err("page Contents is neither a stream nor an array of streams".into()),
    }
    Ok(bytes)
}

/// Inspects decoded page streams, preserving per-page failures. This includes
/// a syntactic Form invocation graph, but no recursive Form geometry or conformance test.
pub fn inspect_document(input: &[u8]) -> Result<DocumentInspection, String> {
    if input.len() > MAX_FILE_BYTES {
        return Err("input exceeds diagnostic file limit".into());
    }
    let doc = Document::load_mem(input).map_err(failure)?;
    if doc.is_encrypted() {
        return Err("encrypted PDF is outside the initial diagnostic subset".into());
    }
    let mut pages = Vec::new();
    for (index, object) in page_ids(&doc)?.into_iter().enumerate() {
        let mut row = PageInspection {
            page: index + 1,
            object,
            content_bytes: None,
            operations: None,
            paint_operations: None,
            preclip_path_bounds: None,
            syntax_issue: None,
            paint_analysis_issue: None,
            marked_counts: None,
            marked_audit_error: None,
            xobject_counts: None,
            form_graph_error: None,
        };
        match page_content(&doc, object) {
            Err(error) => row.syntax_issue = Some(error),
            Ok(bytes) => {
                row.content_bytes = Some(bytes.len());
                match parse_operations(&bytes) {
                    Err(error) => {
                        row.syntax_issue = Some(format!("byte {}: {}", error.offset, error.message))
                    }
                    Ok(operations) => {
                        row.operations = Some(operations.len());
                        match execute(&bytes) {
                            Ok(paints) => {
                                row.paint_operations = Some(paints.len());
                                row.preclip_path_bounds = Some(
                                    paints
                                        .iter()
                                        .filter(|paint| paint.path_bounds.is_some())
                                        .count(),
                                );
                            }
                            Err(error) => {
                                let index = match &error {
                                    VmError::Grammar(
                                        RewriteError::Unsupported(index)
                                        | RewriteError::InvalidOperands(index)
                                        | RewriteError::InvalidScope(index),
                                    )
                                    | VmError::InvalidNumber(index)
                                    | VmError::UnsupportedTransform(index)
                                    | VmError::UnexpectedOperation(index)
                                    | VmError::Geometry(index, _) => Some(*index),
                                    _ => None,
                                };
                                let operator = index.and_then(|index| operations.get(index));
                                row.paint_analysis_issue = Some(match operator {
                                    Some(op) => format!(
                                        "{error:?}; operator {} at byte {}",
                                        String::from_utf8_lossy(op.operator),
                                        if op.operator == b"BI" {
                                            op.span.start
                                        } else {
                                            op.span.end - op.operator.len()
                                        }
                                    ),
                                    None => format!("{error:?}"),
                                });
                            }
                        }
                        // Separate the existing marked-content audit from the
                        // initial rewrite grammar, which intentionally rejects BDC.
                        match audit_page(&doc, object, &bytes) {
                            Ok(report) => {
                                let mut counts = [0; 7];
                                counts[0] = report.scopes.len();
                                counts[6] = report.issues.len();
                                for paint in report.paints {
                                    counts[match paint.coverage {
                                        Coverage::Mcid(_) => 1,
                                        Coverage::Artifact => 2,
                                        Coverage::Unresolved => 3,
                                        Coverage::Unmarked => 4,
                                        Coverage::Conflict => 5,
                                    }] += 1;
                                }
                                row.marked_counts = Some(counts);
                            }
                            Err(error) => row.marked_audit_error = Some(format!("{error:?}")),
                        }
                    }
                }
            }
        }
        if row.syntax_issue.is_none() {
            match inspect_page_forms(&doc, object) {
                Ok(invocations) => {
                    let forms = invocations
                        .iter()
                        .filter(|invocation| matches!(invocation.kind, XObjectKind::Form { .. }))
                        .count();
                    row.xobject_counts = Some([forms, invocations.len() - forms]);
                }
                Err(error) => row.form_graph_error = Some(format!("{error:?}")),
            }
        }
        pages.push(row);
    }
    Ok(DocumentInspection { pages })
}
