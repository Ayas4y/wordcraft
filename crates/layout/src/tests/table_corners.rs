use super::*;
use wordcraft_doc::graphic::PathSeg;
use wordcraft_doc::props::{Border, BorderStyle, Borders, CornerRadius, HeightRule, Rgb};

fn make_table_doc(rows: usize, cols: usize, radius: Option<CornerRadius>) -> Document {
    let mut doc = Document::from_text("");
    let mut t = Table::new(rows, cols, 240.0);
    t.props.borders = Some(Borders::all(Border::single(1.0)));
    t.props.corner_radius = radius;
    for r in 0..rows {
        t.rows[r].props.height = Some(30.0);
        t.rows[r].props.height_rule = HeightRule::AtLeast;
        for c in 0..cols {
            t.rows[r].cells[c].props.shading = Some(Rgb(0x30, 0x60, 0xA0));
            t.rows[r].cells[c].blocks = vec![Block::Para(Paragraph::with_text(&format!("R{r}C{c}"), Default::default())).into()];
        }
    }
    doc.body = vec![Block::Table(t).into()];
    doc
}

#[test]
fn rounded_table_emits_rounded_clip_and_curved_outer_border() {
    let square = lay(&make_table_doc(2, 2, None));
    assert!(!square.pages[0].items.iter().any(|it| matches!(it, Placed::RoundedClip { .. } | Placed::StrokePath { .. })));

    let zero = lay(&make_table_doc(2, 2, Some(CornerRadius::ZERO)));
    assert!(!zero.pages[0].items.iter().any(|it| matches!(it, Placed::RoundedClip { .. } | Placed::StrokePath { .. })));

    let rounded = lay(&make_table_doc(2, 2, Some(CornerRadius::uniform(10.0))));
    let items = &rounded.pages[0].items;
    let clips: Vec<(Rect, [f32; 4])> = items
        .iter()
        .filter_map(|it| match it {
            Placed::RoundedClip { rect, radii, .. } => Some((*rect, *radii)),
            _ => None,
        })
        .collect();
    assert!(!clips.is_empty(), "rounded table must emit a RoundedClip for shading and inner gridlines");
    let (frame, radii) = clips[0];
    assert!(radii.iter().all(|&r| r > 0.0), "all 4 corners rounded: {radii:?}");

    let strokes: Vec<&[PathSeg]> = items
        .iter()
        .filter_map(|it| match it {
            Placed::StrokePath { segs, .. } => Some(segs.as_slice()),
            _ => None,
        })
        .collect();
    assert_eq!(strokes.len(), 1, "uniform outer border emits one continuous path");
    let cubics: Vec<_> = strokes[0].iter().filter(|s| matches!(s, PathSeg::Cubic(..))).collect();
    assert_eq!(cubics.len(), 4, "four rounded corner arcs");
    // Every point of the outer border path stays inside the square frame (no protrusion outside
    // the sharp corner) and does not touch the sharp corner vertex itself.
    for seg in strokes[0] {
        match *seg {
            PathSeg::Move(x, y) | PathSeg::Line(x, y) => {
                assert!(x >= frame.x - 0.01 && x <= frame.right() + 0.01);
                assert!(y >= frame.y - 0.01 && y <= frame.bottom() + 0.01);
                let at_tl = (x - frame.x).abs() < 0.5 && (y - frame.y).abs() < 0.5;
                assert!(!at_tl, "rounded border must curve inside the top-left corner, not touch ({x}, {y})");
            }
            PathSeg::Cubic(x1, y1, x2, y2, x, y) => {
                for (px, py) in [(x1, y1), (x2, y2), (x, y)] {
                    assert!(px >= frame.x - 0.01 && px <= frame.right() + 0.01);
                    assert!(py >= frame.y - 0.01 && py <= frame.bottom() + 0.01);
                }
            }
            PathSeg::Close => {}
        }
    }
}

#[test]
fn borderless_rounded_table_still_clips_shading() {
    let mut doc = make_table_doc(2, 2, Some(CornerRadius::uniform(10.0)));
    if let Block::Table(t) = Arc::make_mut(&mut doc.body[0]) {
        t.props.style = None;
        t.props.borders = Some(Borders::all(Border { style: BorderStyle::None, width: 0.0, color: None, space: 0.0 }));
    }
    let laid = lay(&doc);
    assert!(
        laid.pages[0].items.iter().any(|it| matches!(it, Placed::RoundedClip { radii, .. } if radii.iter().all(|&r| r > 0.0))),
        "borderless shaded table must still emit RoundedClip"
    );
    assert!(!laid.pages[0].items.iter().any(|it| matches!(it, Placed::StrokePath { .. })), "borderless table must not emit outer border strokes");
}

#[test]
fn double_outer_border_emits_two_concentric_rounded_paths() {
    let mut doc = make_table_doc(2, 2, Some(CornerRadius::uniform(10.0)));
    if let Block::Table(t) = Arc::make_mut(&mut doc.body[0]) {
        t.props.borders = Some(Borders::all(Border { style: BorderStyle::Double, width: 2.0, color: Some(Rgb::BLACK), space: 0.0 }));
    }
    let laid = lay(&doc);
    let paths: Vec<&[PathSeg]> = laid.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Placed::StrokePath { segs, .. } => Some(segs.as_slice()),
            _ => None,
        })
        .collect();
    assert_eq!(paths.len(), 2, "double outer border emits outer and inner concentric paths");
    let b0 = crate::placed::segs_bounds(paths[0]);
    let b1 = crate::placed::segs_bounds(paths[1]);
    assert!(b0.w > b1.w && b0.h > b1.h, "outer concentric border must be strictly larger than inner: {b0:?} vs {b1:?}");
}

#[test]
fn rtl_table_mirrors_logical_corner_radii() {
    let asym = CornerRadius { top_start: 12.0, top_end: 0.0, bottom_end: 0.0, bottom_start: 0.0 };
    let mut ltr_doc = make_table_doc(2, 2, Some(asym));
    let mut rtl_doc = make_table_doc(2, 2, Some(asym));
    if let Block::Table(t) = Arc::make_mut(&mut rtl_doc.body[0]) {
        t.props.bidi_visual = true;
    }
    let first_radii = |doc: &mut Document| {
        lay(doc).pages[0]
            .items
            .iter()
            .find_map(|it| match it {
                Placed::RoundedClip { radii, .. } => Some(*radii),
                _ => None,
            })
            .expect("RoundedClip")
    };
    let ltr = first_radii(&mut ltr_doc);
    let rtl = first_radii(&mut rtl_doc);
    assert!(ltr[0] > 0.0 && ltr[1] == 0.0 && ltr[2] == 0.0 && ltr[3] == 0.0, "LTR top-start is top-left: {ltr:?}");
    assert!(rtl[0] == 0.0 && rtl[1] > 0.0 && rtl[2] == 0.0 && rtl[3] == 0.0, "RTL top-start is top-right: {rtl:?}");
}

#[test]
fn split_table_rounds_only_real_outer_corners() {
    let mut doc = make_table_doc(18, 2, Some(CornerRadius::uniform(10.0)));
    doc.last_section.page_h = 260.0;
    doc.last_section.margin_top = 36.0;
    doc.last_section.margin_bottom = 36.0;
    if let Block::Table(t) = Arc::make_mut(&mut doc.body[0]) {
        t.rows[0].props.header = true;
    }
    let laid = lay(&doc);
    assert!(laid.pages.len() >= 3, "expected at least 3 pages for split table, got {}", laid.pages.len());

    let page_radii = |pi: usize| -> Option<[f32; 4]> {
        laid.pages[pi].items.iter().find_map(|it| match it {
            Placed::RoundedClip { radii, .. } => Some(*radii),
            _ => None,
        })
    };
    let first = page_radii(0).expect("first fragment has top rounded corners");
    assert!(first[0] > 0.0 && first[1] > 0.0, "first fragment rounds top corners: {first:?}");
    assert!(first[2] == 0.0 && first[3] == 0.0, "first fragment break edge stays square: {first:?}");

    assert!(page_radii(1).is_none(), "middle fragment has no rounded corners (break edges on both ends)");

    let last = page_radii(laid.pages.len() - 1).expect("last fragment has bottom rounded corners");
    assert!(last[0] == 0.0 && last[1] == 0.0, "last fragment break edge (even with repeated header) stays square: {last:?}");
    assert!(last[2] > 0.0 && last[3] > 0.0, "last fragment rounds bottom corners: {last:?}");
}

#[test]
fn page_break_keeps_the_real_corners_as_round_as_unsplit() {
    // Tall first and last rows, short middle rows: a page break leaves a short row at the end of
    // the first fragment, which must not shrink the radius of the table's real top corners.
    let make = |page_h: f32| {
        let mut doc = make_table_doc(14, 2, Some(CornerRadius::uniform(20.0)));
        doc.last_section.page_h = page_h;
        doc.last_section.margin_top = 36.0;
        doc.last_section.margin_bottom = 36.0;
        if let Block::Table(t) = Arc::make_mut(&mut doc.body[0]) {
            let last = t.rows.len() - 1;
            for (r, row) in t.rows.iter_mut().enumerate() {
                row.props.height = Some(if r == 0 || r == last { 60.0 } else { 20.0 });
            }
        }
        lay(&doc)
    };
    let top_radius = |laid: &DocLayout| {
        laid.pages[0].items.iter().find_map(|it| match it {
            Placed::RoundedClip { radii, .. } => Some(radii[0]),
            _ => None,
        })
    };
    let whole = make(2000.0);
    let split = make(260.0);
    assert!(split.pages.len() > whole.pages.len(), "the table splits on the short page");
    let (whole_r, split_r) = (top_radius(&whole).expect("rounded"), top_radius(&split).expect("rounded"));
    assert!((whole_r - split_r).abs() < 0.01, "split {split_r} vs unsplit {whole_r}");
}

#[test]
fn a_fragment_shorter_than_its_corner_keeps_the_corner_round() {
    // A one-row table 10 pt taller than the page's body: its last fragment is shorter than the
    // bottom corners' radius, and is a slice of the outline, not a smaller rounded table.
    let make = |page_h: f32| {
        let mut doc = make_table_doc(1, 1, Some(CornerRadius::uniform(90.0)));
        doc.last_section.page_h = page_h;
        doc.last_section.margin_top = 36.0;
        doc.last_section.margin_bottom = 36.0;
        if let Block::Table(t) = Arc::make_mut(&mut doc.body[0]) {
            let text = "Line of text in the row. ".repeat(16);
            t.rows[0].cells[0].blocks = vec![Block::Para(Paragraph::with_text(&text, Default::default())).into()];
        }
        lay(&doc)
    };
    let last_clip = |laid: &DocLayout| {
        laid.pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|it| match it {
                Placed::Clip { items, .. } => items.iter().find_map(|i| match i {
                    Placed::RoundedClip { rect, radii, .. } => Some((*rect, *radii, true)),
                    _ => None,
                }),
                Placed::RoundedClip { rect, radii, .. } => Some((*rect, *radii, false)),
                _ => None,
            })
            .next_back()
    };
    let (unsplit, whole, _) = last_clip(&make(2000.0)).expect("rounded");
    assert!(unsplit.h > 2.0 * 10.0 + 1.0, "a row taller than twice the last fragment: {unsplit:?}");
    let split_doc = make(unsplit.h - 10.0 + 72.0);
    assert!(split_doc.pages.len() == 2, "the row splits once: {} pages", split_doc.pages.len());
    let (frame, split, sliced) = last_clip(&split_doc).expect("rounded");
    assert!(sliced, "the last fragment is shorter than its corners and is cut off at the break");
    assert!((whole[2] - split[2]).abs() < 0.01, "split {split:?} vs unsplit {whole:?}");
    assert!(frame.h >= split[1] + split[2], "the outline fits its corners: {frame:?} {split:?}");
}

#[test]
fn nested_table_uses_its_own_corner_radius_independently() {
    let mut doc = make_table_doc(1, 1, Some(CornerRadius::uniform(12.0)));
    let mut inner = Table::new(1, 1, 100.0);
    inner.props.borders = Some(Borders::all(Border::single(1.0)));
    inner.props.corner_radius = Some(CornerRadius::uniform(4.0));
    inner.rows[0].props.height = Some(24.0);
    inner.rows[0].props.height_rule = HeightRule::AtLeast;
    inner.rows[0].cells[0].props.shading = Some(Rgb(0xCC, 0xEE, 0xCC));
    if let Block::Table(outer) = Arc::make_mut(&mut doc.body[0]) {
        outer.rows[0].cells[0].blocks = vec![Block::Table(inner).into()];
    }
    let laid = lay(&doc);
    let clips: Vec<[f32; 4]> = laid.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Placed::RoundedClip { radii, .. } => Some(*radii),
            _ => None,
        })
        .collect();
    assert!(clips.iter().any(|r| r[0] > 8.0), "outer table keeps larger radius: {clips:?}");
    assert!(clips.iter().any(|r| r[0] > 0.0 && r[0] < 6.0), "nested table keeps its own smaller radius: {clips:?}");
}

#[test]
fn a_nested_rounded_table_splits_with_the_row_around_it() {
    // A square outer table whose one row holds a tall rounded, shaded, bordered table: when the
    // row splits across pages, each page shows its part of the nested table's shading and frame.
    let mut doc = make_table_doc(1, 1, None);
    doc.last_section.page_h = 260.0;
    doc.last_section.margin_top = 36.0;
    doc.last_section.margin_bottom = 36.0;
    let mut inner = Table::new(12, 1, 160.0);
    inner.props.borders = Some(Borders::all(Border::single(1.0)));
    inner.props.corner_radius = Some(CornerRadius::uniform(10.0));
    for row in &mut inner.rows {
        row.props.height = Some(30.0);
        row.props.height_rule = HeightRule::AtLeast;
        row.cells[0].props.shading = Some(Rgb(0xCC, 0xEE, 0xCC));
    }
    if let Block::Table(outer) = Arc::make_mut(&mut doc.body[0]) {
        outer.rows[0].cells[0].blocks = vec![Block::Table(inner).into()];
    }
    let laid = lay(&doc);
    assert!(laid.pages.len() >= 2, "the row splits");

    fn walk<'a>(items: &'a [Placed], out: &mut Vec<&'a Placed>) {
        for it in items {
            out.push(it);
            if let Placed::Clip { items, .. } = it {
                walk(items, out);
            }
        }
    }
    let on_page = |i: usize| {
        let mut all = Vec::new();
        walk(&laid.pages[i].items, &mut all);
        let radii: Vec<[f32; 4]> = all.iter().filter_map(|it| if let Placed::RoundedClip { radii, .. } = it { Some(*radii) } else { None }).collect();
        let strokes = all.iter().filter(|it| matches!(it, Placed::StrokePath { .. })).count();
        (radii, strokes)
    };
    let (first, first_strokes) = on_page(0);
    let (last, last_strokes) = on_page(laid.pages.len() - 1);
    assert!(first.iter().any(|r| r[0] > 0.0 && r[1] > 0.0 && r[2] == 0.0 && r[3] == 0.0), "first page: top corners only: {first:?}");
    assert!(last.iter().any(|r| r[0] == 0.0 && r[1] == 0.0 && r[2] > 0.0 && r[3] > 0.0), "last page: bottom corners only: {last:?}");
    assert!(first_strokes > 0 && last_strokes > 0, "the frame shows on both pages");
}

#[test]
fn corner_cell_text_moves_inside_the_rounded_corner() {
    // The left edge of each cell's text, left to right.
    let text_xs = |doc: &Document| {
        let mut xs: Vec<f32> = lay(doc).pages[0]
            .items
            .iter()
            .filter_map(|it| match it {
                Placed::Lines { x, .. } => Some(*x),
                _ => None,
            })
            .collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        xs
    };
    let square = text_xs(&make_table_doc(2, 3, None));
    let rounded = text_xs(&make_table_doc(2, 3, Some(CornerRadius::uniform(20.0))));
    assert_eq!(square.len(), 3, "{square:?}");
    assert_eq!(rounded.len(), 3, "{rounded:?}");
    assert!(rounded[0] > square[0] + 1.0, "the corner column's text clears the curve: {square:?} -> {rounded:?}");
    assert!((rounded[1] - square[1]).abs() < 0.01, "a middle column has no corner and keeps its text: {square:?} -> {rounded:?}");
}

/// A `rows` × `cols` table `width` wide, each cell holding its `R{r}C{c}` in paragraphs aligned
/// `align`, without row heights of its own.
fn text_table(rows: usize, cols: usize, width: f32, radius: Option<CornerRadius>, align: wordcraft_doc::props::Align) -> Document {
    let mut doc = Document::from_text("");
    let mut t = Table::new(rows, cols, width);
    t.props.borders = Some(Borders::all(Border::single(1.0)));
    t.props.corner_radius = radius;
    for r in 0..rows {
        for c in 0..cols {
            let mut p = Paragraph::with_text(&format!("R{r}C{c}"), Default::default());
            p.props.align = Some(align);
            t.rows[r].cells[c].blocks = vec![Block::Para(p).into()];
        }
    }
    doc.body = vec![Block::Table(t).into()];
    doc
}

/// Per cell `(row, cell)`: its rectangle, and its text's left edge, first glyph's x and line count.
fn cell_text(l: &DocLayout) -> Vec<((usize, usize), Rect, f32, f32, usize)> {
    let items = &l.pages[0].items;
    let cells: Vec<_> = items
        .iter()
        .filter_map(|it| if let Placed::Cell { rect, row, cell, covered: false, .. } = it { Some(((*row, *cell), *rect)) } else { None })
        .collect();
    let lines: Vec<_> = items
        .iter()
        .filter_map(|it| {
            if let Placed::Lines { para, x, .. } = it {
                Some((*x, *x + para.lines[0].xs.first().copied().unwrap_or(0.0), para.lines.len()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(cells.len(), lines.len(), "one paragraph per cell");
    cells.into_iter().zip(lines).map(|((at, rect), (x, glyph, n))| (at, rect, x, glyph, n)).collect()
}

/// The rounded outline (`rect`, physical radii) of the page's only rounded table.
fn outline(l: &DocLayout) -> (Rect, [f32; 4]) {
    l.pages[0]
        .items
        .iter()
        .find_map(|it| if let Placed::RoundedClip { rect, radii, .. } = it { Some((*rect, *radii)) } else { None })
        .expect("rounded")
}

/// How far inside the rounded outline `(frame, radii)` the point `(x, y)` is past its corners'
/// curves: negative when it is outside a curve, infinite away from the corners.
fn inside_curve((frame, [tl, tr, br, bl]): (Rect, [f32; 4]), (x, y): (f32, f32)) -> f32 {
    let mut clear = f32::INFINITY;
    for (r, cx, cy, left, top) in [
        (tl, frame.x + tl, frame.y + tl, true, true),
        (tr, frame.right() - tr, frame.y + tr, false, true),
        (br, frame.right() - br, frame.bottom() - br, false, false),
        (bl, frame.x + bl, frame.bottom() - bl, true, false),
    ] {
        let in_x = if left { x < cx } else { x > cx };
        let in_y = if top { y < cy } else { y > cy };
        if r > 0.0 && in_x && in_y {
            clear = clear.min(r - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt());
        }
    }
    clear
}

/// Every line of text on the first page as its ink box `(x0, y0, x1, y1)`.
fn line_boxes(l: &DocLayout) -> Vec<(f32, f32, f32, f32)> {
    l.pages[0]
        .items
        .iter()
        .flat_map(|it| match it {
            Placed::Lines { para, l0, l1, x, y, .. } => para.lines[*l0..*l1]
                .iter()
                .filter(|line| line.c1 > line.c0)
                .map(|line| (x + line.xs[0], y + line.top, x + line.xs[line.xs.len() - 1], y + line.top + line.height))
                .collect(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn a_corner_sweeping_several_rows_and_columns_keeps_every_cell_text_clear_of_it() {
    use wordcraft_doc::props::Align;
    // A 160 pt corner on a four-column table of one-line rows: each curve covers rows and columns.
    let laid = lay(&text_table(6, 4, 480.0, Some(CornerRadius::uniform(160.0)), Align::Left));
    let shape = outline(&laid);
    // Rows don't limit the radius: the request is drawn as asked when the table is big enough.
    assert!(shape.1.iter().all(|&r| (r - 160.0).abs() < 0.01) || shape.0.h < 320.0, "{shape:?}");
    assert!(shape.1[0] > cell_text(&laid)[0].1.h, "the corner is taller than the first row: {shape:?}");
    for (x0, y0, x1, y1) in line_boxes(&laid) {
        for p in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            assert!(inside_curve(shape, p) >= 0.0, "text at {p:?} runs outside the rounded outline {shape:?}");
        }
    }
    for (at, rect, x, _, n) in cell_text(&laid) {
        assert_eq!(n, 1, "cell {at:?} keeps its text on one line");
        assert!(x >= rect.x - 0.01 && x <= rect.right() + 0.01, "cell {at:?}'s text starts inside it: {x} in {rect:?}");
    }
}

#[test]
fn a_radius_larger_than_the_table_is_scaled_to_fit_and_text_stays_clear() {
    use wordcraft_doc::props::Align;
    // The reported case: a 7.96 cm (225 pt) request on a four-column table with one-line rows.
    let laid = lay(&text_table(3, 4, 480.0, Some(CornerRadius::uniform(225.0)), Align::Center));
    let (frame, radii) = outline(&laid);
    assert!(radii[0] + radii[3] <= frame.h + 0.01 && radii[0] + radii[1] <= frame.w + 0.01, "edges fit: {frame:?} {radii:?}");
    for (x0, y0, x1, y1) in line_boxes(&laid) {
        for p in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            assert!(inside_curve((frame, radii), p) >= 0.0, "text at {p:?} runs outside {frame:?} {radii:?}");
        }
    }
    for (at, rect, x, _, n) in cell_text(&laid) {
        assert_eq!(n, 1, "cell {at:?} keeps its text on one line");
        assert!(x >= rect.x - 0.01 && x <= rect.right() + 0.01, "cell {at:?}'s text starts inside it: {x} in {rect:?}");
    }
}

#[test]
fn centred_corner_cell_text_stays_centred() {
    use wordcraft_doc::props::Align;
    let square = cell_text(&lay(&text_table(2, 3, 480.0, None, Align::Center)));
    let rounded = cell_text(&lay(&text_table(2, 3, 480.0, Some(CornerRadius::uniform(14.0)), Align::Center)));
    for (s, r) in square.iter().zip(&rounded) {
        assert!((s.3 - r.3).abs() < 0.01, "cell {:?}'s centred text doesn't move: {} -> {}", s.0, s.3, r.3);
    }
    // ...though its text box did narrow in the corners.
    assert!(rounded[0].2 > square[0].2 + 1.0, "{} vs {}", rounded[0].2, square[0].2);
}

#[test]
fn corner_cell_text_keeps_its_margin_from_the_curve() {
    use wordcraft_doc::props::Align;
    let laid = lay(&text_table(2, 3, 480.0, Some(CornerRadius::uniform(14.0)), Align::Left));
    // The radius drawn: the request.
    let r = laid.table_radii.values().next().expect("rounded")[0];
    assert!(r > 5.4 + 1.0, "a corner rounder than the cell margin: {r}");
    let (_, rect, x, _, _) = cell_text(&laid)[0];
    let side = 5.4; // Word's default cell margin
    // The text box's top corner, `down` below the table's edge, is `side` clear of the curve.
    let (dx, down) = (x - rect.x, 0.0);
    let clear = r - ((r - dx).max(0.0).powi(2) + (r - down).powi(2)).sqrt();
    assert!(dx >= r - 0.01 || clear >= side - 0.01, "the text box corner is {clear} from the curve");
}

#[test]
fn a_merged_cell_reaching_a_bottom_corner_keeps_clear_of_it() {
    use wordcraft_doc::props::{Align, VMerge};
    let make = |radius| {
        let mut doc = text_table(3, 2, 480.0, radius, Align::Left);
        if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body[0]) {
            t.rows[1].cells[0].props.vmerge = VMerge::Restart;
            t.rows[2].cells[0].props.vmerge = VMerge::Continue;
            t.rows[2].cells[0].blocks = vec![Block::Para(Paragraph::with_text("", Default::default())).into()];
        }
        doc
    };
    let left = |l: &DocLayout| cell_text(l).iter().find(|c| c.0 == (1, 0)).map(|c| c.2).expect("cell");
    let (square, rounded) = (left(&lay(&make(None))), left(&lay(&make(Some(CornerRadius::uniform(14.0))))));
    assert!(rounded > square + 1.0, "the merged cell's text moves in: {square} -> {rounded}");
}
