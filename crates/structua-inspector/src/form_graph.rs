//! Read-only syntactic Do traversal in invocation order (preorder).
//! Other operators, including marked content, are opaque. No graphics state,
//! page transform, visibility, optional content, masks, patterns, image data
//! or glyph programs are evaluated. A Form's local BBox is not a painted bound.
//! Inline images with proven boundaries are opaque here; unsupported encodings fail syntax parsing.

use crate::{
    document::page_content,
    geometry::Matrix,
    syntax::{ParseError, decode_name, parse_operations},
};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::BTreeSet;

const MAX_DEPTH: usize = 32;
const MAX_INVOCATIONS: usize = 100_000;
const MAX_DECODED: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ancestor {
    pub index: usize,
    pub object_id: ObjectId,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum XObjectKind {
    Image,
    Form { matrix: Matrix, bbox: [f64; 4] },
}

#[derive(Debug, PartialEq)]
pub struct Invocation {
    /// Zero-based operation index in the caller's content.
    pub index: usize,
    pub object_id: ObjectId,
    /// Decoded resource name without the leading slash.
    pub name: Vec<u8>,
    /// Outermost first. Empty when the caller is the page.
    pub path: Vec<Ancestor>,
    pub kind: XObjectKind,
}

#[derive(Debug)]
pub enum FormError {
    Pdf(lopdf::Error),
    Page(String),
    Syntax {
        caller: ObjectId,
        error: ParseError,
    },
    InvalidDo {
        caller: ObjectId,
        index: usize,
    },
    MissingResource {
        caller: ObjectId,
        index: usize,
        name: Vec<u8>,
    },
    Invalid(&'static str),
    UnsupportedSubtype(ObjectId),
    Cycle(ObjectId),
    DepthLimit,
    InvocationLimit,
    DecodeLimit,
}

impl From<lopdf::Error> for FormError {
    fn from(e: lopdf::Error) -> Self {
        match e {
            lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. }) => {
                Self::DecodeLimit
            }
            other => Self::Pdf(other),
        }
    }
}

type Result<T> = std::result::Result<T, FormError>;

fn value<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Result<&'a Object> {
    Ok(doc.dereference(dict.get(key)?)?.1)
}

pub(crate) fn page_resources(doc: &Document, mut id: ObjectId) -> Result<Option<&Dictionary>> {
    let mut seen = BTreeSet::new();
    loop {
        if !seen.insert(id) {
            return Err(FormError::Cycle(id));
        }
        if seen.len() > 128 {
            return Err(FormError::DepthLimit);
        }
        let dict = doc.get_dictionary(id)?;
        let expected: &[u8] = if seen.len() == 1 { b"Page" } else { b"Pages" };
        if value(doc, dict, b"Type")?.as_name()? != expected {
            return Err(FormError::Invalid("page tree type"));
        }
        if dict.has(b"Resources") {
            return Ok(Some(value(doc, dict, b"Resources")?.as_dict()?));
        }
        if !dict.has(b"Parent") {
            return Ok(None);
        }
        id = dict.get(b"Parent")?.as_reference()?;
    }
}

fn numbers<const N: usize>(doc: &Document, object: &Object) -> Result<[f64; N]> {
    let array = object.as_array()?;
    if array.len() != N {
        return Err(FormError::Invalid("Form number array length"));
    }
    let mut numbers = [0.; N];
    for (out, item) in numbers.iter_mut().zip(array) {
        *out = match doc.dereference(item)?.1 {
            Object::Integer(n) => *n as f64,
            Object::Real(n) if n.is_finite() => *n,
            _ => return Err(FormError::Invalid("Form number")),
        };
    }
    Ok(numbers)
}

pub(crate) fn decode(stream: &Stream, remaining: &mut usize) -> Result<Vec<u8>> {
    if [b"F".as_slice(),b"FFilter",b"FDecodeParms"].iter().any(|key| stream.dict.has(key)) {
        return Err(FormError::Invalid("external content unsupported"));
    }
    if stream.dict.has(b"Filter") && stream.filters()?.is_empty() {
        return Err(FormError::Invalid("empty content filter list"));
    }
    let bytes = stream.decompressed_content_with_limit(*remaining)?;
    *remaining = remaining
        .checked_sub(bytes.len())
        .ok_or(FormError::DecodeLimit)?;
    Ok(bytes)
}

fn page_bytes(doc: &Document, id: ObjectId, remaining: &mut usize) -> Result<Vec<u8>> {
    let bytes = page_content(doc,id).map_err(FormError::Page)?;
    *remaining = remaining.checked_sub(bytes.len()).ok_or(FormError::DecodeLimit)?;
    Ok(bytes)
}

struct Walk<'a> {
    doc: &'a Document,
    path: Vec<Ancestor>,
    calls: Vec<Invocation>,
    remaining: usize,
}

impl<'a> Walk<'a> {
    fn visit(
        &mut self,
        caller: ObjectId,
        resources: Option<&'a Dictionary>,
        bytes: &[u8],
    ) -> Result<()> {
        let ops = parse_operations(bytes).map_err(|error| FormError::Syntax { caller, error })?;
        for (index, op) in ops.into_iter().enumerate() {
            if op.operator != b"Do" {
                continue;
            }
            if self.calls.len() >= MAX_INVOCATIONS {
                return Err(FormError::InvocationLimit);
            }
            let invalid = || FormError::InvalidDo { caller, index };
            let [raw] = op.operands.as_slice() else {
                return Err(invalid());
            };
            let name = decode_name(raw).map_err(|_| invalid())?;
            let missing = || FormError::MissingResource {
                caller,
                index,
                name: name.clone(),
            };
            let res = resources.ok_or_else(missing)?;
            if !res.has(b"XObject") {
                return Err(missing());
            }
            let objects = value(self.doc, res, b"XObject")?.as_dict()?;
            let target = objects.get(&name).map_err(|_| missing())?;
            let (id, obj) = self.doc.dereference(target)?;
            let object_id = id.ok_or(FormError::Invalid("direct XObject stream"))?;
            let stream = obj.as_stream()?;
            let dict = &stream.dict;
            let kind = match value(self.doc, dict, b"Subtype")?.as_name()? {
                b"Image" => XObjectKind::Image,
                b"Form" => {
                    let matrix = if dict.has(b"Matrix") {
                        Matrix(numbers(self.doc, value(self.doc, dict, b"Matrix")?)?)
                    } else {
                        Matrix::IDENTITY
                    };
                    let bbox = numbers(self.doc, value(self.doc, dict, b"BBox")?)?;
                    XObjectKind::Form { matrix, bbox }
                }
                _ => return Err(FormError::UnsupportedSubtype(object_id)),
            };
            self.calls.push(Invocation {
                index,
                object_id,
                name,
                path: self.path.clone(),
                kind,
            });
            if matches!(kind, XObjectKind::Form { .. }) {
                if self.path.iter().any(|p| p.object_id == object_id) {
                    return Err(FormError::Cycle(object_id));
                }
                if self.path.len() >= MAX_DEPTH {
                    return Err(FormError::DepthLimit);
                }
                // A present local dictionary replaces the entire caller scope.
                let local = if dict.has(b"Resources") {
                    Some(value(self.doc, dict, b"Resources")?.as_dict()?)
                } else {
                    resources
                };
                let content = decode(stream, &mut self.remaining)?;
                self.path.push(Ancestor { index, object_id });
                self.visit(object_id, local, &content)?;
                self.path.pop();
            }
        }
        Ok(())
    }
}

/// Inspect one page. Repeated calls count separately toward the cumulative
/// 64 MiB decoded-content budget, 100,000 invocations and 32 nested Forms.
/// The budget excludes images, which are identified but never decompressed.
pub fn inspect_page_forms(doc: &Document, page_id: ObjectId) -> Result<Vec<Invocation>> {
    let resources = page_resources(doc, page_id)?;
    let mut walk = Walk {
        doc,
        path: Vec::new(),
        calls: Vec::new(),
        remaining: MAX_DECODED,
    };
    let bytes = page_bytes(doc, page_id, &mut walk.remaining)?;
    walk.visit(page_id, resources, &bytes)?;
    Ok(walk.calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn page(doc: &mut Document, objects: Dictionary, code: &[u8]) -> ObjectId {
        let xobjects = doc.add_object(objects);
        let resources = doc.add_object(dictionary! {"XObject"=>xobjects});
        let parent = doc.add_object(dictionary! {"Type"=>"Pages","Resources"=>resources});
        let a = doc.add_object(Stream::new(
            dictionary! {},
            b"/Span <</MCID 3>> BDC\n".to_vec(),
        ));
        let b = doc.add_object(Stream::new(dictionary! {}, code.to_vec()));
        let c = doc.add_object(Stream::new(dictionary! {}, b"\nEMC".to_vec()));
        let contents = doc.add_object(Object::Array(vec![a.into(), b.into(), c.into()]));
        doc.add_object(dictionary! {"Type"=>"Page","Parent"=>parent,"Contents"=>contents})
    }

    fn form(code: &[u8]) -> Stream {
        Stream::new(
            dictionary! {"Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),10.into(),12.into()]},
            code.to_vec(),
        )
    }

    fn image(doc: &mut Document) -> ObjectId {
        doc.add_object(Stream::new(
            dictionary! {"Subtype"=>"Image","Filter"=>"DCTDecode"},
            vec![0xff],
        ))
    }

    #[test]
    fn nested_local_shadowing_repeated_calls_and_escaped_names() -> Result<()> {
        let mut doc = Document::new();
        let a = image(&mut doc);
        let b = image(&mut doc);
        let inner = doc.add_object(form(b"/Im Do"));
        let mut outer = form(b"q /N Do Q");
        let component = doc.add_object(Object::Real(2.5));
        let matrix = doc.add_object(Object::Array(vec![
            component.into(),
            0.into(),
            0.into(),
            1.into(),
            3.into(),
            4.into(),
        ]));
        outer.dict.set("Matrix", matrix);
        outer.dict.set(
            "Resources",
            dictionary! {"XObject"=>dictionary!{"N"=>inner,"Im"=>b}},
        );
        let outer = doc.add_object(outer);
        let id = page(
            &mut doc,
            dictionary! {"F"=>outer,"Im"=>a},
            b"/#46 Do /Im Do /F Do",
        );
        let calls = inspect_page_forms(&doc, id)?;
        let ids = calls.iter().map(|x| x.object_id).collect::<Vec<_>>();
        assert_eq!(ids, [outer, inner, b, a, outer, inner, b]);
        assert_eq!(calls[0].name, b"F");
        assert_eq!(
            calls[0].kind,
            XObjectKind::Form {
                matrix: Matrix([2.5, 0., 0., 1., 3., 4.]),
                bbox: [0., 0., 10., 12.]
            }
        );
        assert!(matches!(
            calls[1].kind,
            XObjectKind::Form {
                matrix: Matrix::IDENTITY,
                ..
            }
        ));
        assert_eq!(
            calls[2].path,
            [
                Ancestor {
                    index: 1,
                    object_id: outer
                },
                Ancestor {
                    index: 1,
                    object_id: inner
                }
            ]
        );
        assert_eq!(calls[6].path[0].index, 3);
        assert!(calls[3].path.is_empty());
        assert_eq!(calls[3].kind, XObjectKind::Image);
        Ok(())
    }

    #[test]
    fn no_fallback_for_missing_local_key() {
        let mut doc = Document::new();
        let mut f = form(b"/I Do");
        f.dict.set("Resources", dictionary! {});
        let f = doc.add_object(f);
        let i = image(&mut doc);
        let id = page(&mut doc, dictionary! {"F"=>f,"I"=>i}, b"/F Do");
        assert!(
            matches!(inspect_page_forms(&doc,id),Err(FormError::MissingResource{caller,index:0,..}) if caller==f)
        );
    }

    #[test]
    fn cycle_and_parent_loop() {
        let mut doc = Document::new();
        let a = doc.add_object(form(b"/B Do"));
        let b = doc.add_object(form(b"/A Do"));
        let id = page(&mut doc, dictionary! {"A"=>a,"B"=>b}, b"/A Do");
        assert!(matches!(inspect_page_forms(&doc,id),Err(FormError::Cycle(n)) if n==a));
        let p = doc.new_object_id();
        doc.set_object(p, dictionary! {"Type"=>"Page","Parent"=>p});
        assert!(matches!(inspect_page_forms(&doc,p),Err(FormError::Cycle(n)) if n==p));
    }

    #[test]
    fn depth_boundary() {
        let mut doc = Document::new();
        let mut objects = Dictionary::new();
        for n in 0..=MAX_DEPTH {
            let content = if n == MAX_DEPTH {
                String::new()
            } else {
                format!("/F{} Do", n + 1)
            };
            objects.set(format!("F{n}"), doc.add_object(form(content.as_bytes())));
        }
        let ok = page(&mut doc, objects.clone(), b"/F1 Do");
        assert_eq!(inspect_page_forms(&doc, ok).unwrap().len(), MAX_DEPTH);
        let deep = page(&mut doc, objects, b"/F0 Do");
        assert!(matches!(
            inspect_page_forms(&doc, deep),
            Err(FormError::DepthLimit)
        ));
    }

    #[test]
    fn decode_budget_is_cumulative_and_covers_flate() {
        let mut s = form(&[b' '; 2048]);
        s.compress().unwrap();
        assert!(s.dict.has(b"Filter"));
        let mut remaining = 2100;
        assert_eq!(decode(&s, &mut remaining).unwrap().len(), 2048);
        assert_eq!(remaining, 52);
        assert!(matches!(
            decode(&s, &mut remaining),
            Err(FormError::DecodeLimit)
        ));
        assert!(matches!(
            decode(&form(&[0; 53]), &mut remaining),
            Err(FormError::DecodeLimit)
        ));
    }

    #[test]
    fn malformed_call_metadata_inline_and_unknown_subtype() {
        let mut doc = Document::new();
        let mut bad = form(b"");
        bad.dict.set("Matrix", Object::Array(vec![1.into()]));
        let bad = doc.add_object(bad);
        let unknown = doc.add_object(Stream::new(dictionary! {"Subtype"=>"PS"}, vec![]));
        let inline = doc.add_object(form(b"BI /W 1 ID \x00 EI"));
        let objects = dictionary! {"Bad"=>bad,"PS"=>unknown,"Inline"=>inline};
        for code in ["Do", "1 Do", "/Bad 3 Do"] {
            let id = page(&mut doc, objects.clone(), code.as_bytes());
            assert!(matches!(
                inspect_page_forms(&doc, id),
                Err(FormError::InvalidDo { .. })
            ));
        }
        let id = page(&mut doc, objects.clone(), b"/Bad Do");
        assert!(matches!(
            inspect_page_forms(&doc, id),
            Err(FormError::Invalid(_))
        ));
        let id = page(&mut doc, objects.clone(), b"/PS Do");
        assert!(matches!(
            inspect_page_forms(&doc, id),
            Err(FormError::UnsupportedSubtype(_))
        ));
        let id = page(&mut doc, objects, b"/Inline Do");
        assert!(
            matches!(inspect_page_forms(&doc,id),Err(FormError::Syntax{caller,..}) if caller==inline)
        );
    }
}
