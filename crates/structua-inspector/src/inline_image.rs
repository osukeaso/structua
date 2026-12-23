//! Strict subset of inline images: unfiltered or one zlib stream, with
//! device colour spaces or stencil masks. No search for a plausible EI.
use super::{Cursor, ParseError, boundary, decode_name, dictionary_entries, error, white};
use flate2::{Decompress, FlushDecompress, Status};
use std::collections::HashMap;

fn positive(raw: &[u8], at: usize) -> Result<usize, ParseError> {
    std::str::from_utf8(raw)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .ok_or(error(at, "invalid inline image integer"))
}

fn field_name(key: &[u8], at: usize) -> Result<&'static str, ParseError> {
    match decode_name(key)?.as_slice() {
        b"W" | b"Width" => Ok("W"),
        b"H" | b"Height" => Ok("H"),
        b"IM" | b"ImageMask" => Ok("IM"),
        b"BPC" | b"BitsPerComponent" => Ok("BPC"),
        b"CS" | b"ColorSpace" => Ok("CS"),
        b"F" | b"Filter" => Ok("F"),
        b"DP" | b"DecodeParms" => Ok("DP"),
        _ => Err(error(at, "unsupported inline image key")),
    }
}

fn png_rows(
    raw: &[u8],
    width: usize,
    colors: usize,
    bits: usize,
    at: usize,
) -> Result<bool, ParseError> {
    let (mut predictor, mut columns, mut components, mut depth) = (1, 1, 1, 8);
    for (key, value) in
        dictionary_entries(raw).map_err(|_| error(at, "invalid inline image DecodeParms"))?
    {
        let n = positive(value, at)?;
        match decode_name(key)?.as_slice() {
            b"Predictor" => predictor = n,
            b"Columns" => columns = n,
            b"Colors" => components = n,
            b"BitsPerComponent" => depth = n,
            _ => return Err(error(at, "unsupported inline image DecodeParms")),
        }
    }
    match predictor {
        1 => Ok(false),
        15 if (columns, components, depth) == (width, colors, bits) => Ok(true),
        _ => Err(error(
            at,
            "unsupported or inconsistent inline image predictor",
        )),
    }
}

fn compressed_len(
    input: &[u8],
    row: usize,
    png: bool,
    expected: usize,
    at: usize,
) -> Result<usize, ParseError> {
    let mut decoder = Decompress::new(true);
    let mut buffer = [0; 8192];
    loop {
        let before = decoder.total_in() as usize;
        let produced = decoder.total_out() as usize;
        let cap = buffer.len().min(expected - produced + 1);
        let status = decoder
            .decompress(&input[before..], &mut buffer[..cap], FlushDecompress::None)
            .map_err(|_| error(at, "invalid inline image zlib stream"))?;
        let consumed = decoder.total_in() as usize;
        let total = decoder.total_out() as usize;
        if total > expected {
            return Err(error(at, "inline image exceeds declared size"));
        }
        if png {
            let first = (row - produced % row) % row;
            if buffer[..total - produced]
                .iter()
                .skip(first)
                .step_by(row)
                .any(|&tag| tag > 4)
            {
                return Err(error(at, "invalid inline image PNG row filter"));
            }
        }
        if status == Status::StreamEnd {
            if total != expected {
                return Err(error(at, "inline image shorter than declared size"));
            }
            return Ok(consumed);
        }
        if consumed == before && produced == total {
            return Err(error(at, "incomplete inline image zlib stream"));
        }
    }
}

fn data_len(fields: &HashMap<&str, &[u8]>, input: &[u8], at: usize) -> Result<usize, ParseError> {
    let required = |key| {
        fields
            .get(key)
            .copied()
            .ok_or(error(at, "missing inline image field"))
    };
    let width = positive(required("W")?, at)?;
    let height = positive(required("H")?, at)?;
    let mask = match fields.get("IM").copied() {
        Some(b"true") => true,
        None | Some(b"false") => false,
        _ => return Err(error(at, "invalid inline image mask flag")),
    };
    let (colors, bits) = if mask {
        if fields.contains_key("CS") || fields.get("BPC").is_some_and(|v| *v != b"1") {
            return Err(error(at, "invalid inline image stencil"));
        }
        (1, 1)
    } else {
        let colors = match decode_name(required("CS")?)?.as_slice() {
            b"G" | b"DeviceGray" => 1,
            b"RGB" | b"DeviceRGB" => 3,
            b"CMYK" | b"DeviceCMYK" => 4,
            _ => return Err(error(at, "unsupported inline image color space")),
        };
        let bits = positive(required("BPC")?, at)?;
        if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return Err(error(at, "invalid inline image sample depth"));
        }
        (colors, bits)
    };
    let flate = if let Some(filter) = fields.get("F") {
        if !matches!(decode_name(filter)?.as_slice(), b"Fl" | b"FlateDecode") {
            return Err(error(at, "unsupported inline image filter"));
        }
        true
    } else {
        false
    };
    let png = match fields.get("DP") {
        Some(params) if flate => png_rows(params, width, colors, bits, at)?,
        Some(_) => return Err(error(at, "inline image DecodeParms without filter")),
        None => false,
    };
    // Each sample row restarts on a byte boundary. Bound decoding work
    // independently of the declared width/height and avoid allocating pixels.
    let row = width
        .checked_mul(colors * bits)
        .ok_or(error(at, "inline image row overflow"))?
        .div_ceil(8)
        + usize::from(png);
    let expected = row
        .checked_mul(height)
        .filter(|&n| n <= 64 * 1024 * 1024)
        .ok_or(error(at, "inline image exceeds 64 MiB decoded limit"))?;
    if flate {
        compressed_len(input, row, png, expected, at)
    } else {
        Ok(expected)
    }
}

pub(super) fn parse<'a>(
    cursor: &mut Cursor<'a>,
    start: usize,
) -> Result<Vec<&'a [u8]>, ParseError> {
    let input = cursor.input;
    let mut operands = Vec::new();
    let mut fields = HashMap::new();
    loop {
        cursor.trivia();
        let at = cursor.pos;
        if input[at..].starts_with(b"ID") {
            cursor.pos += 2;
            if !cursor.peek().is_some_and(white) {
                return Err(error(cursor.pos, "missing inline image ID separator"));
            }
            if input[cursor.pos..].starts_with(b"\r\n") {
                return Err(error(cursor.pos, "ambiguous inline image ID CRLF"));
            }
            cursor.pos += 1;
            break;
        }
        if cursor.peek() != Some(b'/') {
            return Err(error(at, "expected inline image key or ID"));
        }
        cursor.name()?;
        let key = &input[at..cursor.pos];
        let field = field_name(key, at)?;
        cursor.trivia();
        let value_at = cursor.pos;
        if cursor.token(1)?.is_some() {
            return Err(error(value_at, "expected inline image value"));
        }
        let value = &input[value_at..cursor.pos];
        if fields.insert(field, value).is_some() {
            return Err(error(at, "duplicate inline image key"));
        }
        operands.extend([key, value]);
    }
    let data = &input[cursor.pos..];
    let len = data_len(&fields, data, start)?;
    if !data.get(len).copied().is_some_and(white) {
        return Err(error(
            cursor.pos,
            "truncated inline image or missing EI separator",
        ));
    }
    operands.push(&data[..len]);
    cursor.pos += len;
    while cursor.peek().is_some_and(white) {
        cursor.pos += 1;
    }
    let tail = &input[cursor.pos..];
    if !tail.starts_with(b"EI") || tail.get(2).is_some_and(|&b| !boundary(b)) {
        return Err(error(
            cursor.pos,
            "expected EI at proven inline image boundary",
        ));
    }
    cursor.pos += 2;
    Ok(operands)
}
