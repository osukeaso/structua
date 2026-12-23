//! Geometry audit of a single decoded stream, starting at the identity CTM.
//! Same conservative grammar and zero-based paint indices as rewrite::classify.
//! Path bounds are pre-clip segment extrema only. They say nothing about
//! coverage, fill cancellation, transparency, stroke width or page cropping.
//! No resources are resolved. A text show can be invisible or affect clipping.
//! A Do records the invocation CTM; its target is not interpreted here.

use crate::geometry::{Bounds, Geometry, GeometryError, Matrix};
use crate::rewrite::{Paint, PaintKind, RewriteError, classify};
use crate::syntax::parse_operations;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Fill { even_odd: bool },
    StrokeUnexpanded,
    FillAndStrokeUnexpanded { even_odd: bool },
    TextUnresolved,
    XObjectUnresolved,
    InlineImageUnresolved,
    ShadingUnresolved,
}

#[derive(Debug, PartialEq)]
pub struct PaintGeometry {
    pub paint: Paint,
    pub ctm: Matrix,
    /// Number of unmatched q operators at this site.
    pub depth: usize,
    /// None for non-path sites and paths without segments.
    pub path_bounds: Option<Bounds>,
    pub mode: Mode,
    /// A prior stream operation may restrict this paint. No intersection computed.
    pub clip_active: bool,
    /// An unresolved ExtGState has been applied in this graphics context.
    pub external_state: bool,
}

#[derive(Debug)]
pub enum VmError {
    Grammar(RewriteError),
    InvalidNumber(usize),
    UnsupportedTransform(usize),
    Geometry(usize, GeometryError),
    UnexpectedOperation(usize),
}

#[derive(Default, Clone, Copy)]
struct State {
    clip: bool,
    text_clips: bool,
    external: bool,
}

fn numbers<const N: usize>(index: usize, raw: &[&[u8]]) -> Result<[f64; N], VmError> {
    if raw.len() != N {
        return Err(VmError::InvalidNumber(index));
    }
    let mut values = [0.; N];
    for (value, bytes) in values.iter_mut().zip(raw) {
        *value = std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or(VmError::InvalidNumber(index))?;
    }
    Ok(values)
}

fn path_mode(op: &[u8], index: usize) -> Result<Mode, VmError> {
    let even_odd = op.ends_with(b"*");
    match op {
        b"f" | b"F" | b"f*" => Ok(Mode::Fill { even_odd }),
        b"S" | b"s" => Ok(Mode::StrokeUnexpanded),
        b"B" | b"B*" | b"b" | b"b*" => Ok(Mode::FillAndStrokeUnexpanded { even_odd }),
        _ => Err(VmError::UnexpectedOperation(index)),
    }
}

/// Reject transforms with a zero or unrepresentable determinant. Degenerate
/// path coordinates are still allowed. No paint is returned on an error.
pub fn execute(input: &[u8]) -> Result<Vec<PaintGeometry>, VmError> {
    execute_from(input, Matrix::IDENTITY)
}

/// A Form starts with the caller CTM concatenated with its Matrix. Apply
/// this before curve extrema are evaluated, never to an axis-aligned box.
pub(crate) fn execute_from(input: &[u8], initial: Matrix) -> Result<Vec<PaintGeometry>, VmError> {
    // Validate scopes, arities and operand types before executing. Relexing
    // keeps the grammar in one place until a shared parsed API is available.
    let mut paints = classify(input)
        .map_err(VmError::Grammar)?
        .into_iter()
        .peekable();
    let ops = parse_operations(input).map_err(|e| VmError::Grammar(RewriteError::Syntax(e)))?;
    let mut result = Vec::with_capacity(paints.len());
    let mut geo = Geometry::default();
    geo.concat(initial).map_err(|e| VmError::Geometry(0, e))?;
    let mut state = State::default();
    let mut stack = Vec::new();
    let mut pending_clip = false;
    let mut pending_text_clip = false;
    for (index, op) in ops.into_iter().enumerate() {
        let name = op.operator;
        let args = &op.operands;
        let geometry_error = |e| VmError::Geometry(index, e);
        if paints.peek().is_some_and(|p| p.index == index) {
            let paint = paints.next().ok_or(VmError::UnexpectedOperation(index))?;
            let (mode, path_bounds) = match paint.kind {
                PaintKind::Path => {
                    if matches!(name, b"s" | b"b" | b"b*") {
                        geo.close().map_err(geometry_error)?;
                    }
                    // Implicit closing lines of fills cannot expand extrema.
                    (path_mode(name, index)?, geo.end_path())
                }
                PaintKind::Text => {
                    pending_text_clip |= state.text_clips;
                    (Mode::TextUnresolved, None)
                }
                PaintKind::XObject => (Mode::XObjectUnresolved, None),
                PaintKind::InlineImage => (Mode::InlineImageUnresolved, None),
                PaintKind::Shading => (Mode::ShadingUnresolved, None),
            };
            result.push(PaintGeometry {
                paint,
                ctm: geo.ctm(),
                depth: stack.len(),
                path_bounds,
                mode,
                clip_active: state.clip,
                external_state: state.external,
            });
            // W and W* modify clipping *after* the current path is painted.
            state.clip |= std::mem::take(&mut pending_clip);
            continue;
        }
        match name {
            b"q" => {
                stack.push(state);
                geo.save();
            }
            b"Q" => {
                state = stack.pop().ok_or(VmError::UnexpectedOperation(index))?;
                geo.restore().map_err(geometry_error)?;
            }
            b"cm" => {
                geo.concat(Matrix(numbers(index, args)?))
                    .map_err(geometry_error)?;
                let [a, b, c, d, _, _] = geo.ctm().0;
                let det = a * d - b * c;
                if !det.is_finite() || det == 0. {
                    return Err(VmError::UnsupportedTransform(index));
                }
            }
            b"m" => geo.move_to(numbers(index, args)?).map_err(geometry_error)?,
            b"l" => geo.line_to(numbers(index, args)?).map_err(geometry_error)?,
            b"h" => geo.close().map_err(geometry_error)?,
            b"re" => {
                let [x, y, w, h] = numbers(index, args)?;
                geo.rect(x, y, w, h).map_err(geometry_error)?;
            }
            b"c" => {
                let [a, b, c, d, e, f] = numbers(index, args)?;
                geo.curve_to([a, b], [c, d], [e, f])
                    .map_err(geometry_error)?;
            }
            b"v" | b"y" => {
                let [a, b, c, d] = numbers(index, args)?;
                let curve = if name == b"v" {
                    Geometry::curve_v
                } else {
                    Geometry::curve_y
                };
                curve(&mut geo, [a, b], [c, d]).map_err(geometry_error)?;
            }
            b"W" | b"W*" => pending_clip = true,
            b"n" => {
                geo.end_path();
                state.clip |= std::mem::take(&mut pending_clip);
            }
            b"Tr" => state.text_clips = numbers::<1>(index, args)?[0] >= 4.,
            b"ET" => state.clip |= std::mem::take(&mut pending_text_clip),
            b"gs" => state.external = true,
            b"w" | b"M" | b"i" => {
                let [value] = numbers(index, args)?;
                if value < 0. || (name == b"M" && value < 1.) || (name == b"i" && value > 100.) {
                    return Err(VmError::InvalidNumber(index));
                }
            }
            // Validated by classify. These cannot change geometric path bounds.
            b"BT" | b"Td" | b"TD" | b"Tm" | b"T*" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Tf"
            | b"Ts" | b"J" | b"j" | b"d" | b"ri" | b"CS" | b"cs" | b"SC" | b"sc" | b"SCN"
            | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" => {}
            _ => return Err(VmError::UnexpectedOperation(index)),
        }
    }
    if let Some(p) = paints.next() {
        return Err(VmError::UnexpectedOperation(p.index));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_ctm_indices_and_restore() {
        let v = execute(
            b"q 1 0 0 1 10 20 cm q 0 2 -2 0 0 0 cm 1 2 -3 4 re f* Q 1 2 3 4 re F Q 0 0 1 1 re f",
        )
        .unwrap();
        assert_eq!(
            v.iter()
                .map(|p| (p.paint.index, p.depth))
                .collect::<Vec<_>>(),
            [(5, 2), (8, 1), (11, 0)]
        );
        assert_eq!(v[0].mode, Mode::Fill { even_odd: true });
        assert_eq!(
            v[0].path_bounds,
            Some(Bounds {
                min: [-2., 16.],
                max: [6., 22.]
            })
        );
        assert_eq!(v[1].path_bounds.unwrap().min, [11., 22.]);
        assert_eq!(v[2].ctm, Matrix::IDENTITY);
    }

    #[test]
    fn clips_deferred_and_scoped() {
        let v =
            execute(b"q 0 0 1 1 re W f 0 0 6 6 re S Q q 1 1 m 2 2 l W* n /I Do Q /S sh").unwrap();
        assert_eq!(
            v.iter().map(|p| p.clip_active).collect::<Vec<_>>(),
            [false, true, true, false]
        );
        assert_eq!(v[1].path_bounds.unwrap().max, [6., 6.]);
        assert_eq!(v[1].mode, Mode::StrokeUnexpanded);
        assert_eq!(v[2].mode, Mode::XObjectUnresolved);
        assert_eq!(v[3].mode, Mode::ShadingUnresolved);
    }

    #[test]
    fn text_clip_at_et_and_unresolved_resources() {
        let v =
            execute(b"q /A gs BT 7 Tr (x) Tj 0 Tr [(y)] TJ ET /Image Do Q 0 0 1 1 re f").unwrap();
        assert_eq!(v[0].mode, Mode::TextUnresolved);
        assert!(
            v[..3]
                .iter()
                .all(|p| p.path_bounds.is_none() && p.external_state)
        );
        assert!(!v[1].clip_active);
        assert!(v[2].clip_active);
        assert!(!v[3].clip_active && !v[3].external_state);
    }

    #[test]
    fn closing_strokes_curves_and_discard() {
        for op in ["S", "s", "B", "B*", "b", "b*"] {
            let raw =
                format!("90 90 1 1 re n 0 0 m 0 4 4 4 4 0 c h 0 0 m 9 0 0 0 v -9 0 0 0 y {op}");
            let v = execute(raw.as_bytes()).unwrap();
            assert_eq!(v.len(), 1);
            let b = v[0].path_bounds.unwrap();
            assert!((b.min[0] + 4.).abs() < 1e-12 && (b.max[0] - 4.).abs() < 1e-12);
            assert_eq!(b.max[1], 3.);
            assert_eq!(
                v[0].mode,
                if op.eq_ignore_ascii_case("s") {
                    Mode::StrokeUnexpanded
                } else {
                    Mode::FillAndStrokeUnexpanded {
                        even_odd: op.ends_with('*'),
                    }
                }
            );
        }
        assert_eq!(execute(b"1 1 m f").unwrap()[0].path_bounds, None);
    }

    #[test]
    fn reject_partial_or_unsupported_programs() {
        for raw in [
            "Q",
            "q",
            "q 1 1 m Q",
            "2 3 l S",
            "0 1 m W 2 3 l f",
            "1 m f",
            "0 0 m 1 /bad l f",
            "0 0 1 1 re",
            "1 2 2 4 0 0 cm",
            "-1 w",
            "0 M",
            "101 i",
            "/P BMC EMC",
            "BI ID x EI",
            "1 2 ZZ",
        ] {
            assert!(execute(raw.as_bytes()).is_err(), "{raw}");
        }
        let huge = "9".repeat(400);
        assert!(matches!(
            execute(format!("{huge} 1 m S").as_bytes()),
            Err(VmError::InvalidNumber(0))
        ));
        let large = "9".repeat(200);
        let raw = format!("{large} 0 0 1 0 0 cm {large} 0 m f");
        assert!(matches!(
            execute(raw.as_bytes()),
            Err(VmError::Geometry(1, GeometryError::NonFinite))
        ));
    }
}
