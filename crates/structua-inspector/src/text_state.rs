//! PDF string-token decoding for read-only paint diagnostics.
// Input is a complete token validated by syntax.rs.
pub(crate) fn decode_string(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match raw {
        [b'<', body @ .., b'>'] if !raw.starts_with(b"<<") => {
            let mut high = None;
            for b in body {
                if matches!(*b, 0 | 9 | 10 | 12 | 13 | 32) {
                    continue;
                }
                let n = (*b as char).to_digit(16)? as u8;
                if let Some(h) = high.take() {
                    out.push(h << 4 | n);
                } else {
                    high = Some(n);
                }
            }
            if let Some(h) = high {
                out.push(h << 4);
            }
        }
        [b'(', body @ .., b')'] => {
            let mut it = body.iter().copied().peekable();
            while let Some(b) = it.next() {
                match b {
                    b'\r' => {
                        it.next_if_eq(&b'\n');
                        out.push(b'\n');
                    }
                    b'\\' => match it.next()? {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\n' => {}
                        b'\r' => {
                            it.next_if_eq(&b'\n');
                        }
                        digit @ b'0'..=b'7' => {
                            let mut v = digit - b'0';
                            for _ in 0..2 {
                                if let Some(next) = it.next_if(|x| matches!(*x, b'0'..=b'7')) {
                                    v = (v << 3) | (next - b'0');
                                } else {
                                    break;
                                }
                            }
                            out.push(v);
                        }
                        other => out.push(other),
                    },
                    other => out.push(other),
                }
            }
        }
        _ => return None,
    }
    Some(out)
}
