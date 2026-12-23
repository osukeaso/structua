//! Read-only syntactic audit of one decoded content sequence. Operation indices
//! count *all* operators. Marked scopes form a parent-linked forest, so nested
//! spans do not require a stack copy per paint. No markers are removed.
//!
//! Only BDC property lists are resolved. This does not recurse into Do targets,
//! assess visibility, consult the structure tree, or establish PDF/UA validity.
//! Concatenate page streams in document order before auditing. A Form has its
//! own context. Point markers, compatibility blocks and
//! unsupported inline-image encodings yield no successful audit.

use crate::rewrite::{Paint, PaintKind, operands_valid};
use crate::syntax::{Operation, ParseError, decode_name, dictionary_entries, parse_operations};
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Mcid(u32),
    Artifact,
    /// At least one open marker, with neither an MCID nor /Artifact.
    Unresolved,
    Unmarked,
    /// Ambiguous, duplicated or malformed ownership.
    Conflict,
}

#[derive(Debug)]
pub struct MarkedScope {
    /// Original operator indices of BMC/BDC and EMC, inclusive.
    pub open: usize,
    pub close: usize,
    /// Index into Audit.scopes. None denotes a top-level marker.
    pub parent: Option<usize>,
    /// Decoded name without slash. PDF names need not be valid UTF-8.
    pub tag: Vec<u8>,
    /// Decoded BDC resource name, distinct from the marked-content tag.
    pub property_name: Option<Vec<u8>>,
    pub mcid: Option<u32>,
}

#[derive(Debug)]
pub struct PaintAudit {
    pub paint: Paint,
    /// Innermost enclosing marker, an index into Audit.scopes.
    pub scope: Option<usize>,
    pub coverage: Coverage,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Issue {
    /// Opening operation index and raw operand.
    InvalidMcid {
        index: usize,
        value: Vec<u8>,
    },
    DuplicateMcid {
        mcid: u32,
        first: usize,
        repeated: usize,
    },
    ArtifactWithMcid(usize),
    NestedMcids(usize),
}

#[derive(Debug, Default)]
pub struct Audit {
    pub scopes: Vec<MarkedScope>,
    pub paints: Vec<PaintAudit>,
    pub issues: Vec<Issue>,
}

#[derive(Debug)]
pub enum AuditError {
    Syntax(ParseError),
    InvalidMarker(usize),
    InvalidDictionary {
        index: usize,
        error: ParseError,
    },
    UnresolvedPropertyList {
        index: usize,
        name: Vec<u8>,
    },
    InvalidPropertyList {
        index: usize,
        name: Vec<u8>,
        reason: &'static str,
    },
    Unsupported(usize),
    InvalidOperands(usize),
    InvalidScope(usize),
    /// Closing operator with no matching innermost opener.
    Crossing {
        index: usize,
        open: Option<usize>,
    },
    Unclosed(usize),
}

fn parse_id(raw: &[u8]) -> Option<u32> {
    let digits = raw.strip_prefix(b"+").unwrap_or(raw);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = digits.iter().try_fold(0u32, |n, b| {
        n.checked_mul(10)?.checked_add((b - b'0') as u32)
    })?;
    (n <= i32::MAX as u32).then_some(n)
}

type ResolveResult = Result<Option<u32>, AuditError>;

fn start_marker(
    resolve: &mut impl FnMut(usize, &[u8]) -> ResolveResult,
    index: usize,
    op: &Operation<'_>,
    parent: Option<usize>,
    inherited: Coverage,
    issues: &mut Vec<Issue>,
) -> Result<(MarkedScope, Coverage), AuditError> {
    use AuditError::*;
    use Coverage::*;
    let (name, props) = match (op.operator, op.operands.as_slice()) {
        (b"BMC", [name]) => (*name, None),
        (b"BDC", [name, props]) => (*name, Some(*props)),
        _ => return Err(InvalidMarker(index)),
    };
    let tag = decode_name(name).map_err(|_| InvalidMarker(index))?;
    if tag.is_empty() {
        return Err(InvalidMarker(index));
    }
    let mut mcid = None;
    let mut malformed = false;
    let mut property_name = None;
    if let Some(raw) = props {
        if raw.starts_with(b"/") {
            let name = decode_name(raw).map_err(|_| InvalidMarker(index))?;
            if name.is_empty() {
                return Err(InvalidMarker(index));
            }
            mcid = resolve(index, &name)?;
            property_name = Some(name);
        } else {
            if !raw.starts_with(b"<<") {
                return Err(InvalidMarker(index));
            }
            let entries =
                dictionary_entries(raw).map_err(|error| InvalidDictionary { index, error })?;
            for (key, value) in entries {
                if decode_name(key).map_err(|_| InvalidMarker(index))? == b"MCID" {
                    mcid = parse_id(value);
                    if mcid.is_none() {
                        issues.push(Issue::InvalidMcid {
                            index,
                            value: value.to_vec(),
                        });
                        malformed = true;
                    }
                }
            }
        }
    }
    let artifact = tag == b"Artifact";
    let coverage = if (artifact && (mcid.is_some() || matches!(inherited, Mcid(_))))
        || (mcid.is_some() && inherited == Artifact)
    {
        issues.push(Issue::ArtifactWithMcid(index));
        Conflict
    } else if mcid.is_some() && matches!(inherited, Mcid(_)) {
        issues.push(Issue::NestedMcids(index));
        Conflict
    } else if malformed || inherited == Conflict {
        Conflict
    } else if artifact {
        Artifact
    } else if let Some(id) = mcid {
        Mcid(id)
    } else if inherited == Unmarked {
        Unresolved
    } else {
        inherited
    };
    Ok((
        MarkedScope {
            open: index,
            close: index,
            parent,
            tag,
            property_name,
            mcid,
        },
        coverage,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    Graphics,
    Text,
    Marked,
}

/// Abort on unsupported syntax or crossed scopes. Retain inspectable findings
/// for malformed/duplicate MCIDs and ambiguous marker ancestry, even when no
/// paint occurs inside a marker. A successful Result can still contain issues.
pub fn audit(input: &[u8]) -> Result<Audit, AuditError> {
    audit_impl(input, |index, name| {
        Err(AuditError::UnresolvedPropertyList {
            index,
            name: name.to_vec(),
        })
    })
}

// Avoid implicit lookup through unrelated page ancestors. Resources is an
// inherited dictionary as a whole; an existing local dictionary shadows it.
fn page_resources(doc: &Document, mut id: ObjectId) -> Result<Option<&Dictionary>, &'static str> {
    let mut seen = BTreeSet::new();
    loop {
        if !seen.insert(id) || seen.len() > 128 {
            return Err("cyclic or deep resources inheritance");
        }
        let node = doc
            .objects
            .get(&id)
            .ok_or("missing page tree node")?
            .as_dict()
            .map_err(|_| "expected page dictionary")?;
        let kind = resolved(doc, node, b"Type")?
            .as_name()
            .map_err(|_| "missing page tree type")?;
        if (seen.len() == 1 && kind != b"Page") || (seen.len() != 1 && kind != b"Pages") {
            return Err("incorrect page tree type");
        }
        if node.has(b"Resources") {
            return resolved(doc, node, b"Resources")?
                .as_dict()
                .map(Some)
                .map_err(|_| "invalid Resources dictionary");
        }
        if !node.has(b"Parent") {
            return Ok(None);
        }
        id = node
            .get(b"Parent")
            .and_then(Object::as_reference)
            .map_err(|_| "invalid page parent")?;
    }
}

fn resolved<'a>(
    doc: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Result<&'a Object, &'static str> {
    let raw = dict.get(key).map_err(|_| "missing dictionary key")?;
    doc.dereference(raw)
        .map(|(_, obj)| obj)
        .map_err(|_| "dangling or cyclic property reference")
}

fn audit_resources<'a>(
    doc: &'a Document,
    input: &[u8],
    resources: impl FnOnce() -> Result<Option<&'a Dictionary>, &'static str>,
) -> Result<Audit, AuditError> {
    // Lazy resolution avoids depending on resources in streams without names.
    let properties = std::cell::LazyCell::new(|| {
        let Some(resources) = resources()? else {
            return Ok(None);
        };
        if !resources.has(b"Properties") {
            return Ok(None);
        }
        resolved(doc, resources, b"Properties")?
            .as_dict()
            .map(Some)
            .map_err(|_| "invalid Properties dictionary")
    });
    audit_impl(input, |index, name| {
        let invalid = |reason| AuditError::InvalidPropertyList {
            index,
            name: name.to_vec(),
            reason,
        };
        let missing = || AuditError::UnresolvedPropertyList {
            index,
            name: name.to_vec(),
        };
        let props = (*properties).map_err(invalid)?.ok_or_else(missing)?;
        if !props.has(name) {
            return Err(missing());
        }
        let d = resolved(doc, props, name)
            .map_err(invalid)?
            .as_dict()
            .map_err(|_| invalid("expected property-list dictionary"))?;
        if !d.has(b"MCID") {
            return Ok(None);
        }
        let id = resolved(doc, d, b"MCID")
            .map_err(invalid)?
            .as_i64()
            .map_err(|_| invalid("non-integer property MCID"))?;
        if !(0..=i32::MAX as i64).contains(&id) {
            return Err(invalid("property MCID out of range"));
        }
        Ok(Some(id as u32))
    })
}

/// Resolve named BDC properties using the nearest page Resources dictionary.
/// Repeated MCIDs, even across inline and named dictionaries, are conflicts.
/// A property dictionary without MCID supplies no owner. Its metadata or
/// optional-content state is not interpreted. Raw duplicate resource keys
/// cannot be recovered from lopdf's already-decoded dictionary representation.
pub fn audit_page(doc: &Document, page: ObjectId, input: &[u8]) -> Result<Audit, AuditError> {
    audit_resources(doc, input, || page_resources(doc, page))
}

/// Audit one local content sequence with explicitly selected resources, e.g.
/// the dictionary of a Form XObject. No automatic page fallback or recursion.
pub fn audit_with_resources(
    doc: &Document,
    resources: &Dictionary,
    input: &[u8],
) -> Result<Audit, AuditError> {
    audit_resources(doc, input, || Ok(Some(resources)))
}

fn audit_impl(
    input: &[u8],
    mut resolve: impl FnMut(usize, &[u8]) -> ResolveResult,
) -> Result<Audit, AuditError> {
    use AuditError::*;
    let mut report = Audit::default();
    let mut stack: Vec<(Frame, usize)> = Vec::new();
    let mut owners = Vec::new();
    let mut current: Option<usize> = None;
    let mut ids = BTreeMap::new();
    let mut duplicates = BTreeSet::new();
    let mut text = false;
    let mut path: Option<(usize, usize)> = None;
    let mut clip = false;
    for (index, op) in parse_operations(input)
        .map_err(Syntax)?
        .into_iter()
        .enumerate()
    {
        let operator = op.operator;
        let inherited = current.map_or(Coverage::Unmarked, |s| owners[s]);
        if matches!(operator, b"BMC" | b"BDC" | b"EMC") && path.is_some() {
            return Err(InvalidScope(index));
        }
        if matches!(operator, b"BMC" | b"BDC") {
            let (scope, coverage) = start_marker(
                &mut resolve,
                index,
                &op,
                current,
                inherited,
                &mut report.issues,
            )?;
            if let Some(mcid) = scope.mcid {
                let first = *ids.entry(mcid).or_insert(index);
                if first != index {
                    duplicates.insert(mcid);
                    report.issues.push(Issue::DuplicateMcid {
                        mcid,
                        first,
                        repeated: index,
                    });
                }
            }
            current = Some(report.scopes.len());
            report.scopes.push(scope);
            owners.push(coverage);
            stack.push((Frame::Marked, index));
            continue;
        }
        if operator == b"EMC" {
            if !op.operands.is_empty() {
                return Err(InvalidMarker(index));
            }
        } else if !operands_valid(operator, &op.operands) {
            return Err(if matches!(operator, b"q" | b"Q" | b"BT" | b"ET") {
                InvalidOperands(index)
            } else {
                Unsupported(index)
            });
        }

        let mut span = op.span;
        let kind = match operator {
            b"m" | b"re" if !text && !clip => {
                path.get_or_insert((index, span.start));
                continue;
            }
            b"l" | b"c" | b"v" | b"y" | b"h" if path.is_some() && !clip => continue,
            b"W" | b"W*" if path.is_some() && !clip => {
                clip = true;
                continue;
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" if !text => {
                clip = false;
                let start = path.take();
                if operator == b"n" {
                    continue;
                }
                span.start = start.ok_or(InvalidScope(index))?.1;
                PaintKind::Path
            }
            _ if path.is_some() => return Err(InvalidScope(index)),
            b"q" | b"BT" if !text => {
                text = operator == b"BT";
                stack.push((if text { Frame::Text } else { Frame::Graphics }, index));
                continue;
            }
            b"Q" | b"ET" | b"EMC" => {
                let expected = match operator {
                    b"Q" => Frame::Graphics,
                    b"ET" => Frame::Text,
                    _ => Frame::Marked,
                };
                let found = stack.pop();
                if found.map(|v| v.0) != Some(expected) {
                    return Err(Crossing {
                        index,
                        open: found.map(|v| v.1),
                    });
                }
                match expected {
                    Frame::Text => text = false,
                    Frame::Graphics => (),
                    Frame::Marked => {
                        let scope = &mut report.scopes[current.ok_or(InvalidScope(index))?];
                        scope.close = index;
                        current = scope.parent;
                    }
                }
                continue;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" if text => PaintKind::Text,
            b"Do" if !text => PaintKind::XObject,
            b"BI" if !text => PaintKind::InlineImage,
            b"sh" if !text => PaintKind::Shading,
            b"Td" | b"TD" | b"Tm" | b"T*" if text => continue,
            b"cm" if !text => continue,
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"gs" | b"CS" | b"cs" | b"SC"
            | b"sc" | b"SCN" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"Tc"
            | b"Tw" | b"Tz" | b"TL" | b"Tf" | b"Tr" | b"Ts" => continue,
            _ => return Err(InvalidScope(index)),
        };
        report.paints.push(PaintAudit {
            paint: Paint { index, span, kind },
            scope: current,
            coverage: inherited,
        });
    }
    if let Some((index, _)) = path {
        return Err(Unclosed(index));
    }
    if let Some((_, index)) = stack.pop() {
        return Err(Unclosed(index));
    }
    for p in &mut report.paints {
        if matches!(p.coverage, Coverage::Mcid(id) if duplicates.contains(&id)) {
            p.coverage = Coverage::Conflict;
        }
    }
    Ok(report)
}
