//! HTML import and export via `craft-html`.

use wordcraft_doc::props::VMerge;
use wordcraft_doc::{Block, Blocks, Document, SectionProps, Table};

pub use craft_html::doc::{ImageLoader, PAGE_FONT, css_len_pt, decode, decode_as, decode_entity, esc, export_flow, parse, parse_with, unescape};

use crate::{from_shared, shared_section, to_shared};

pub fn import(html: &str) -> Result<Document, String> {
    from_shared(craft_html::doc::import(html))
}

pub fn import_page(html: &str, images: ImageLoader<'_>) -> Result<Document, String> {
    from_shared(craft_html::doc::import_page(html, images))
}

pub fn import_with(html: &str, images: ImageLoader<'_>) -> Result<Document, String> {
    from_shared(craft_html::doc::import_with(html, images))
}

pub fn import_on(html: &str, images: ImageLoader<'_>, page: &SectionProps) -> Result<Document, String> {
    from_shared(craft_html::doc::import_on(html, images, &shared_section(page)?))
}

pub fn export(doc: &Document) -> Result<String, String> {
    let html = craft_html::doc::export(&to_shared(doc)?);
    Ok(apply_table_corner_radii(doc, html))
}

pub fn export_fragment(doc: &Document) -> Result<String, String> {
    let html = craft_html::doc::export_fragment(&to_shared(doc)?);
    Ok(apply_table_corner_radii(doc, html))
}

const DEFAULT_TABLE_TAG: &str = r#"<table style="border-collapse:collapse">"#;

/// Patch exported `<table>` opening tags with CSS `border-radius` (and `border-collapse:separate`
/// so browsers render the rounded corners and clip cell shading) for any table with a non-zero
/// corner radius. Square tables keep `border-collapse:collapse` unchanged.
fn apply_table_corner_radii(doc: &Document, html: String) -> String {
    let mut radii = Vec::new();
    collect_table_radii(&doc.body, 0, &mut radii);
    if radii.iter().all(Option::is_none) {
        return html;
    }
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html.as_str();
    let mut idx = 0usize;
    while let Some(pos) = rest.find(DEFAULT_TABLE_TAG) {
        out.push_str(&rest[..pos]);
        match radii.get(idx).copied().flatten() {
            Some(phys) => {
                out.push_str(r#"<table style="border-collapse:separate;border-spacing:0;overflow:hidden;border-radius:"#);
                out.push_str(&css_border_radius(phys));
                out.push_str(r#"">"#);
            }
            None => out.push_str(DEFAULT_TABLE_TAG),
        }
        idx += 1;
        rest = &rest[pos + DEFAULT_TABLE_TAG.len()..];
    }
    out.push_str(rest);
    out
}

fn collect_table_radii(blocks: &Blocks, depth: usize, out: &mut Vec<Option<[f32; 4]>>) {
    if depth >= craft_flow::MAX_DEPTH {
        return;
    }
    for b in blocks {
        if let Block::Table(t) = b.as_ref() {
            let phys = t.props.corner_radius.filter(|r| !r.is_zero()).map(|r| r.physical(t.props.bidi_visual));
            out.push(phys);
            collect_nested_table_radii(t, depth, out);
        }
    }
}

fn collect_nested_table_radii(t: &Table, depth: usize, out: &mut Vec<Option<[f32; 4]>>) {
    for (ri, row) in t.rows.iter().enumerate() {
        for (ci, cell) in row.cells.iter().enumerate() {
            // `craft-html` omits cells covered by a vertically merged restart cell above.
            if cell.props.vmerge == VMerge::Continue && is_vertically_covered(t, ri, ci) {
                continue;
            }
            collect_table_radii(&cell.blocks, depth + 1, out);
        }
    }
}

fn is_vertically_covered(t: &Table, ri: usize, ci: usize) -> bool {
    let g = t.grid_col(ri, ci);
    let Some(span) = t.rows.get(ri).and_then(|r| r.cells.get(ci)).map(|c| c.span()) else { return false };
    for prev_r in (0..ri).rev() {
        let Some(prev_ci) = t.cell_at_grid(prev_r, g) else { return false };
        let Some(prev_c) = t.rows.get(prev_r).and_then(|r| r.cells.get(prev_ci)) else { return false };
        if t.grid_col(prev_r, prev_ci) != g || prev_c.span() != span {
            return false;
        }
        match prev_c.props.vmerge {
            VMerge::Restart => return true,
            VMerge::Continue => continue,
            VMerge::None => return false,
        }
    }
    false
}

fn fmt_css_pt(v: f32) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "0".to_string();
    }
    let rounded = (v * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 1e-4 {
        format!("{}pt", rounded.round() as i64)
    } else {
        let s = format!("{rounded:.2}");
        format!("{}pt", s.trim_end_matches('0').trim_end_matches('.'))
    }
}

fn css_border_radius([tl, tr, br, bl]: [f32; 4]) -> String {
    if (tl - tr).abs() < 1e-4 && (tr - br).abs() < 1e-4 && (br - bl).abs() < 1e-4 {
        fmt_css_pt(tl)
    } else {
        format!("{} {} {} {}", fmt_css_pt(tl), fmt_css_pt(tr), fmt_css_pt(br), fmt_css_pt(bl))
    }
}
