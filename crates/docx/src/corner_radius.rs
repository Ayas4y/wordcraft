//! Table corner radius DOCX extension (`urn:wordcraft:wordml`, listed in `mc:Ignorable`).
//!
//! WordprocessingML has no element for table corner radius. When a table carries a non-zero
//! [`CornerRadius`], we write `<wc:tblCornerRadius topStart="…" topEnd="…" bottomEnd="…" bottomStart="…"/>`
//! inside its `<w:tblPr>`, declare `xmlns:wc="urn:wordcraft:wordml"` on the containing part, and
//! list `wc` in `mc:Ignorable` so Word and other readers ignore it cleanly. Documents with no
//! rounded tables bypass this layer completely and produce byte-identical output.

use std::collections::HashMap;
use std::sync::Arc;

use craft_docx::{DocxError, MAX_XML_FILE};
use quick_xml::NsReader;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use wordcraft_doc::props::{CornerRadius, TableProps};
use wordcraft_doc::{Block, Blocks, Document, InlineObject, PartKind};

/// Namespace prefix written for WordCraft's WordprocessingML extensions.
pub const PREFIX: &str = "wc";
/// WordCraft-owned extension namespace URI (consistent with `urn:wordcraft:fit` and `urn:wordcraft:canvas-xfrm`).
pub const NS_URI: &str = "urn:wordcraft:wordml";
/// Local element name written inside `w:tblPr`.
pub const ELEMENT: &str = "tblCornerRadius";

const NS_W: &[u8] = b"http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const NS_W_STRICT: &[u8] = b"http://purl.oclc.org/ooxml/wordprocessingml/main";
const NS_MC: &[u8] = b"http://schemas.openxmlformats.org/markup-compatibility/2006";
const MAX_NESTING: usize = 64;
const MAX_ZIP_ENTRIES: u64 = 20_000;
const MAX_ZIP_TOTAL: u64 = 256 * 1024 * 1024;

/// Whether any table anywhere in `doc` carries a non-zero corner radius.
pub(crate) fn has_any(doc: &Document) -> bool {
    blocks_have_radius(&doc.body, 0)
        || doc.parts.values().any(|p| blocks_have_radius(&p.blocks, 0))
        || doc.glossary.iter().any(|g| blocks_have_radius(&g.blocks, 0))
}

fn props_have_radius(p: &TableProps) -> bool {
    p.corner_radius.is_some_and(|r| !r.is_zero()) || p.fmt_change.as_ref().is_some_and(|ch| props_have_radius(&ch.old))
}

fn blocks_have_radius(blocks: &Blocks, depth: usize) -> bool {
    if depth >= MAX_NESTING {
        return false;
    }
    for b in blocks {
        if let Block::Table(t) = b.as_ref() {
            if props_have_radius(&t.props) {
                return true;
            }
            for row in &t.rows {
                for cell in &row.cells {
                    if blocks_have_radius(&cell.blocks, depth + 1) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Recorded replacement for one table's `w:tblDescription` sentinel.
struct Entry {
    original_description: Option<String>,
    radius: CornerRadius,
}

/// Sentinel table produced before calling `craft_docx::write*`, consumed immediately after to
/// splice `<wc:tblCornerRadius …/>` into the exact `<w:tblPr>` of each rounded table.
pub(crate) struct WritePlan {
    prefix: String,
    entries: Vec<Entry>,
}

/// Choose a sentinel prefix guaranteed not to appear in any existing table description in `doc`.
fn unique_prefix(doc: &Document) -> String {
    let mut candidate = String::from("__WCTCR_");
    while doc_has_description_substr(doc, &candidate) {
        candidate.push('X');
    }
    candidate
}

fn doc_has_description_substr(doc: &Document, needle: &str) -> bool {
    blocks_have_desc(&doc.body, needle, 0)
        || doc.parts.values().any(|p| blocks_have_desc(&p.blocks, needle, 0))
        || doc.glossary.iter().any(|g| blocks_have_desc(&g.blocks, needle, 0))
}

fn props_have_desc(p: &TableProps, needle: &str) -> bool {
    p.description.as_deref().is_some_and(|d| d.contains(needle)) || p.fmt_change.as_ref().is_some_and(|ch| props_have_desc(&ch.old, needle))
}

fn blocks_have_desc(blocks: &Blocks, needle: &str, depth: usize) -> bool {
    if depth >= MAX_NESTING {
        return false;
    }
    for b in blocks {
        if let Block::Table(t) = b.as_ref() {
            if props_have_desc(&t.props, needle) {
                return true;
            }
            for row in &t.rows {
                for cell in &row.cells {
                    if blocks_have_desc(&cell.blocks, needle, depth + 1) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Stamp unique sentinels into `shared`'s table descriptions for every table in `doc` that has a
/// non-zero corner radius. `doc` itself is untouched.
pub(crate) fn encode_into_shared(doc: &Document, shared: &mut craft_wordmodel::Document) -> WritePlan {
    let mut plan = WritePlan { prefix: unique_prefix(doc), entries: Vec::new() };
    encode_blocks(&doc.body, &mut shared.body, &mut plan, 0);
    for (id, part) in &doc.parts {
        if let Some(sp) = shared.parts.get_mut(id) {
            encode_blocks(&part.blocks, &mut sp.blocks, &mut plan, 0);
        }
    }
    for (bb, sbb) in doc.glossary.iter().zip(&mut shared.glossary) {
        encode_blocks(&bb.blocks, &mut sbb.blocks, &mut plan, 0);
    }
    plan
}

fn encode_props(src: &TableProps, dst: &mut craft_wordmodel::props::TableProps, plan: &mut WritePlan) {
    if let Some(radius) = src.corner_radius.filter(|r| !r.is_zero()) {
        let idx = plan.entries.len();
        let original_description = dst.description.take();
        plan.entries.push(Entry { original_description, radius: radius.sanitized() });
        dst.description = Some(format!("{}{idx}__", plan.prefix));
    }
    if let (Some(src_ch), Some(dst_ch)) = (&src.fmt_change, &mut dst.fmt_change) {
        encode_props(&src_ch.old, &mut dst_ch.old, plan);
    }
}

fn encode_blocks(src: &Blocks, dst: &mut craft_wordmodel::Blocks, plan: &mut WritePlan, depth: usize) {
    if depth >= MAX_NESTING {
        return;
    }
    for (sb, db) in src.iter().zip(dst.iter_mut()) {
        if let (Block::Table(st), craft_wordmodel::Block::Table(dt)) = (sb.as_ref(), Arc::make_mut(db)) {
            encode_props(&st.props, &mut dt.props, plan);
            for (sr, dr) in st.rows.iter().zip(&mut dt.rows) {
                for (sc, dc) in sr.cells.iter().zip(&mut dr.cells) {
                    encode_blocks(&sc.blocks, &mut dc.blocks, plan, depth + 1);
                }
            }
        }
    }
}

/// Format a positive radius value cleanly (no trailing `.0`, finite).
fn fmt_pt(v: f32) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "0".to_string();
    }
    let rounded = (v * 1000.0).round() / 1000.0;
    if (rounded - rounded.round()).abs() < 1e-4 {
        format!("{}", rounded.round() as i64)
    } else {
        let s = format!("{rounded:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn corner_radius_element(r: CornerRadius) -> String {
    let s = r.sanitized();
    format!(
        r#"<{PREFIX}:{ELEMENT} topStart="{}" topEnd="{}" bottomEnd="{}" bottomStart="{}"/>"#,
        fmt_pt(s.top_start),
        fmt_pt(s.top_end),
        fmt_pt(s.bottom_end),
        fmt_pt(s.bottom_start),
    )
}

/// Replace all sentinel `<w:tblDescription w:val="…"/>` elements in `xml`, and declare `xmlns:wc`
/// and `mc:Ignorable` on the root opening tag. Returns `None` if `xml` has no sentinel.
fn patch_xml_part(xml: &str, plan: &WritePlan) -> Option<String> {
    if !xml.contains(&plan.prefix) {
        return None;
    }
    let mut patched = String::with_capacity(xml.len() + 128);
    let mut rest = xml;
    let mut replaced_any = false;
    let marker = format!(r#"<w:tblDescription w:val="{}"#, plan.prefix);
    while let Some(pos) = rest.find(&marker) {
        patched.push_str(&rest[..pos]);
        let after_prefix = &rest[pos + marker.len()..];
        let Some(end_idx) = after_prefix.find(r#"__"/>"#) else {
            patched.push_str(&marker);
            rest = after_prefix;
            continue;
        };
        let idx_str = &after_prefix[..end_idx];
        let Some(entry) = idx_str.parse::<usize>().ok().and_then(|i| plan.entries.get(i)) else {
            patched.push_str(&marker);
            rest = after_prefix;
            continue;
        };
        if let Some(orig) = &entry.original_description {
            patched.push_str(r#"<w:tblDescription w:val=""#);
            patched.push_str(&craft_xml::esc(orig));
            patched.push_str(r#""/>"#);
        }
        patched.push_str(&corner_radius_element(entry.radius));
        replaced_any = true;
        rest = &after_prefix[end_idx + r#"__"/>"#.len()..];
    }
    if !replaced_any {
        return None;
    }
    patched.push_str(rest);
    Some(declare_ignorable_ns(&patched))
}

/// Add `xmlns:wc="urn:wordcraft:wordml"` and add `wc` to `mc:Ignorable` on the root element of an
/// XML part.
fn declare_ignorable_ns(xml: &str) -> String {
    let Some((tag_start, tag_end)) = find_root_open_tag(xml) else {
        return xml.to_string();
    };
    let tag = &xml[tag_start..tag_end];
    let self_closing = tag.ends_with("/>");
    let close_len = if self_closing { 2 } else { 1 };
    let mut open = tag[..tag.len() - close_len].to_string();

    if !open.contains(&format!("xmlns:{PREFIX}=")) {
        open.push_str(&format!(r#" xmlns:{PREFIX}="{NS_URI}""#));
    }
    if let Some(ign_pos) = open.find(r#"mc:Ignorable=""#) {
        let val_start = ign_pos + r#"mc:Ignorable=""#.len();
        if let Some(rel_end) = open[val_start..].find('"') {
            let val_end = val_start + rel_end;
            let existing = &open[val_start..val_end];
            if !existing.split_whitespace().any(|p| p == PREFIX) {
                let mut updated = String::with_capacity(open.len() + PREFIX.len() + 1);
                updated.push_str(&open[..val_end]);
                if !existing.is_empty() {
                    updated.push(' ');
                }
                updated.push_str(PREFIX);
                updated.push_str(&open[val_end..]);
                open = updated;
            }
        }
    } else {
        if !open.contains("xmlns:mc=") {
            open.push_str(r#" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#);
        }
        open.push_str(&format!(r#" mc:Ignorable="{PREFIX}""#));
    }

    let mut out = String::with_capacity(xml.len() + 64);
    out.push_str(&xml[..tag_start]);
    out.push_str(&open);
    out.push_str(if self_closing { "/>" } else { ">" });
    out.push_str(&xml[tag_end..]);
    out
}

/// Byte span of the root element's opening tag (skipping XML declarations and comments).
fn find_root_open_tag(xml: &str) -> Option<(usize, usize)> {
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rel = bytes[i..].iter().position(|&b| b == b'<')?;
        let start = i + rel;
        let next = *bytes.get(start + 1)?;
        if next == b'?' {
            let end = xml[start + 2..].find("?>")?;
            i = start + 2 + end + 2;
            continue;
        }
        if xml[start..].starts_with("<!--") {
            let end = xml[start + 4..].find("-->")?;
            i = start + 4 + end + 3;
            continue;
        }
        if next == b'!' {
            let end = bytes[start + 2..].iter().position(|&b| b == b'>')?;
            i = start + 2 + end + 1;
            continue;
        }
        // Scan until closing `>` outside attribute quotes.
        let mut quote: Option<u8> = None;
        let mut j = start + 1;
        while j < bytes.len() {
            let b = bytes[j];
            match quote {
                Some(q) if b == q => quote = None,
                None if b == b'"' || b == b'\'' => quote = Some(b),
                None if b == b'>' => return Some((start, j + 1)),
                _ => {}
            }
            j += 1;
        }
        return None;
    }
    None
}

/// Splice `<wc:tblCornerRadius …/>` into every affected XML part of a ZIP `.docx` package.
pub(crate) fn inject_into_zip(zip_bytes: &[u8], plan: &WritePlan) -> Result<Vec<u8>, DocxError> {
    if plan.entries.is_empty() {
        return Ok(zip_bytes.to_vec());
    }
    let limits = craft_zip::Limits { max_entries: MAX_ZIP_ENTRIES, max_total_bytes: MAX_ZIP_TOTAL };
    let mut archive = craft_zip::Archive::open(zip_bytes, limits).map_err(|e| DocxError::Xml(e.to_string()))?;
    let names: Vec<String> = archive.names().map(|n| n.into_owned()).collect();
    let mut writer = craft_zip::Writer::new();
    for name in names {
        let Some(data) = archive.read(&name, MAX_ZIP_TOTAL).map_err(|e| DocxError::Xml(e.to_string()))? else { continue };
        let final_bytes = if name.ends_with(".xml")
            && let Ok(text) = std::str::from_utf8(&data)
            && let Some(patched) = patch_xml_part(text, plan)
        {
            patched.into_bytes()
        } else {
            data
        };
        check_consumed(&final_bytes, plan)?;
        writer.add(&name, &final_bytes, craft_zip::Compression::Deflated).map_err(|e| DocxError::Xml(e.to_string()))?;
    }
    writer.finish().map_err(|e| DocxError::Xml(e.to_string()))
}

/// Splice `<wc:tblCornerRadius …/>` into affected `<pkg:xmlData>` parts of a Flat OPC XML file.
pub(crate) fn inject_into_flat(flat_bytes: &[u8], plan: &WritePlan) -> Result<Vec<u8>, DocxError> {
    if plan.entries.is_empty() {
        return Ok(flat_bytes.to_vec());
    }
    let Ok(text) = std::str::from_utf8(flat_bytes) else {
        check_consumed(flat_bytes, plan)?;
        return Ok(flat_bytes.to_vec());
    };
    if !text.contains(&plan.prefix) {
        return Ok(flat_bytes.to_vec());
    }
    const OPEN: &str = "<pkg:xmlData>";
    const CLOSE: &str = "</pkg:xmlData>";
    let mut out = String::with_capacity(text.len() + 128);
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start + OPEN.len()]);
        let inner = &rest[start + OPEN.len()..];
        let Some(end) = inner.find(CLOSE) else {
            out.push_str(inner);
            check_consumed(out.as_bytes(), plan)?;
            return Ok(out.into_bytes());
        };
        let part_xml = &inner[..end];
        if let Some(patched) = patch_xml_part(part_xml, plan) {
            out.push_str(&patched);
        } else {
            out.push_str(part_xml);
        }
        out.push_str(CLOSE);
        rest = &inner[end + CLOSE.len()..];
    }
    out.push_str(rest);
    check_consumed(out.as_bytes(), plan)?;
    Ok(out.into_bytes())
}

/// Fail the save when a sentinel is still in the written bytes: the shared writer spelled the
/// description differently than [`patch_xml_part`] expects, so the radius would be lost and the
/// sentinel saved as the table's description.
///
/// A sentinel is a whole quoted attribute value, `"<prefix><index>__"`; the same letters in
/// document text or inside another value are not one.
fn check_consumed(bytes: &[u8], plan: &WritePlan) -> Result<(), DocxError> {
    let prefix = plan.prefix.as_bytes();
    let mut from = 0;
    while let Some(at) = bytes.get(from..).and_then(|rest| rest.windows(prefix.len()).position(|w| w == prefix)) {
        let start = from + at;
        from = start + 1;
        let quote = match start.checked_sub(1).and_then(|i| bytes.get(i)) {
            Some(&q @ (b'"' | b'\'')) => q,
            _ => continue,
        };
        let rest = &bytes[start + prefix.len()..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 && rest.get(digits..digits + 3).is_some_and(|t| t[..2] == *b"__" && t[2] == quote) {
            return Err(DocxError::Xml("table corner radius could not be written: a table description placeholder was left in the file".into()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reading `<wc:tblCornerRadius …/>` back from a package or Flat OPC XML
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct ContainerTree {
    tables: Vec<TableTree>,
    text_boxes: Vec<ContainerTree>,
}

#[derive(Clone, Default)]
struct TableTree {
    radius: Option<CornerRadius>,
    fmt_change_radius: Option<CornerRadius>,
    rows: Vec<Vec<ContainerTree>>,
}

/// Read any `urn:wordcraft:wordml` table corner radii from a `.docx` package (including encrypted
/// packages) and apply them to `doc`.
pub(crate) fn read_from_package(bytes: &[u8], password: Option<&str>, doc: &mut Document) {
    let decrypted;
    let zip_bytes = if crate::is_encrypted(bytes) {
        let Ok(plain) = crate::decrypt(bytes, password) else { return };
        decrypted = plain;
        decrypted.as_slice()
    } else {
        bytes
    };
    let limits = craft_zip::Limits { max_entries: MAX_ZIP_ENTRIES, max_total_bytes: MAX_ZIP_TOTAL };
    let Ok(mut archive) = craft_zip::Archive::open(zip_bytes, limits) else { return };
    let names: Vec<String> = archive.names().map(|n| n.into_owned()).collect();
    let find_name = |want: &str| names.iter().find(|n| n.eq_ignore_ascii_case(want)).cloned();

    let mut read_part = |part_name: &str| -> Option<Vec<u8>> {
        let actual = find_name(part_name)?;
        archive.read(&actual, MAX_XML_FILE as u64).ok().flatten()
    };

    // Main document body + header/footer references.
    let doc_xml = read_part("word/document.xml");
    if let Some(xml) = doc_xml.as_deref()
        && bytes_contain(xml, NS_URI.as_bytes())
        && let Some(tree) = parse_story_container(xml, b"body")
    {
        apply_container_to_body(doc, &tree);
    }

    // Headers and footers matched via document.xml references + rels.
    let hf_targets = doc_xml.as_deref().and_then(|dxml| {
        let rels_xml = read_part("word/_rels/document.xml.rels")?;
        Some(match_header_footer_parts(dxml, &rels_xml, doc))
    });
    if let Some(pairs) = hf_targets {
        for (part_path, part_id) in pairs {
            if let Some(xml) = read_part(&part_path)
                && bytes_contain(&xml, NS_URI.as_bytes())
                && let Some(tree) = parse_root_container(&xml)
            {
                apply_container_to_part(doc, part_id, &tree);
            }
        }
    }

    // Footnotes, endnotes and comments.
    let notes = [read_part("word/footnotes.xml"), read_part("word/endnotes.xml"), read_part("word/comments.xml")];
    apply_notes_and_comments(doc, notes.each_ref().map(Option::as_deref));

    // Glossary document, wherever the document's relationship puts it.
    if let Some(path) = read_part("word/_rels/document.xml.rels").and_then(|rels| glossary_path(&rels))
        && let Some(xml) = read_part(&path)
    {
        apply_glossary(doc, &xml);
    }
}

/// Apply radii from the glossary document's building blocks, their text boxes included.
fn apply_glossary(doc: &mut Document, xml: &[u8]) {
    if !bytes_contain(xml, NS_URI.as_bytes()) {
        return;
    }
    let containers = parse_repeated_containers(xml, b"docPartBody");
    for (i, tree) in containers.iter().enumerate() {
        let mut txbx_ids = Vec::new();
        let mut nested_txbxs = Vec::new();
        let Some(bb) = doc.glossary.get_mut(i) else { break };
        collect_direct_textbox_ids(&bb.blocks, &mut txbx_ids);
        apply_tables(&mut bb.blocks, &tree.tables, &mut nested_txbxs, 0);
        apply_text_boxes(doc, &txbx_ids, &tree.text_boxes, 0);
        for (ids, trees) in nested_txbxs {
            apply_text_boxes(doc, &ids, &trees, 0);
        }
    }
}

/// Read any `urn:wordcraft:wordml` table corner radii from a Flat OPC XML file and apply them to `doc`.
pub(crate) fn read_from_flat(bytes: &[u8], doc: &mut Document) {
    if !bytes_contain(bytes, NS_URI.as_bytes()) {
        return;
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return };
    let parts = extract_flat_parts(text);
    let get = |want: &str| parts.iter().find(|(n, _)| n.trim_start_matches('/').eq_ignore_ascii_case(want)).map(|(_, x)| x.as_bytes());

    if let Some(xml) = get("word/document.xml")
        && bytes_contain(xml, NS_URI.as_bytes())
        && let Some(tree) = parse_story_container(xml, b"body")
    {
        apply_container_to_body(doc, &tree);
    }
    if let (Some(dxml), Some(rxml)) = (get("word/document.xml"), get("word/_rels/document.xml.rels")) {
        for (part_path, part_id) in match_header_footer_parts(dxml, rxml, doc) {
            if let Some(xml) = get(&part_path)
                && bytes_contain(xml, NS_URI.as_bytes())
                && let Some(tree) = parse_root_container(xml)
            {
                apply_container_to_part(doc, part_id, &tree);
            }
        }
    }
    apply_notes_and_comments(doc, [get("word/footnotes.xml"), get("word/endnotes.xml"), get("word/comments.xml")]);
    if let Some(path) = get("word/_rels/document.xml.rels").and_then(glossary_path)
        && let Some(xml) = get(&path)
    {
        apply_glossary(doc, xml);
    }
}

/// Apply radii from the footnotes, endnotes and comments parts (`[footnotes, endnotes, comments]`).
///
/// The shared reader keeps neither a note's nor (always) a comment's file id on its part, so notes
/// are matched in file order over exactly the notes it reads (normal ones with a numeric `w:id`),
/// and comments by their `w:id`, the key it gives each comment unless that id is taken.
fn apply_notes_and_comments(doc: &mut Document, [footnotes, endnotes, comments]: [Option<&[u8]>; 3]) {
    for (xml, item_tag, kind) in [(footnotes, b"footnote".as_slice(), PartKind::Footnote), (endnotes, b"endnote".as_slice(), PartKind::Endnote)] {
        if let Some(xml) = xml
            && bytes_contain(xml, NS_URI.as_bytes())
        {
            let containers = parse_note_containers(xml, item_tag);
            let ids: Vec<u32> = doc.parts.iter().filter(|(_, p)| p.kind == kind).map(|(&id, _)| id).collect();
            for (id, tree) in ids.into_iter().zip(&containers) {
                apply_container_to_part(doc, id, tree);
            }
        }
    }
    if let Some(xml) = comments
        && bytes_contain(xml, NS_URI.as_bytes())
    {
        // The key each comment gets, as the shared reader hands them out: a repeated file id is
        // skipped; a numeric id not yet taken is its key; anything else takes the lowest free key.
        // ponytail: comments brought in by altChunks take keys first in the shared reader and
        // aren't seen here; the root fix is the reader keeping the file id (craft-libs).
        let mut seen = std::collections::HashSet::new();
        let mut taken = std::collections::HashSet::new();
        let mut next = 0u32;
        for (file_id, tree) in parse_comment_containers(xml) {
            if !seen.insert(file_id.clone()) {
                continue;
            }
            let key = match file_id.parse::<u32>() {
                Ok(v) if !taken.contains(&v) => v,
                _ => {
                    while taken.contains(&next) {
                        next += 1;
                    }
                    next
                }
            };
            taken.insert(key);
            if let Some(part) = doc.comments.get(&key).map(|c| c.part) {
                apply_container_to_part(doc, part, &tree);
            }
        }
    }
}

fn extract_flat_parts(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(pos) = rest.find("<pkg:part ") {
        let after = &rest[pos..];
        let Some(tag_end) = after.find('>') else { break };
        let open_tag = &after[..tag_end];
        let name = extract_attr(open_tag, "pkg:name").unwrap_or_default();
        let Some(part_end) = after.find("</pkg:part>") else { break };
        let body = &after[tag_end + 1..part_end];
        if let Some(ds) = body.find("<pkg:xmlData>")
            && let Some(de) = body[ds + "<pkg:xmlData>".len()..].find("</pkg:xmlData>")
        {
            let xml = &body[ds + "<pkg:xmlData>".len()..ds + "<pkg:xmlData>".len() + de];
            out.push((name, xml.to_string()));
        }
        rest = &after[part_end + "</pkg:part>".len()..];
    }
    out
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!(r#"{attr}=""#);
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(tag[start..start + end].to_string())
}

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn is_w_ns(ns: &ResolveResult<'_>) -> bool {
    matches!(ns, ResolveResult::Bound(n) if n.as_ref() == NS_W || n.as_ref() == NS_W_STRICT)
}

fn is_wc_ns(ns: &ResolveResult<'_>) -> bool {
    matches!(ns, ResolveResult::Bound(n) if n.as_ref() == NS_URI.as_bytes())
}

fn is_mc_ns(ns: &ResolveResult<'_>) -> bool {
    matches!(ns, ResolveResult::Bound(n) if n.as_ref() == NS_MC)
}

/// Parse `<wc:tblCornerRadius topStart="…" …/>` attributes into `Option<CornerRadius>`.
fn parse_radius_attrs(start: &BytesStart<'_>) -> Option<CornerRadius> {
    let mut r = CornerRadius::ZERO;
    for attr in start.attributes().flatten() {
        let Ok(val) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0) else { continue };
        let Ok(num) = val.trim().parse::<f32>() else { continue };
        match attr.key.local_name().as_ref() {
            b"topStart" => r.top_start = num,
            b"topEnd" => r.top_end = num,
            b"bottomEnd" => r.bottom_end = num,
            b"bottomStart" => r.bottom_start = num,
            _ => {}
        }
    }
    let clean = r.sanitized();
    (!clean.is_zero()).then_some(clean)
}

/// Parse all tables and text-box containers inside the first matching `w:<target>` element.
fn parse_story_container(xml: &[u8], target: &[u8]) -> Option<ContainerTree> {
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) if is_w_ns(ns) && e.local_name().as_ref() == target => {
                return Some(read_container(&mut reader, 0));
            }
            Ok((_, Event::Eof)) | Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
}

/// Parse all tables and text-box containers inside the document's root element (`w:hdr`, `w:ftr`).
fn parse_root_container(xml: &[u8]) -> Option<ContainerTree> {
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((_, Event::Start(_))) => return Some(read_container(&mut reader, 0)),
            Ok((_, Event::Eof)) | Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
}

/// Parse each `<w:footnote>` or `<w:endnote>` the shared reader keeps as a note, in document
/// order: no `w:type` or `normal`, and a numeric `w:id`.
fn parse_note_containers(xml: &[u8], tag: &[u8]) -> Vec<ContainerTree> {
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) if is_w_ns(ns) && e.local_name().as_ref() == tag => {
                let kept = w_attr(e, b"type").is_none_or(|t| t == "normal") && w_attr(e, b"id").is_some_and(|id| is_note_id(&id));
                let tree = read_container(&mut reader, 0);
                if kept {
                    out.push(tree);
                }
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// Whether the shared reader takes `id` as a note id: a number of at most 40 characters, which it
/// rounds when it has a fraction.
fn is_note_id(id: &str) -> bool {
    let t = id.trim();
    !t.is_empty() && t.len() <= 40 && t.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Each `<w:comment>` element's `w:id` and contents, in document order.
fn parse_comment_containers(xml: &[u8]) -> Vec<(String, ContainerTree)> {
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) if is_w_ns(ns) && e.local_name().as_ref() == b"comment" => {
                let id = w_attr(e, b"id").unwrap_or_default();
                out.push((id, read_container(&mut reader, 0)));
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// The value of attribute `local` on `e` (any prefix), normalized.
fn w_attr(e: &BytesStart<'_>, local: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == local)
        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
}

/// Parse each `<w:tag>` element (e.g., `w:docPartBody`) in document order.
fn parse_repeated_containers(xml: &[u8], tag: &[u8]) -> Vec<ContainerTree> {
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) if is_w_ns(ns) && e.local_name().as_ref() == tag => {
                out.push(read_container(&mut reader, 0));
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// Read until the matching closing tag of the current container element, extracting every direct
/// `w:tbl` and every `w:txbxContent` (skipping `<mc:Fallback>` subtrees).
fn read_container(reader: &mut NsReader<&[u8]>, depth: usize) -> ContainerTree {
    let mut out = ContainerTree::default();
    let mut buf = Vec::new();
    let mut open_depth = 0usize;
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) => {
                let local = e.local_name();
                let lname = local.as_ref();
                if is_mc_ns(ns) && lname == b"Fallback" {
                    skip_element(reader);
                } else if is_w_ns(ns) && lname == b"tbl" && depth < MAX_NESTING {
                    out.tables.push(read_table(reader, depth + 1));
                } else if lname == b"txbxContent" && depth < MAX_NESTING {
                    out.text_boxes.push(read_container(reader, depth + 1));
                } else {
                    open_depth += 1;
                }
            }
            Ok((_, Event::End(_))) => {
                if open_depth == 0 {
                    break;
                }
                open_depth -= 1;
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn read_table(reader: &mut NsReader<&[u8]>, depth: usize) -> TableTree {
    let mut out = TableTree::default();
    let mut buf = Vec::new();
    let mut open_depth = 0usize;
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) => {
                let local = e.local_name();
                let lname = local.as_ref();
                if is_mc_ns(ns) && lname == b"Fallback" {
                    skip_element(reader);
                } else if open_depth == 0 && is_w_ns(ns) && lname == b"tblPr" {
                    (out.radius, out.fmt_change_radius) = read_tbl_pr(reader);
                } else if open_depth == 0 && is_w_ns(ns) && lname == b"tr" {
                    out.rows.push(read_row(reader, depth));
                } else {
                    open_depth += 1;
                }
            }
            Ok((_, Event::End(_))) => {
                if open_depth == 0 {
                    break;
                }
                open_depth -= 1;
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn read_tbl_pr(reader: &mut NsReader<&[u8]>) -> (Option<CornerRadius>, Option<CornerRadius>) {
    let mut radius = None;
    let mut fmt_change_radius = None;
    let mut buf = Vec::new();
    let mut open_depth = 0usize;
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Empty(ref e))) if open_depth == 0 && is_wc_ns(ns) && e.local_name().as_ref() == ELEMENT.as_bytes() => {
                radius = parse_radius_attrs(e);
            }
            Ok((ref ns, Event::Start(ref e))) => {
                let local = e.local_name();
                let lname = local.as_ref();
                if open_depth == 0 && is_wc_ns(ns) && lname == ELEMENT.as_bytes() {
                    radius = parse_radius_attrs(e);
                    skip_element(reader);
                } else if open_depth == 0 && is_w_ns(ns) && lname == b"tblPrChange" {
                    fmt_change_radius = read_tbl_pr_change(reader);
                } else {
                    open_depth += 1;
                }
            }
            Ok((_, Event::End(_))) => {
                if open_depth == 0 {
                    break;
                }
                open_depth -= 1;
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    (radius, fmt_change_radius)
}

fn read_tbl_pr_change(reader: &mut NsReader<&[u8]>) -> Option<CornerRadius> {
    let mut radius = None;
    let mut buf = Vec::new();
    let mut open_depth = 0usize;
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) if open_depth == 0 && is_w_ns(ns) && e.local_name().as_ref() == b"tblPr" => {
                radius = read_tbl_pr(reader).0;
            }
            Ok((_, Event::Start(_))) => open_depth += 1,
            Ok((_, Event::End(_))) => {
                if open_depth == 0 {
                    break;
                }
                open_depth -= 1;
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    radius
}

fn read_row(reader: &mut NsReader<&[u8]>, depth: usize) -> Vec<ContainerTree> {
    let mut cells = Vec::new();
    let mut buf = Vec::new();
    let mut open_depth = 0usize;
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) => {
                let local = e.local_name();
                let lname = local.as_ref();
                if is_mc_ns(ns) && lname == b"Fallback" {
                    skip_element(reader);
                } else if open_depth == 0 && is_w_ns(ns) && lname == b"tc" {
                    cells.push(read_container(reader, depth));
                } else {
                    open_depth += 1;
                }
            }
            Ok((_, Event::End(_))) => {
                if open_depth == 0 {
                    break;
                }
                open_depth -= 1;
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    cells
}

fn skip_element(reader: &mut NsReader<&[u8]>) {
    let mut buf = Vec::new();
    let mut depth = 0usize;
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((_, Event::Start(_))) => depth += 1,
            Ok((_, Event::End(_))) => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
}

fn apply_container_to_body(doc: &mut Document, tree: &ContainerTree) {
    let mut txbx_ids = Vec::new();
    collect_direct_textbox_ids(&doc.body, &mut txbx_ids);
    let mut nested_txbxs = Vec::new();
    apply_tables(&mut doc.body, &tree.tables, &mut nested_txbxs, 0);
    apply_text_boxes(doc, &txbx_ids, &tree.text_boxes, 0);
    for (ids, trees) in nested_txbxs {
        apply_text_boxes(doc, &ids, &trees, 0);
    }
}

fn apply_container_to_part(doc: &mut Document, part_id: u32, tree: &ContainerTree) {
    let mut txbx_ids = Vec::new();
    let mut nested_txbxs = Vec::new();
    if let Some(part) = doc.parts.get_mut(&part_id) {
        collect_direct_textbox_ids(&part.blocks, &mut txbx_ids);
        apply_tables(&mut part.blocks, &tree.tables, &mut nested_txbxs, 0);
    }
    apply_text_boxes(doc, &txbx_ids, &tree.text_boxes, 0);
    for (ids, trees) in nested_txbxs {
        apply_text_boxes(doc, &ids, &trees, 0);
    }
}

fn apply_text_boxes(doc: &mut Document, ids: &[u32], trees: &[ContainerTree], depth: usize) {
    if depth >= MAX_NESTING {
        return;
    }
    for (&id, tree) in ids.iter().zip(trees) {
        let mut child_ids = Vec::new();
        let mut nested_txbxs = Vec::new();
        if let Some(part) = doc.parts.get_mut(&id) {
            collect_direct_textbox_ids(&part.blocks, &mut child_ids);
            apply_tables(&mut part.blocks, &tree.tables, &mut nested_txbxs, 0);
        }
        apply_text_boxes(doc, &child_ids, &tree.text_boxes, depth + 1);
        for (cids, ctrees) in nested_txbxs {
            apply_text_boxes(doc, &cids, &ctrees, depth + 1);
        }
    }
}

fn collect_direct_textbox_ids(blocks: &Blocks, out: &mut Vec<u32>) {
    for b in blocks {
        if let Block::Para(p) = b.as_ref() {
            for obj in &p.objects {
                collect_object_textboxes(obj, out, 0);
            }
        }
    }
}

fn collect_object_textboxes(obj: &InlineObject, out: &mut Vec<u32>, depth: usize) {
    if depth >= MAX_NESTING {
        return;
    }
    match obj {
        InlineObject::Shape { story: Some(id), .. } => {
            if !out.contains(id) {
                out.push(*id);
            }
        }
        InlineObject::Group { children, .. } => {
            for c in children {
                collect_object_textboxes(&c.obj, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn apply_tables(blocks: &mut Blocks, trees: &[TableTree], nested_txbxs: &mut Vec<(Vec<u32>, Vec<ContainerTree>)>, depth: usize) {
    if depth >= MAX_NESTING || trees.is_empty() {
        return;
    }
    let mut ti = 0usize;
    for b in blocks.iter_mut() {
        if !matches!(b.as_ref(), Block::Table(_)) {
            continue;
        }
        let Some(tree) = trees.get(ti) else { break };
        ti += 1;
        if tree_has_any(tree)
            && let Block::Table(t) = Arc::make_mut(b)
        {
            if let Some(r) = tree.radius {
                t.props.corner_radius = Some(r);
            }
            if let (Some(r), Some(ch)) = (tree.fmt_change_radius, &mut t.props.fmt_change) {
                ch.old.corner_radius = Some(r);
            }
            for (row, rtree) in t.rows.iter_mut().zip(&tree.rows) {
                for (cell, ctree) in row.cells.iter_mut().zip(rtree) {
                    apply_tables(&mut cell.blocks, &ctree.tables, nested_txbxs, depth + 1);
                    if !ctree.text_boxes.is_empty() {
                        let mut cids = Vec::new();
                        collect_direct_textbox_ids(&cell.blocks, &mut cids);
                        if !cids.is_empty() {
                            nested_txbxs.push((cids, ctree.text_boxes.clone()));
                        }
                    }
                }
            }
        }
    }
}

fn tree_has_any(t: &TableTree) -> bool {
    t.radius.is_some()
        || t.fmt_change_radius.is_some()
        || t.rows.iter().any(|r| r.iter().any(|c| c.tables.iter().any(tree_has_any) || c.text_boxes.iter().any(container_has_any)))
}

fn container_has_any(c: &ContainerTree) -> bool {
    c.tables.iter().any(tree_has_any) || c.text_boxes.iter().any(container_has_any)
}

/// Match header and footer part paths (e.g. `word/header1.xml`) to their `Document::parts` ids via
/// `w:headerReference` / `w:footerReference` in `word/document.xml` and `word/_rels/document.xml.rels`.
fn match_header_footer_parts(doc_xml: &[u8], rels_xml: &[u8], doc: &Document) -> Vec<(String, u32)> {
    let rels = parse_rels(rels_xml);
    let xml_refs = parse_hf_refs(doc_xml);
    let mut doc_sections: Vec<&wordcraft_doc::SectionProps> =
        doc.body.iter().filter_map(|b| b.as_para().and_then(|p| p.section.as_deref())).collect();
    doc_sections.push(&doc.last_section);

    let mut seen = HashMap::<String, u32>::new();
    for (sec, refs) in doc_sections.into_iter().zip(xml_refs) {
        for (footer, kind, rid) in refs {
            let set = if footer { &sec.footers } else { &sec.headers };
            let part_id = match kind.as_str() {
                "first" => set.first,
                "even" => set.even,
                _ => set.default,
            };
            if let (Some(id), Some(target)) = (part_id, rels.get(&rid)) {
                seen.entry(part_path(target)).or_insert(id);
            }
        }
    }
    seen.into_iter().collect()
}

/// The package path of the glossary document named in the main document's relationships.
fn glossary_path(rels_xml: &[u8]) -> Option<String> {
    let mut reader = NsReader::from_reader(rels_xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((_, Event::Empty(ref e) | Event::Start(ref e))) if e.local_name().as_ref() == b"Relationship" => {
                let attr = |name: &[u8]| {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == name)
                        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
                };
                if attr(b"Type").is_some_and(|t| t.ends_with("/glossaryDocument"))
                    && let Some(target) = attr(b"Target")
                {
                    return Some(part_path(&target));
                }
            }
            Ok((_, Event::Eof)) | Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
}

/// A relationship target of `word/document.xml` as a package path.
fn part_path(target: &str) -> String {
    if target.starts_with("word/") || target.starts_with('/') { target.trim_start_matches('/').to_string() } else { format!("word/{target}") }
}

fn parse_rels(xml: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((_, Event::Empty(ref e) | Event::Start(ref e))) if e.local_name().as_ref() == b"Relationship" => {
                let (mut id, mut target) = (None, None);
                for a in e.attributes().flatten() {
                    let Ok(v) = a.normalized_value(quick_xml::XmlVersion::Implicit1_0) else { continue };
                    match a.key.local_name().as_ref() {
                        b"Id" => id = Some(v.into_owned()),
                        b"Target" => target = Some(v.into_owned()),
                        _ => {}
                    }
                }
                if let (Some(i), Some(t)) = (id, target) {
                    map.insert(i, t);
                }
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

/// Extract `(is_footer, type_str, r_id)` tuples per `w:sectPr` in `word/document.xml`.
fn parse_hf_refs(xml: &[u8]) -> Vec<Vec<(bool, String, String)>> {
    let mut sections = Vec::new();
    let mut current: Option<Vec<(bool, String, String)>> = None;
    let mut reader = NsReader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_resolved_event_into(&mut buf) {
            Ok((ref ns, Event::Start(ref e))) if is_w_ns(ns) && e.local_name().as_ref() == b"sectPr" => {
                current = Some(Vec::new());
            }
            Ok((ref ns, Event::Empty(ref e) | Event::Start(ref e)))
                if current.is_some() && is_w_ns(ns) && matches!(e.local_name().as_ref(), b"headerReference" | b"footerReference") =>
            {
                let footer = e.local_name().as_ref() == b"footerReference";
                let (mut kind, mut rid) = (String::from("default"), None);
                for a in e.attributes().flatten() {
                    let Ok(v) = a.normalized_value(quick_xml::XmlVersion::Implicit1_0) else { continue };
                    match a.key.local_name().as_ref() {
                        b"type" => kind = v.into_owned(),
                        b"id" => rid = Some(v.into_owned()),
                        _ => {}
                    }
                }
                if let (Some(list), Some(rid)) = (&mut current, rid) {
                    list.push((footer, kind, rid));
                }
            }
            Ok((ref ns, Event::End(ref e))) if is_w_ns(ns) && e.local_name().as_ref() == b"sectPr" => {
                if let Some(list) = current.take() {
                    sections.push(list);
                }
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    sections
}
