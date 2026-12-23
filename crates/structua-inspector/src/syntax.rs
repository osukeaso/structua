//! Lex a decoded PDF content stream. No operand decoding, operator arity
//! checks, graphics-state checks or markup balancing are performed here.
//! Inline images require provable boundaries. An apparent EI in arbitrary
//! image bytes is never interpreted as a boundary.

#[path = "inline_image.rs"]
mod inline_image;

#[derive(Debug, PartialEq, Eq)]
pub struct Operation<'a> {
    pub operator: &'a [u8],
    /// Half-open interval including intervening trivia. Leading and trailing
    /// trivia belong to the gaps between operations, not to either operation.
    pub span: std::ops::Range<usize>,
    /// For BI, alternating raw keys and values followed by one final raw
    /// encoded image slice (no ID/EI or separators). The span includes EI.
    pub operands: Vec<&'a [u8]>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub offset: usize,
    pub message: &'static str,
}

fn error(offset: usize, message: &'static str) -> ParseError {
    ParseError { offset, message }
}

fn white(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn boundary(b: u8) -> bool {
    white(b) || b"()<>[]{}/%".contains(&b)
}

fn number(word: &[u8]) -> bool {
    let mut dot = false;
    let mut digit = false;
    for (index, &b) in word.iter().enumerate() {
        match b {
            b'+' | b'-' if index == 0 => (),
            b'.' if !dot => dot = true,
            b'0'..=b'9' => digit = true,
            _ => return false,
        }
    }
    digit
}

struct Cursor<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn trivia(&mut self) {
        while let Some(b) = self.peek() {
            if white(b) {
                self.pos += 1;
            } else if b == b'%' {
                while !matches!(self.peek(), None | Some(10 | 13)) {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn name(&mut self) -> Result<(), ParseError> {
        self.pos += 1;
        while let Some(b) = self.peek() {
            if boundary(b) {
                break;
            }
            if b == b'#' {
                let tail = &self.input[self.pos..];
                if tail.len() < 3
                    || !tail[1..3].iter().all(u8::is_ascii_hexdigit)
                    || &tail[1..3] == b"00"
                {
                    return Err(error(self.pos, "invalid PDF name escape"));
                }
                self.pos += 3;
            } else {
                self.pos += 1;
            }
        }
        Ok(())
    }

    fn literal(&mut self) -> Result<(), ParseError> {
        let start = self.pos;
        self.pos += 1;
        let mut depth = 1usize;
        while let Some(b) = self.peek() {
            self.pos += 1;
            match b {
                b'\\' => {
                    // Only the first escaped byte can affect balancing.
                    // Any remaining octal digits or LF are ordinary bytes.
                    if self.peek().is_none() {
                        return Err(error(self.pos - 1, "incomplete string escape"));
                    }
                    self.pos += 1;
                }
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => (),
            }
        }
        Err(error(start, "unterminated literal string"))
    }

    fn hex(&mut self) -> Result<(), ParseError> {
        let start = self.pos;
        self.pos += 1;
        while let Some(b) = self.peek() {
            self.pos += 1;
            if b == b'>' {
                return Ok(());
            }
            if !white(b) && !b.is_ascii_hexdigit() {
                return Err(error(self.pos - 1, "invalid hex string digit"));
            }
        }
        Err(error(start, "unterminated hex string"))
    }

    fn composite(&mut self, depth: usize, dict: bool) -> Result<(), ParseError> {
        let start = self.pos;
        if depth >= 64 {
            return Err(error(start, "content object nesting exceeds 64"));
        }
        let close: &[u8] = if dict { b">>" } else { b"]" };
        self.pos += close.len();
        loop {
            self.trivia();
            if self.input[self.pos..].starts_with(close) {
                self.pos += close.len();
                return Ok(());
            }
            if self.peek().is_none() {
                return Err(error(start, "unterminated composite object"));
            }
            if dict {
                if self.peek() != Some(b'/') {
                    return Err(error(self.pos, "expected dictionary key"));
                }
                self.name()?;
                self.trivia();
            }
            let at = self.pos;
            if self.token(depth + 1)?.is_some() {
                return Err(error(at, "operator inside composite object"));
            }
        }
    }

    // Some(word) denotes an operator, None a complete direct object.
    fn token(&mut self, depth: usize) -> Result<Option<&'a [u8]>, ParseError> {
        let start = self.pos;
        match self.peek().ok_or_else(|| error(start, "missing object"))? {
            b'/' => self.name()?,
            b'(' => self.literal()?,
            b'[' => self.composite(depth, false)?,
            b'<' if self.input[start..].starts_with(b"<<") => self.composite(depth, true)?,
            b'<' => self.hex()?,
            b if boundary(b) => return Err(error(start, "unexpected delimiter")),
            _ => {
                while self.peek().is_some_and(|b| !boundary(b)) {
                    self.pos += 1;
                }
                let word = &self.input[start..self.pos];
                match word {
                    b"true" | b"false" | b"null" => (),
                    b"BI" if depth > 0 => return Err(error(start, "BI inside composite")),
                    b"ID" | b"EI" => return Err(error(start, "unexpected inline image delimiter")),
                    _ if matches!(word[0], b'+' | b'-' | b'.' | b'0'..=b'9') => {
                        if !number(word) {
                            return Err(error(start, "invalid PDF number"));
                        }
                    }
                    _ => return Ok(Some(word)),
                }
            }
        }
        Ok(None)
    }
}

/// Decode one raw name, removing only its leading slash. PDF names are
/// byte sequences, so arbitrary non-UTF-8 bytes remain intact.
pub(crate) fn decode_name(raw: &[u8]) -> Result<Vec<u8>, ParseError> {
    if !raw.starts_with(b"/") {
        return Err(error(0, "expected raw name"));
    }
    let mut cursor = Cursor { input: raw, pos: 0 };
    cursor.name()?;
    if cursor.pos != raw.len() {
        return Err(error(cursor.pos, "trailing bytes after name"));
    }
    let mut bytes = Vec::with_capacity(raw.len() - 1);
    let mut i = 1;
    while i < raw.len() {
        if raw[i] == b'#' {
            // Cursor::name already validated both ASCII hex digits.
            let hi = (raw[i + 1] as char).to_digit(16).unwrap();
            let lo = (raw[i + 2] as char).to_digit(16).unwrap();
            bytes.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    Ok(bytes)
}

/// Split a direct property dictionary. Keys retain the slash and escapes.
/// Reject duplicate decoded keys in every dictionary, including inside
/// arrays. The outer token scan bounds nesting before descending.
pub(crate) fn dictionary_entries(raw: &[u8]) -> Result<Vec<(&[u8], &[u8])>, ParseError> {
    fn validate_nested(value: &[u8]) -> Result<(), ParseError> {
        if value.starts_with(b"<<") {
            dictionary_entries(value)?;
        } else if value.starts_with(b"[") {
            for item in array_elements(value)? {
                validate_nested(item).map_err(|mut e| {
                    e.offset += item.as_ptr() as usize - value.as_ptr() as usize;
                    e
                })?;
            }
        }
        Ok(())
    }

    if !raw.starts_with(b"<<") || !raw.ends_with(b">>") {
        return Err(error(0, "expected raw dictionary"));
    }
    let mut cursor = Cursor { input: raw, pos: 2 };
    let mut keys = std::collections::HashSet::new();
    let mut entries = Vec::new();
    loop {
        cursor.trivia();
        if cursor.pos == raw.len() - 2 {
            return Ok(entries);
        }
        if cursor.peek() != Some(b'/') {
            return Err(error(cursor.pos, "expected dictionary key"));
        }
        let start = cursor.pos;
        cursor.name()?;
        let key = &raw[start..cursor.pos];
        if !keys.insert(decode_name(key)?) {
            return Err(error(start, "duplicate decoded dictionary key"));
        }
        cursor.trivia();
        let at = cursor.pos;
        if cursor.token(1)?.is_some() {
            return Err(error(at, "operator inside dictionary"));
        }
        let value = &raw[at..cursor.pos];
        validate_nested(value).map_err(|mut e| {
            e.offset += at;
            e
        })?;
        entries.push((key, value));
    }
}

/// Split a raw TJ or d array operand without decoding the elements.
pub(crate) fn array_elements(raw: &[u8]) -> Result<Vec<&[u8]>, ParseError> {
    if !raw.starts_with(b"[") || !raw.ends_with(b"]") {
        return Err(error(0, "expected raw array"));
    }
    let mut cursor = Cursor { input: raw, pos: 1 };
    let mut elements = Vec::new();
    loop {
        cursor.trivia();
        if cursor.pos == raw.len() - 1 {
            return Ok(elements);
        }
        let at = cursor.pos;
        if cursor.token(1)?.is_some() {
            return Err(error(at, "operator inside array"));
        }
        elements.push(&raw[at..cursor.pos]);
    }
}

/// Parse a single decoded stream. Composite operands are direct objects
/// nested at most 64 deep. Names use PDF 1.2+ escapes. Unknown operator
/// words are preserved for the caller, including compatibility sections.
pub fn parse_operations(input: &[u8]) -> Result<Vec<Operation<'_>>, ParseError> {
    let mut cursor = Cursor { input, pos: 0 };
    let mut operations = Vec::new();
    loop {
        cursor.trivia();
        if cursor.pos == input.len() {
            return Ok(operations);
        }
        let start = cursor.pos;
        let mut operands = Vec::new();
        loop {
            let at = cursor.pos;
            if let Some(operator) = cursor.token(0)? {
                if operator == b"BI" {
                    if !operands.is_empty() {
                        return Err(error(start, "unexpected operands before BI"));
                    }
                    operands = inline_image::parse(&mut cursor, at)?;
                }
                operations.push(Operation {
                    operator,
                    span: start..cursor.pos,
                    operands,
                });
                break;
            }
            operands.push(&input[at..cursor.pos]);
            cursor.trivia();
            if cursor.pos == input.len() {
                return Err(error(start, "dangling operands"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_name_bytes_without_losing_escaped_delimiters() {
        assert_eq!(decode_name(b"/MC#49D").unwrap(), b"MCID");
        assert_eq!(decode_name(b"/#2f#23#20#FF\xfe").unwrap(), b"/# \xff\xfe");
        assert!(decode_name(b"/").unwrap().is_empty());
        for bad in [
            b"".as_slice(),
            b"A",
            b"/A#",
            b"/#0g",
            b"/#00",
            b"/A B",
            b"/A/B",
        ] {
            assert!(decode_name(bad).is_err());
        }
    }

    #[test]
    fn extracts_dictionary_entries_and_rejects_collisions() {
        let raw = b"<</MC#49D% \r3 /K[<01> << /MCID 4 >>]/S(a\\)b)>>";
        let entries = dictionary_entries(raw).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0], (b"/MC#49D".as_slice(), b"3".as_slice()));
        assert_eq!(entries[1].1, b"[<01> << /MCID 4 >>]");
        assert_eq!(entries[2].1, b"(a\\)b)");
        assert_eq!(entries[0].0.as_ptr(), raw[2..].as_ptr());
        assert!(dictionary_entries(b"<<>>").unwrap().is_empty());
        for bad in [
            b"<</MCID 1 /MC#49D 2>>".as_slice(),
            b"<</K[<</A 1/#41 2>>]>>",
            b"<< /A 1 /A null >>",
            b"<< /A >>",
            b"<< /A 3 0 R >>",
            b"<< /A q >>",
            b"<< /A true%>>",
            b"<<>><<>>",
            b"<< /A <0>>",
            b"[]",
            b"<<",
        ] {
            assert!(dictionary_entries(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn preserves_gaps_and_borrows_input() {
        let input = b"\0% leading\r\nq/F#31 % a\n 10.0\tTf % gap\rQ\n";
        let ops = parse_operations(input).unwrap();
        assert_eq!(ops.len(), 3);
        assert_eq!(&input[ops[0].span.clone()], b"q");
        assert_eq!(&input[ops[1].span.clone()], b"/F#31 % a\n 10.0\tTf");
        assert_eq!(&input[ops[1].span.end..ops[2].span.start], b" % gap\r");
        assert_eq!(ops[1].operands, [b"/F#31".as_slice(), b"10.0"]);
        assert_eq!(
            ops[1].operands[0].as_ptr(),
            input[ops[1].span.start..].as_ptr()
        );
        assert_eq!(ops[2].operator, b"Q");
        assert!(parse_operations(b" \x0c\t% end").unwrap().is_empty());
    }

    #[test]
    fn handles_literals_hex_and_adjacent_operators() {
        let input = b"BT(a(%)\\)\\(\\\\\\\r\n\\123\xff)Tj<0 A b>'<>Tj ET";
        let ops = parse_operations(input).unwrap();
        assert_eq!(ops.len(), 5);
        assert_eq!(ops[1].operands[0], b"(a(%)\\)\\(\\\\\\\r\n\\123\xff)");
        assert_eq!(ops[2].operator, b"'");
        assert_eq!(ops[2].operands[0], b"<0 A b>");
        assert_eq!(ops[3].operands[0], b"<>");
    }

    #[test]
    fn handles_composite_direct_objects() {
        let input = b"/Span<</MCID 0/A[true null<</K false>>%]\n]/ActualText(BI EI)>>BDC EMC";
        let ops = parse_operations(input).unwrap();
        assert_eq!(ops[0].operands.len(), 2);
        assert_eq!(ops[0].operands[1], &input[5..input.len() - 7]);
        assert_eq!(ops[0].operator, b"BDC");
        assert_eq!(ops[1].operator, b"EMC");
        let elements = array_elements(b"[(a%) %ignored ]\r-10<4F>[/X]]").unwrap();
        assert_eq!(elements, [b"(a%)".as_slice(), b"-10", b"<4F>", b"[/X]"]);
        for bad in [b"".as_slice(), b"[", b"[q]", b"[1%]", b"[][]", b"[[1]"] {
            assert!(array_elements(bad).is_err());
        }
    }

    #[test]
    fn recognizes_numbers_and_keywords() {
        let ops = parse_operations(b"+.2 -3. +1 0 .3 -0 cm true false null / /BI custom").unwrap();
        assert_eq!(ops[0].operands.len(), 6);
        assert_eq!(ops[1].operands.len(), 5);
        assert_eq!(ops[1].operator, b"custom");
    }

    #[test]
    fn rejects_ambiguous_or_truncated_input() {
        for bad in [
            b"[".as_slice(),
            b"]",
            b"()",
            b"(a\\",
            b"(a",
            b")",
            b"<",
            b">",
            b"<Z> Tj",
            b"<<",
            b"<< /A >> BDC",
            b"<< 1 2 >> BDC",
            b"[q] TJ",
            b"[<< /N 1 ] TJ",
            b"{",
            b"}",
            b"/N#xy Do",
            b"/#00 Do",
            b". Tj",
            b"-. m",
            b"1e6 m",
            b"12.3.4 m",
            b"q 1 2 % end",
            b"EI",
            b"ID",
        ] {
            assert!(parse_operations(bad).is_err(), "{bad:?}");
        }
        let err = parse_operations(b"q BI /W 1 ID \0 EI Q EI").unwrap_err();
        assert_eq!(err.offset, 2);
        assert!(err.message.contains("inline image"));
    }

    #[test]
    fn limits_composite_depth() {
        for depth in [64, 65] {
            let input = format!("{}{} TJ", "[".repeat(depth), "]".repeat(depth));
            assert_eq!(parse_operations(input.as_bytes()).is_ok(), depth == 64);
        }
    }
}
