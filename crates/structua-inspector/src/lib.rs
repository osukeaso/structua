pub mod document;
mod form_graph;
mod geometry;
mod marked_scope;
mod path_vm;
mod rewrite;
mod syntax;
mod text_state;

use serde_json::{Value, json};

pub const SCOPE: &str = "Local PDF page-stream diagnostics; independent PDF/UA machine checks and human accessibility review are still required.";

pub fn diagnostic_json(source: &[u8]) -> Result<Value, String> {
    let inspection = document::inspect_document(source)?;
    let mut pages = Vec::with_capacity(inspection.pages.len());
    let mut pages_with_findings = 0usize;
    let mut pages_unmeasured = 0usize;
    for page in inspection.pages {
        let marked = page.marked_counts;
        let finding = page.syntax_issue.is_some()
            || page.paint_analysis_issue.is_some()
            || page.marked_audit_error.is_some()
            || page.form_graph_error.is_some()
            || marked.is_some_and(|m| m[3] != 0 || m[4] != 0 || m[5] != 0 || m[6] != 0);
        let unmeasured = marked.is_none() || page.paint_operations.is_none();
        pages_with_findings += usize::from(finding);
        pages_unmeasured += usize::from(unmeasured);
        pages.push(json!({
            "page": page.page,
            "object": [page.object.0, page.object.1],
            "contentBytes": page.content_bytes,
            "operations": page.operations,
            "paintOperations": page.paint_operations,
            "syntaxIssue": page.syntax_issue,
            "paintAnalysisIssue": page.paint_analysis_issue,
            "markedAuditError": page.marked_audit_error,
            "formGraphError": page.form_graph_error,
            "marked": marked.map(|m| json!({"scopes":m[0], "mcid":m[1], "artifact":m[2], "unresolved":m[3], "unmarked":m[4], "conflict":m[5], "issues":m[6]})),
            "xobjects": page.xobject_counts.map(|x| json!({"forms":x[0],"images":x[1]})),
            "findings": finding,
            "unmeasured": unmeasured
        }));
    }
    Ok(json!({
        "schema": "structua-inspection/1",
        "version": env!("CARGO_PKG_VERSION"),
        "scope": SCOPE,
        "conformance": "not_determined",
        "pageCount": pages.len(),
        "pagesWithFindings": pages_with_findings,
        "pagesUnmeasured": pages_unmeasured,
        "pages": pages
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_input_fails() {
        assert!(diagnostic_json(b"not a PDF").is_err());
    }

    #[test]
    fn unmarked_syntax_is_reported_without_conformance_claim() {
        use lopdf::{Document, Object, Stream, dictionary};
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let content = doc.add_object(Stream::new(dictionary! {}, b"0 0 10 10 re f".to_vec()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()]
        });
        doc.objects.insert(pages, Object::Dictionary(dictionary! {"Type"=>"Pages", "Kids"=>vec![page.into()], "Count"=>1}));
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog", "Pages"=>pages});
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        let report = diagnostic_json(&bytes).unwrap();
        assert_eq!(report["pageCount"], 1);
        assert_eq!(report["conformance"], "not_determined");
        assert_eq!(report["pages"][0]["marked"]["unmarked"], 1);
        assert_eq!(report["pagesWithFindings"], 1);
    }
}
