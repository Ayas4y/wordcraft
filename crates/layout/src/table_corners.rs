//! Rounded table corners: fragment clipping and outer border path construction.
//!
//! Only a table's four outer corners round; inner gridlines and cell corners stay square.
//! Cell/table shading, cell background pictures and inner gridlines are clipped to the rounded
//! fragment outline, while the outer borders are stroked unclipped along the rounded centreline
//! (with concentric parallel curves for double and triple borders).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use wordcraft_doc::connector::LineCap;
use wordcraft_doc::graphic::PathSeg;
use wordcraft_doc::props::{Border, BorderStyle, Rgb};
use wordcraft_geom::Rect;

use crate::Placed;
use crate::display::Stroke;
use crate::table::RowLayout;

/// Tolerance for classifying a cell border rule as lying on a fragment's outer edge (points).
const EDGE_EPS: f32 = 0.25;

/// Tolerance for joining consecutive perimeter segments (points).
const JOIN_EPS: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BorderSide {
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RowItemRole {
    /// Direct cell/table shading or cell background picture.
    CellBg,
    /// Cell content (paragraphs, objects, nested tables).
    Content,
    /// Direct cell border with its unextended span along the edge (`[x0, x1]` for Top/Bottom,
    /// `[y0, y1]` relative to the row's top for Left/Right).
    CellBorder { side: BorderSide, start: f32, end: f32 },
    /// Cell hit-testing area (`Placed::Cell`).
    CellArea,
}

pub(crate) struct TableFragment<'a> {
    pub rows: &'a [RowLayout],
    pub origin: (f32, f32),
    pub width: f32,
    /// The whole table's drawn radii ([`crate::table::TableLayout::radii`]), the same on every
    /// fragment, so a page break doesn't change how round the real corners are.
    pub radii: Option<[f32; 4]>,
    pub has_top_corners: bool,
    pub has_bottom_corners: bool,
}

/// Physical corner radii `[top_left, top_right, bottom_right, bottom_left]` of a table fragment:
/// the whole table's drawn radii, with the corners on break edges square.
pub(crate) fn fragment_radii(radii: Option<[f32; 4]>, ends: (bool, bool)) -> [f32; 4] {
    let Some([tl, tr, br, bl]) = radii else { return [0.0; 4] };
    let (top, bottom) = ends;
    [if top { tl } else { 0.0 }, if top { tr } else { 0.0 }, if bottom { br } else { 0.0 }, if bottom { bl } else { 0.0 }]
}

/// Emit one placed table fragment (whole table or one page/column slice of a split table).
///
/// Square fragments take the fast path and emit each row's items unchanged. Rounded fragments
/// clip cell/table shading, cell background pictures, direct paragraph fills and inner gridlines
/// to the rounded outline, keep content lines/objects/cells at top level for hit-testing and PDF
/// tagging, and stroke the outer borders unclipped along the rounded centreline.
pub(crate) fn emit_table_fragment(frag: TableFragment<'_>, out: &mut Vec<Placed>) {
    if frag.rows.is_empty() {
        return;
    }
    let height: f32 = frag.rows.iter().map(|r| r.height).sum();
    let radii = fragment_radii(frag.radii, (frag.has_top_corners, frag.has_bottom_corners));
    if radii.iter().all(|&r| r <= 0.0) {
        let mut y = frag.origin.1;
        for row in frag.rows {
            for it in &row.items {
                let mut it = it.clone();
                it.translate(frag.origin.0, y);
                out.push(it);
            }
            y += row.height;
        }
        return;
    }

    // A fragment shorter than its real corners (a tall end row split across pages) is drawn as
    // a slice of the taller outline, cut off at the break, so the corners keep their radius.
    let ext = ((radii[0] + radii[3]).max(radii[1] + radii[2]) - height).max(0.0);
    let up = if frag.has_top_corners { 0.0 } else { ext };
    let full = height + ext;

    let mut bg_items = Vec::new();
    let mut content_items = Vec::new();
    let mut inner_rules = Vec::new();
    let mut outer = OuterEdges::default();

    let mut row_y = up;
    for row in frag.rows {
        for (idx, it) in row.items.iter().enumerate() {
            let role = row.roles.get(idx).copied().unwrap_or(RowItemRole::Content);
            let mut moved = it.clone();
            moved.translate(0.0, row_y);
            match role {
                RowItemRole::CellBg => bg_items.push(moved),
                RowItemRole::Content => {
                    // Direct paragraph shading inside a corner cell should also stay inside the
                    // rounded outline; nested tables carry their own RoundedClip/StrokePath.
                    if matches!(moved, Placed::Fill { .. }) {
                        bg_items.push(moved);
                    } else {
                        content_items.push(moved);
                    }
                }
                RowItemRole::CellArea => content_items.push(moved),
                RowItemRole::CellBorder { side, start, end } => {
                    if let Placed::Rule { x0, y0, x1, y1, border } = moved {
                        if !classify_outer_rule(side, (start, end, row_y), (x0, y0, x1, y1), (frag.width, full), border, &mut outer) {
                            inner_rules.push(Placed::Rule { x0, y0, x1, y1, border });
                        }
                    } else {
                        inner_rules.push(moved);
                    }
                }
            }
        }
        row_y += row.height;
    }

    let (ox, oy) = (frag.origin.0, frag.origin.1 - up);
    let frame = Rect::new(ox, oy, frag.width, full);
    // Room outside the frame for the thickest outer border (12 pt triple lines reach ~25 pt).
    const PAD: f32 = 40.0;
    let cut_off = Rect::new(
        ox - PAD,
        frag.origin.1 - if frag.has_top_corners { PAD } else { 0.0 },
        frag.width + 2.0 * PAD,
        height + if frag.has_top_corners { PAD } else { 0.0 } + if frag.has_bottom_corners { PAD } else { 0.0 },
    );
    let push_cut = |items: Vec<Placed>, out: &mut Vec<Placed>| {
        if ext > 0.0 {
            out.push(Placed::Clip { rect: cut_off, spin: wordcraft_geom::Spin::default(), items });
        } else {
            out.extend(items);
        }
    };
    if !bg_items.is_empty() {
        for it in &mut bg_items {
            it.translate(ox, oy);
        }
        push_cut(vec![Placed::RoundedClip { rect: frame, radii, items: bg_items }], out);
    }
    for mut it in content_items {
        it.translate(ox, oy);
        out.push(it);
    }
    let mut deco = Vec::new();
    if !inner_rules.is_empty() {
        for it in &mut inner_rules {
            it.translate(ox, oy);
        }
        deco.push(Placed::RoundedClip { rect: frame, radii, items: inner_rules });
    }
    for mut stroke in build_outer_borders(frag.width, full, radii, &outer) {
        stroke.translate(ox, oy);
        deco.push(stroke);
    }
    if !deco.is_empty() {
        push_cut(deco, out);
    }
}

#[derive(Clone, Copy, Debug)]
struct EdgeSeg {
    start: f32,
    end: f32,
    border: Border,
}

#[derive(Default)]
struct OuterEdges {
    top: Vec<EdgeSeg>,
    right: Vec<EdgeSeg>,
    bottom: Vec<EdgeSeg>,
    left: Vec<EdgeSeg>,
}

/// If a cell border rule sits on one of the fragment's four outer edges, record it in `outer` and
/// return `true`; otherwise return `false` (inner gridline).
fn classify_outer_rule(
    side: BorderSide,
    span: (f32, f32, f32),
    coords: (f32, f32, f32, f32),
    dims: (f32, f32),
    border: Border,
    outer: &mut OuterEdges,
) -> bool {
    let (start, end, row_y) = span;
    let (x0, y0, x1, y1) = coords;
    let (w, h) = dims;
    match side {
        BorderSide::Top if y0.abs() <= EDGE_EPS && y1.abs() <= EDGE_EPS => {
            let (a, b) = (start.min(end).clamp(0.0, w), start.max(end).clamp(0.0, w));
            if b > a {
                outer.top.push(EdgeSeg { start: a, end: b, border });
            }
            true
        }
        BorderSide::Bottom if (y0 - h).abs() <= EDGE_EPS && (y1 - h).abs() <= EDGE_EPS => {
            let (a, b) = (start.min(end).clamp(0.0, w), start.max(end).clamp(0.0, w));
            if b > a {
                outer.bottom.push(EdgeSeg { start: a, end: b, border });
            }
            true
        }
        BorderSide::Left if x0.abs() <= EDGE_EPS && x1.abs() <= EDGE_EPS => {
            let (a, b) = ((row_y + start.min(end)).clamp(0.0, h), (row_y + start.max(end)).clamp(0.0, h));
            if b > a {
                outer.left.push(EdgeSeg { start: a, end: b, border });
            }
            true
        }
        BorderSide::Right if (x0 - w).abs() <= EDGE_EPS && (x1 - w).abs() <= EDGE_EPS => {
            let (a, b) = ((row_y + start.min(end)).clamp(0.0, h), (row_y + start.max(end)).clamp(0.0, h));
            if b > a {
                outer.right.push(EdgeSeg { start: a, end: b, border });
            }
            true
        }
        _ => false,
    }
}

/// Sort segments ascending along an edge and coalesce touching runs with identical borders.
fn normalize_edge(segs: &[EdgeSeg]) -> Vec<EdgeSeg> {
    let mut sorted = segs.to_vec();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start).then_with(|| a.end.total_cmp(&b.end)));
    let mut out: Vec<EdgeSeg> = Vec::with_capacity(sorted.len());
    for seg in sorted {
        match out.last_mut() {
            Some(last) if last.border == seg.border && seg.start <= last.end + JOIN_EPS => {
                last.end = last.end.max(seg.end);
            }
            _ => out.push(seg),
        }
    }
    out
}

fn border_touching(segs: &[EdgeSeg], pos: f32) -> Option<Border> {
    segs.iter().find(|s| pos >= s.start - EDGE_EPS && pos <= s.end + EDGE_EPS).map(|s| s.border)
}

#[derive(Clone, Copy, Debug)]
enum Piece {
    /// Straight portion of an outer edge in clockwise order (`t0 -> t1`).
    Straight {
        side: BorderSide,
        t0: f32,
        t1: f32,
        /// Corner radii `(start_r, end_r)` at the two ends of this edge, used when offsetting
        /// square vs rounded corners.
        start_r: f32,
        end_r: f32,
        at_start_corner: bool,
        at_end_corner: bool,
        border: Border,
    },
    /// Clockwise circular arc (`a0 < a1`, angles in radians in screen coordinates: 0 = +x, pi/2 = +y).
    Arc { cx: f32, cy: f32, r: f32, a0: f32, a1: f32, border: Border },
}

impl Piece {
    fn border(&self) -> Border {
        match *self {
            Piece::Straight { border, .. } | Piece::Arc { border, .. } => border,
        }
    }

    fn nominal_endpoints(&self, w: f32, h: f32) -> ((f32, f32), (f32, f32)) {
        match *self {
            Piece::Straight { side, t0, t1, .. } => match side {
                BorderSide::Top => ((t0, 0.0), (t1, 0.0)),
                BorderSide::Right => ((w, t0), (w, t1)),
                BorderSide::Bottom => ((t0, h), (t1, h)),
                BorderSide::Left => ((0.0, t0), (0.0, t1)),
            },
            Piece::Arc { cx, cy, r, a0, a1, .. } => ((cx + r * a0.cos(), cy + r * a0.sin()), (cx + r * a1.cos(), cy + r * a1.sin())),
        }
    }
}

/// Push corner arc pieces (either one 90° arc when both incident borders match, or 45° halves).
fn push_corner_arc(pieces: &mut Vec<Piece>, center: (f32, f32), r: f32, a0: f32, first: Option<Border>, second: Option<Border>) {
    if r <= 0.0 {
        return;
    }
    let (cx, cy) = center;
    let mid = a0 + FRAC_PI_4;
    let a1 = a0 + FRAC_PI_2;
    match (first, second) {
        (Some(a), Some(b)) if a == b => {
            pieces.push(Piece::Arc { cx, cy, r, a0, a1, border: a });
        }
        (Some(a), Some(b)) => {
            pieces.push(Piece::Arc { cx, cy, r, a0, a1: mid, border: a });
            pieces.push(Piece::Arc { cx, cy, r, a0: mid, a1, border: b });
        }
        (Some(a), None) => {
            pieces.push(Piece::Arc { cx, cy, r, a0, a1: mid, border: a });
        }
        (None, Some(b)) => {
            pieces.push(Piece::Arc { cx, cy, r, a0: mid, a1, border: b });
        }
        (None, None) => {}
    }
}

/// Build the clockwise list of straight and arc pieces around `(0, 0) .. (w, h)`.
fn perimeter_pieces(w: f32, h: f32, radii: [f32; 4], outer: &OuterEdges) -> Vec<Piece> {
    let [tl, tr, br, bl] = radii;
    let top = normalize_edge(&outer.top);
    let right = normalize_edge(&outer.right);
    let bottom = normalize_edge(&outer.bottom);
    let left = normalize_edge(&outer.left);

    let mut pieces = Vec::new();

    // 1. Top edge: x from tl to w - tr.
    for seg in &top {
        let a = seg.start.max(tl);
        let b = seg.end.min(w - tr);
        if b > a + 1e-4 {
            pieces.push(Piece::Straight {
                side: BorderSide::Top,
                t0: a,
                t1: b,
                start_r: tl,
                end_r: tr,
                at_start_corner: (a - tl).abs() <= EDGE_EPS,
                at_end_corner: (b - (w - tr)).abs() <= EDGE_EPS,
                border: seg.border,
            });
        }
    }
    // 2. Top-right corner: -pi/2 -> 0.
    push_corner_arc(&mut pieces, (w - tr, tr), tr, -FRAC_PI_2, border_touching(&top, w), border_touching(&right, 0.0));

    // 3. Right edge: y from tr to h - br.
    for seg in &right {
        let a = seg.start.max(tr);
        let b = seg.end.min(h - br);
        if b > a + 1e-4 {
            pieces.push(Piece::Straight {
                side: BorderSide::Right,
                t0: a,
                t1: b,
                start_r: tr,
                end_r: br,
                at_start_corner: (a - tr).abs() <= EDGE_EPS,
                at_end_corner: (b - (h - br)).abs() <= EDGE_EPS,
                border: seg.border,
            });
        }
    }
    // 4. Bottom-right corner: 0 -> pi/2.
    push_corner_arc(&mut pieces, (w - br, h - br), br, 0.0, border_touching(&right, h), border_touching(&bottom, w));

    // 5. Bottom edge (clockwise: x from w - br down to bl).
    for seg in bottom.iter().rev() {
        let lo = seg.start.max(bl);
        let hi = seg.end.min(w - br);
        if hi > lo + 1e-4 {
            pieces.push(Piece::Straight {
                side: BorderSide::Bottom,
                t0: hi,
                t1: lo,
                start_r: br,
                end_r: bl,
                at_start_corner: (hi - (w - br)).abs() <= EDGE_EPS,
                at_end_corner: (lo - bl).abs() <= EDGE_EPS,
                border: seg.border,
            });
        }
    }
    // 6. Bottom-left corner: pi/2 -> pi.
    push_corner_arc(&mut pieces, (bl, h - bl), bl, FRAC_PI_2, border_touching(&bottom, 0.0), border_touching(&left, h));

    // 7. Left edge (clockwise: y from h - bl down to tl).
    for seg in left.iter().rev() {
        let lo = seg.start.max(tl);
        let hi = seg.end.min(h - bl);
        if hi > lo + 1e-4 {
            pieces.push(Piece::Straight {
                side: BorderSide::Left,
                t0: hi,
                t1: lo,
                start_r: bl,
                end_r: tl,
                at_start_corner: (hi - (h - bl)).abs() <= EDGE_EPS,
                at_end_corner: (lo - tl).abs() <= EDGE_EPS,
                border: seg.border,
            });
        }
    }
    // 8. Top-left corner: pi -> 3*pi/2.
    push_corner_arc(&mut pieces, (tl, tl), tl, PI, border_touching(&left, 0.0), border_touching(&top, 0.0));

    pieces
}

fn points_join(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() <= JOIN_EPS && (a.1 - b.1).abs() <= JOIN_EPS
}

/// Group consecutive perimeter pieces with identical borders and matching endpoints into runs.
fn group_runs(pieces: Vec<Piece>, w: f32, h: f32) -> Vec<(Vec<Piece>, Border, bool)> {
    if pieces.is_empty() {
        return Vec::new();
    }
    let mut runs: Vec<(Vec<Piece>, Border, bool)> = Vec::new();
    for piece in pieces {
        let b = piece.border();
        let (p_start, _) = piece.nominal_endpoints(w, h);
        let joins_prev =
            runs.last().is_some_and(|(prev, pb, _)| *pb == b && prev.last().is_some_and(|last| points_join(last.nominal_endpoints(w, h).1, p_start)));
        if joins_prev && let Some((prev, _, _)) = runs.last_mut() {
            prev.push(piece);
        } else {
            runs.push((vec![piece], b, false));
        }
    }
    // Wrap seam: if the last piece connects back to the first piece with the same border, join them.
    if runs.len() == 1 {
        if let Some((list, _, closed)) = runs.first_mut()
            && let (Some(first), Some(last)) = (list.first(), list.last())
            && points_join(last.nominal_endpoints(w, h).1, first.nominal_endpoints(w, h).0)
        {
            *closed = true;
        }
    } else if runs.len() > 1 {
        let wraps = runs.last().zip(runs.first()).is_some_and(|((last_list, lb, _), (first_list, fb, _))| {
            lb == fb
                && last_list
                    .last()
                    .zip(first_list.first())
                    .is_some_and(|(l, f)| points_join(l.nominal_endpoints(w, h).1, f.nominal_endpoints(w, h).0))
        });
        if wraps
            && let Some((mut tail, _, _)) = runs.pop()
            && let Some((head, _, _)) = runs.first_mut()
        {
            tail.append(head);
            *head = tail;
        }
    }
    runs
}

/// Build all outer border `Placed::StrokePath` items for a rounded table fragment.
fn build_outer_borders(w: f32, h: f32, radii: [f32; 4], outer: &OuterEdges) -> Vec<Placed> {
    let pieces = perimeter_pieces(w, h, radii, outer);
    let runs = group_runs(pieces, w, h);
    let mut out = Vec::new();
    for (run, border, closed) in runs {
        let bw = crate::display::rule_width(&border);
        let color = border.color.unwrap_or(Rgb::BLACK);
        match border.style {
            BorderStyle::Double => {
                let off = bw * 0.9;
                for d in [off, -off] {
                    let segs = offset_run_segs(&run, w, h, d, closed);
                    if !segs.is_empty() {
                        out.push(Placed::StrokePath { segs, width: bw * 0.6, color, dash: Vec::new(), cap: LineCap::Flat });
                    }
                }
            }
            BorderStyle::Triple => {
                let off = bw * 1.8;
                for d in [off, 0.0, -off] {
                    let segs = offset_run_segs(&run, w, h, d, closed);
                    if !segs.is_empty() {
                        out.push(Placed::StrokePath { segs, width: bw * 0.6, color, dash: Vec::new(), cap: LineCap::Flat });
                    }
                }
            }
            BorderStyle::Wave => {
                let amp = (bw * 1.2).max(0.8);
                let segs = wave_run_segs(&run, w, h, amp);
                if !segs.is_empty() {
                    out.push(Placed::StrokePath { segs, width: bw * 0.8, color, dash: Vec::new(), cap: LineCap::Round });
                }
            }
            style => {
                let dash = border_dash(style, bw);
                let segs = offset_run_segs(&run, w, h, 0.0, closed);
                if !segs.is_empty() {
                    out.push(Placed::StrokePath { segs, width: bw, color, dash, cap: LineCap::Flat });
                }
            }
        }
    }
    out
}

fn border_dash(style: BorderStyle, width: f32) -> Vec<f32> {
    let stroke = match style {
        BorderStyle::Dotted => Stroke::BorderDotted,
        BorderStyle::Dashed => Stroke::BorderDashed,
        BorderStyle::DotDash => Stroke::BorderDotDash,
        _ => return Vec::new(),
    };
    stroke.dashes().unwrap_or(&[]).iter().map(|&k| k * width).collect()
}

/// Distance from the nominal corner to where a straight edge meets the offset corner:
/// the arc tangent `r` when a positive-radius offset arc exists, else `-d` (the offset miter).
fn corner_inset(r: f32, d: f32) -> f32 {
    if r > 0.0 && r + d > 0.0 { r } else { -d }
}

/// Convert a single straight piece shifted outward by `d` into its `(start, end)` points.
fn offset_straight(piece: Piece, w: f32, h: f32, d: f32) -> Option<((f32, f32), (f32, f32))> {
    let Piece::Straight { side, t0, t1, start_r, end_r, at_start_corner, at_end_corner, .. } = piece else {
        return None;
    };
    let (a, b) = match side {
        BorderSide::Top => {
            let x0 = if at_start_corner { corner_inset(start_r, d) } else { t0 };
            let x1 = if at_end_corner { w - corner_inset(end_r, d) } else { t1 };
            if x1 <= x0 + 1e-4 {
                return None;
            }
            ((x0, -d), (x1, -d))
        }
        BorderSide::Right => {
            let y0 = if at_start_corner { corner_inset(start_r, d) } else { t0 };
            let y1 = if at_end_corner { h - corner_inset(end_r, d) } else { t1 };
            if y1 <= y0 + 1e-4 {
                return None;
            }
            ((w + d, y0), (w + d, y1))
        }
        BorderSide::Bottom => {
            let x0 = if at_start_corner { w - corner_inset(start_r, d) } else { t0 };
            let x1 = if at_end_corner { corner_inset(end_r, d) } else { t1 };
            if x0 <= x1 + 1e-4 {
                return None;
            }
            ((x0, h + d), (x1, h + d))
        }
        BorderSide::Left => {
            let y0 = if at_start_corner { h - corner_inset(start_r, d) } else { t0 };
            let y1 = if at_end_corner { corner_inset(end_r, d) } else { t1 };
            if y0 <= y1 + 1e-4 {
                return None;
            }
            ((-d, y0), (-d, y1))
        }
    };
    Some((a, b))
}

/// Exact cubic Bezier endpoints and control points for a clockwise circular arc (`a1 - a0 <= pi/2`).
fn arc_cubic(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> ((f32, f32), (f32, f32), (f32, f32), (f32, f32)) {
    let delta = a1 - a0;
    let k = (4.0 / 3.0) * (delta / 4.0).tan();
    let (c0, s0) = (a0.cos(), a0.sin());
    let (c1, s1) = (a1.cos(), a1.sin());
    let p0 = (cx + r * c0, cy + r * s0);
    let p3 = (cx + r * c1, cy + r * s1);
    let p1 = (p0.0 - k * r * s0, p0.1 + k * r * c0);
    let p2 = (p3.0 + k * r * s1, p3.1 - k * r * c1);
    (p0, p1, p2, p3)
}

/// Convert a contiguous run of pieces offset outward by `d` into `Vec<PathSeg>`.
fn offset_run_segs(run: &[Piece], w: f32, h: f32, d: f32, closed: bool) -> Vec<PathSeg> {
    let mut segs = Vec::new();
    let mut cur: Option<(f32, f32)> = None;
    for &piece in run {
        match piece {
            Piece::Straight { .. } => {
                let Some((p0, p1)) = offset_straight(piece, w, h, d) else { continue };
                if cur.is_none_or(|c| !points_join(c, p0)) {
                    segs.push(PathSeg::Move(p0.0, p0.1));
                }
                segs.push(PathSeg::Line(p1.0, p1.1));
                cur = Some(p1);
            }
            Piece::Arc { cx, cy, r, a0, a1, .. } => {
                let r_off = r + d;
                if r_off <= 1e-4 {
                    continue;
                }
                let (p0, p1, p2, p3) = arc_cubic(cx, cy, r_off, a0, a1);
                if cur.is_none_or(|c| !points_join(c, p0)) {
                    segs.push(PathSeg::Move(p0.0, p0.1));
                }
                segs.push(PathSeg::Cubic(p1.0, p1.1, p2.0, p2.1, p3.0, p3.1));
                cur = Some(p3);
            }
        }
    }
    if closed && !segs.is_empty() {
        segs.push(PathSeg::Close);
    }
    segs
}

/// Convert a run of pieces into a wavy path oscillating by `amp` across the outward normal.
fn wave_run_segs(run: &[Piece], w: f32, h: f32, amp: f32) -> Vec<PathSeg> {
    let step = (amp * 2.0).max(1.0);
    let mut segs = Vec::new();
    let mut up = true;
    let mut started = false;
    for &piece in run {
        match piece {
            Piece::Straight { .. } => {
                let Some((p0, p1)) = offset_straight(piece, w, h, 0.0) else { continue };
                let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
                let len = dx.hypot(dy);
                if len < 1e-3 {
                    continue;
                }
                let (ux, uy) = (dx / len, dy / len);
                let (nx, ny) = (uy, -ux);
                if !started {
                    segs.push(PathSeg::Move(p0.0, p0.1));
                    started = true;
                }
                let mut t = 0.0f32;
                let mut prev = p0;
                while t < len && t < 20_000.0 {
                    let nt = (t + step).min(len);
                    let mid = (t + nt) * 0.5;
                    let sign = if up { 1.0 } else { -1.0 };
                    let ctrl = (p0.0 + ux * mid + nx * amp * sign, p0.1 + uy * mid + ny * amp * sign);
                    let end = (p0.0 + ux * nt, p0.1 + uy * nt);
                    push_quad_as_cubic(&mut segs, prev, ctrl, end);
                    prev = end;
                    t = nt;
                    up = !up;
                }
            }
            Piece::Arc { cx, cy, r, a0, a1, .. } => {
                let arc_len = r * (a1 - a0).abs();
                if arc_len < 1e-3 {
                    continue;
                }
                let steps = ((arc_len / step).ceil() as usize).clamp(1, 256);
                let da = (a1 - a0) / steps as f32;
                let start = (cx + r * a0.cos(), cy + r * a0.sin());
                if !started {
                    segs.push(PathSeg::Move(start.0, start.1));
                    started = true;
                }
                let mut prev = start;
                for i in 0..steps {
                    let ta = a0 + da * i as f32;
                    let tb = a0 + da * (i + 1) as f32;
                    let tm = 0.5 * (ta + tb);
                    let sign = if up { 1.0 } else { -1.0 };
                    let rm = (r + amp * sign).max(0.0);
                    let ctrl = (cx + rm * tm.cos(), cy + rm * tm.sin());
                    let end = (cx + r * tb.cos(), cy + r * tb.sin());
                    push_quad_as_cubic(&mut segs, prev, ctrl, end);
                    prev = end;
                    up = !up;
                }
            }
        }
    }
    segs
}

/// Degree-elevate a quadratic Bezier `(p0, ctrl, p2)` to an exact cubic Bezier.
fn push_quad_as_cubic(segs: &mut Vec<PathSeg>, p0: (f32, f32), ctrl: (f32, f32), p2: (f32, f32)) {
    let c1 = (p0.0 + (2.0 / 3.0) * (ctrl.0 - p0.0), p0.1 + (2.0 / 3.0) * (ctrl.1 - p0.1));
    let c2 = (p2.0 + (2.0 / 3.0) * (ctrl.0 - p2.0), p2.1 + (2.0 / 3.0) * (ctrl.1 - p2.1));
    segs.push(PathSeg::Cubic(c1.0, c1.1, c2.0, c2.1, p2.0, p2.1));
}
