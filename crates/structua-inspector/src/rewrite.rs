//! Read-only classification of paint sites in decoded content streams.
use crate::syntax::{ParseError, parse_operations};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paint {
    pub index: usize,
    pub span: Range<usize>,
    pub kind: PaintKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintKind {
    Path,
    Text,
    XObject,
    InlineImage,
    Shading,
}

#[derive(Debug)]
pub enum RewriteError {
    Syntax(ParseError),
    Unsupported(usize),
    InvalidOperands(usize),
    InvalidScope(usize),
    UnclosedScope,
    DuplicateIndex(usize),
    MissingLabel(usize),
    NotPaint(usize),
    InvalidTag(usize),
    InvalidMcid(u32),
    DuplicateMcid(u32),
    InvalidActualText(usize),
    ActualTextOnNonText(usize),
}

fn number(token: &[u8]) -> bool {
    let digits = token
        .strip_prefix(b"-")
        .or_else(|| token.strip_prefix(b"+"))
        .unwrap_or(token);
    let mut point = false;
    let mut digit = false;
    for ch in digits {
        match ch {
            b'0'..=b'9' => digit = true,
            b'.' if !point => point = true,
            _ => return false,
        }
    }
    digit
}

fn string(token: &[u8]) -> bool {
    (token.starts_with(b"(") && token.ends_with(b")"))
        || (token.starts_with(b"<") && !token.starts_with(b"<<") && token.ends_with(b">"))
}

fn name(token: &[u8]) -> bool {
    token.starts_with(b"/") && token.len() > 1
}

fn numbers(args: &[&[u8]], n: usize) -> bool {
    args.len() == n && args.iter().all(|v| number(v))
}

pub(crate) fn operands_valid(op: &[u8], args: &[&[u8]]) -> bool {
    match op {
        // parse_operations has already validated the dictionary and exact data length.
        b"BI" => !args.is_empty() && args.len() % 2 == 1,
        b"q" | b"Q" | b"BT" | b"ET" | b"T*" | b"h" | b"W" | b"W*" | b"n" | b"S" | b"s" | b"f"
        | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => args.is_empty(),
        b"m" | b"l" | b"Td" | b"TD" => numbers(args, 2),
        b"c" | b"cm" | b"Tm" => numbers(args, 6),
        b"v" | b"y" | b"re" | b"k" | b"K" => numbers(args, 4),
        b"RG" | b"rg" => numbers(args, 3),
        b"g" | b"G" | b"w" | b"M" | b"i" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" => {
            numbers(args, 1)
        }
        b"J" | b"j" => matches!(args, [b"0" | b"1" | b"2"]),
        b"Tr" => matches!(
            args,
            [b"0" | b"1" | b"2" | b"3" | b"4" | b"5" | b"6" | b"7"]
        ),
        b"Do" | b"sh" | b"ri" | b"gs" | b"CS" | b"cs" => matches!(args, [n] if name(n)),
        b"SC" | b"sc" => !args.is_empty() && args.iter().all(|v| number(v)),
        b"SCN" | b"scn" => matches!(args, [colors @ .., last]
            if (name(last) || number(last)) && colors.iter().all(|v| number(v))),
        b"d" => matches!(args, [array, phase] if number(phase) && valid_array(array, false)),
        b"Tf" => matches!(args, [font, size] if name(font) && number(size)),
        b"Tj" | b"'" => matches!(args, [s] if string(s)),
        b"\"" => matches!(args, [a,b,s] if number(a) && number(b) && string(s)),
        b"TJ" => matches!(args, [a] if valid_array(a, true)),
        _ => false,
    }
}

fn valid_array(raw: &[u8], text: bool) -> bool {
    let Ok(items) = crate::syntax::array_elements(raw) else {
        return false;
    };
    if text {
        items.iter().all(|s| number(s) || string(s))
    } else {
        items.iter().all(|v| number(v) && !v.starts_with(b"-"))
            && (items.is_empty()
                || items
                    .iter()
                    .any(|v| v.iter().any(|b| matches!(b, b'1'..=b'9'))))
    }
}

// Preserve source replacement bytes verbatim. Only a direct dictionary with
// a single valid UTF-16BE text string is admitted. No resource resolution,
// alternate interpretation, source MCID or role mapping is involved.
fn replacement_span(args: &[&[u8]]) -> bool {
    let [b"/Span", dict] = args else { return false };
    let Ok(entries) = crate::syntax::dictionary_entries(dict) else {
        return false;
    };
    let [(b"/ActualText", value)] = entries.as_slice() else {
        return false;
    };
    if !string(value) {
        return false;
    }
    let Some(bytes) = crate::text_state::decode_string(value) else {
        return false;
    };
    bytes.starts_with(&[0xfe, 0xff])
        && bytes.len() > 2
        && bytes.len() <= 32767
        && bytes.len() % 2 == 0
        && char::decode_utf16(
            bytes[2..]
                .chunks_exact(2)
                .map(|x| u16::from_be_bytes([x[0], x[1]])),
        )
        .all(|c| c.is_ok())
}

/// Return all syntactic paint sites, including potentially invisible text.
/// This checks the supported operator grammar, not arbitrary PDF validity.
pub fn classify(input: &[u8]) -> Result<Vec<Paint>, RewriteError> {
    use RewriteError::*;
    let mut paints: Vec<Paint> = Vec::new();
    let mut replacement: Option<(usize, usize)> = None;
    let mut graphics = 0usize;
    let mut text = false;
    let mut path = None;
    let mut clip = false;
    for (index, op) in parse_operations(input)
        .map_err(Syntax)?
        .into_iter()
        .enumerate()
    {
        let operator = op.operator;
        let mut span = op.span;
        if let Some((start, count)) = replacement {
            match operator {
                b"EMC" if op.operands.is_empty() && paints.len() == count + 1 => {
                    paints[count].span = start..span.end;
                    replacement = None;
                    continue;
                }
                b"Tm" | b"Td" | b"TD" | b"Tj" | b"TJ" if paints.len() == count => {}
                _ => return Err(InvalidScope(index)),
            }
        } else if operator == b"BDC" && text && replacement_span(&op.operands) {
            replacement = Some((span.start, paints.len()));
            continue;
        }
        let kind = match operator {
            b"m" | b"re" if !text && !clip => {
                path.get_or_insert(span.start);
                None
            }
            b"l" | b"c" | b"v" | b"y" | b"h" if path.is_some() && !clip => None,
            b"W" | b"W*" if path.is_some() && !clip => {
                clip = true;
                None
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" if !text => {
                // A bare n is harmless. All paint and clip sites require a path.
                if operator != b"n" && path.is_none() {
                    return Err(InvalidScope(index));
                }
                span.start = path.take().unwrap_or(span.start);
                clip = false;
                (operator != b"n").then_some(PaintKind::Path)
            }
            _ if path.is_some() => return Err(InvalidScope(index)),
            b"q" if !text => {
                graphics += 1;
                None
            }
            b"Q" if !text && graphics > 0 => {
                graphics -= 1;
                None
            }
            b"BT" if !text => {
                text = true;
                None
            }
            b"ET" if text => {
                text = false;
                None
            }
            b"Tj" | b"TJ" | b"'" | b"\"" if text => Some(PaintKind::Text),
            b"Td" | b"TD" | b"Tm" | b"T*" if text => None,
            b"Do" if !text => Some(PaintKind::XObject),
            b"BI" if !text => Some(PaintKind::InlineImage),
            b"sh" if !text => Some(PaintKind::Shading),
            b"cm" if !text => None,
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"gs" | b"CS" | b"cs" | b"SC"
            | b"sc" | b"SCN" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"Tc"
            | b"Tw" | b"Tz" | b"TL" | b"Tf" | b"Tr" | b"Ts" => None,
            b"BMC" | b"BDC" | b"EMC" | b"MP" | b"DP" | b"ID" | b"EI" | b"BX" | b"EX" | b"d0"
            | b"d1" => return Err(Unsupported(index)),
            _ if operands_valid(operator, &op.operands) => return Err(InvalidScope(index)),
            _ => return Err(Unsupported(index)),
        };
        if !operands_valid(operator, &op.operands) {
            return Err(InvalidOperands(index));
        }
        if let Some(kind) = kind {
            paints.push(Paint { index, kind, span });
        }
    }
    if text || graphics != 0 || path.is_some() || replacement.is_some() {
        return Err(UnclosedScope);
    }
    Ok(paints)
}
