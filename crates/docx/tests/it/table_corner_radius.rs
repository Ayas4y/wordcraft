use std::sync::Arc;

use wordcraft_doc::props::{Border, Borders, CornerRadius};
use wordcraft_doc::{Block, Document, PartKind, Table};

fn zip_entry_text(bytes: &[u8], name: &str) -> String {
    let limits = craft_zip::Limits { max_entries: 1000, max_total_bytes: 32 * 1024 * 1024 };
    let mut archive = craft_zip::Archive::open(bytes, limits).expect("open zip");
    let data = archive.read(name, 8 * 1024 * 1024).expect("read entry").expect("entry present");
    String::from_utf8(data).expect("utf-8 xml")
}

#[test]
fn docx_round_trip_preserves_table_corner_radius() {
    let mut doc = Document::from_text("");

    // Top-level table with per-corner radii + existing alt-text description + nested rounded table.
    let mut outer = Table::new(2, 2, 240.0);
    outer.props.borders = Some(Borders::all(Border::single(1.0)));
    outer.props.description = Some("Quarterly & summary <data>".into());
    outer.props.bidi_visual = true;
    let outer_r = CornerRadius { top_start: 10.0, top_end: 6.5, bottom_end: 4.0, bottom_start: 0.0 };
    outer.props.corner_radius = Some(outer_r);

    let mut inner = Table::new(1, 1, 100.0);
    let inner_r = CornerRadius::uniform(3.25);
    inner.props.corner_radius = Some(inner_r);
    outer.rows[0].cells[0].blocks.push(Block::Table(inner).into());

    // A second square table alongside the rounded one.
    let square = Table::new(1, 1, 120.0);

    // Header table with uniform corner radius.
    let mut hdr_tbl = Table::new(1, 1, 200.0);
    let hdr_r = CornerRadius::uniform(8.0);
    hdr_tbl.props.corner_radius = Some(hdr_r);
    let hdr_id = doc.add_part(PartKind::Header, vec![Block::Table(hdr_tbl).into(), Block::Para(Default::default()).into()]);
    doc.last_section.headers.default = Some(hdr_id);

    doc.body = vec![Block::Table(outer).into(), Block::Table(square).into()];

    // .docx round-trip
    let bytes = wordcraft_docx::write(&doc).expect("write docx");
    let back = wordcraft_docx::read(&bytes).expect("read docx");
    let back_outer = back.body[0].as_table().expect("outer table");
    assert_eq!(back_outer.props.corner_radius, Some(outer_r));
    assert_eq!(back_outer.props.description.as_deref(), Some("Quarterly & summary <data>"));
    assert!(back_outer.props.bidi_visual);
    let back_inner = back_outer.rows[0].cells[0].blocks.iter().find_map(|b| b.as_table()).expect("nested table");
    assert_eq!(back_inner.props.corner_radius, Some(inner_r));
    assert_eq!(back.body[1].as_table().expect("square table").props.corner_radius, None);
    let back_hdr_id = back.last_section.headers.default.expect("default header");
    let back_hdr_tbl = back.parts[&back_hdr_id].blocks[0].as_table().expect("header table");
    assert_eq!(back_hdr_tbl.props.corner_radius, Some(hdr_r));

    // Flat OPC XML round-trip
    let flat = wordcraft_docx::write_flat(&doc).expect("write flat");
    let back_flat = wordcraft_docx::read_xml(&flat).expect("read flat");
    assert_eq!(back_flat.body[0].as_table().expect("flat outer").props.corner_radius, Some(outer_r));
    assert_eq!(back_flat.body[1].as_table().expect("flat square").props.corner_radius, None);
}

#[test]
fn docx_without_corner_radius_is_byte_identical() {
    let mut doc = Document::from_text("");
    let t = Table::new(2, 2, 200.0);
    doc.body = vec![Block::Table(t).into()];

    let baseline = craft_docx::write(&wordcraft_docx::to_shared_model(&doc).expect("shared")).expect("craft_docx write");
    let without = wordcraft_docx::write(&doc).expect("write without radius");
    assert_eq!(without, baseline, "document without corner_radius must be byte-identical to craft_docx");

    let mut zero_doc = doc.clone();
    if let Block::Table(tbl) = Arc::make_mut(&mut zero_doc.body[0]) {
        tbl.props.corner_radius = Some(CornerRadius::ZERO);
    }
    let with_zero = wordcraft_docx::write(&zero_doc).expect("write with zero radius");
    assert_eq!(with_zero, baseline, "all-zero corner_radius must also be byte-identical to square output");

    let xml = zip_entry_text(&without, "word/document.xml");
    assert!(!xml.contains(wordcraft_docx::corner_radius::NS_URI), "no extension namespace declared when unused");
}

#[test]
fn docx_extension_namespace_is_declared_ignorable_and_prefix_independent() {
    let mut doc = Document::from_text("");
    let mut t = Table::new(2, 2, 200.0);
    let radius = CornerRadius { top_start: 12.0, top_end: 8.0, bottom_end: 4.0, bottom_start: 0.0 };
    t.props.corner_radius = Some(radius);
    doc.body = vec![Block::Table(t).into()];

    let bytes = wordcraft_docx::write(&doc).expect("write docx");
    let xml = zip_entry_text(&bytes, "word/document.xml");
    let pfx = wordcraft_docx::corner_radius::PREFIX;
    let uri = wordcraft_docx::corner_radius::NS_URI;
    assert!(xml.contains(&format!(r#"xmlns:{pfx}="{uri}""#)), "part must declare extension namespace: {xml}");
    let ign_start = xml.find(r#"mc:Ignorable=""#).expect("mc:Ignorable present") + r#"mc:Ignorable=""#.len();
    let ign_end = ign_start + xml[ign_start..].find('"').expect("mc:Ignorable closing quote");
    let ignorable_tokens: Vec<&str> = xml[ign_start..ign_end].split_whitespace().collect();
    assert!(ignorable_tokens.contains(&pfx), "extension prefix must appear in mc:Ignorable: {ignorable_tokens:?}");
    let tbl_pr_start = xml.find("<w:tblPr>").expect("<w:tblPr>");
    let tbl_pr_end = tbl_pr_start + xml[tbl_pr_start..].find("</w:tblPr>").expect("</w:tblPr>");
    assert!(
        xml[tbl_pr_start..tbl_pr_end].contains(&format!("<{pfx}:{}", wordcraft_docx::corner_radius::ELEMENT)),
        "corner radius element must live inside w:tblPr"
    );

    // Reading back with a different XML prefix bound to the same namespace URI still works.
    let renamed = xml
        .replace(&format!("xmlns:{pfx}=\"{uri}\""), &format!("xmlns:ext=\"{uri}\""))
        .replace(&format!("<{pfx}:"), "<ext:")
        .replace(&format!(" {pfx}\""), " ext\"");
    let limits = craft_zip::Limits { max_entries: 1000, max_total_bytes: 32 * 1024 * 1024 };
    let mut archive = craft_zip::Archive::open(&bytes, limits).expect("open zip");
    let names: Vec<String> = archive.names().map(|n| n.into_owned()).collect();
    let mut writer = craft_zip::Writer::new();
    for name in names {
        let data = if name == "word/document.xml" { renamed.as_bytes().to_vec() } else { archive.read(&name, 8 * 1024 * 1024).unwrap().unwrap() };
        writer.add(&name, &data, craft_zip::Compression::Deflated).unwrap();
    }
    let alt_bytes = writer.finish().unwrap();
    let back = wordcraft_docx::read(&alt_bytes).expect("read with alternate prefix");
    assert_eq!(back.body[0].as_table().expect("table").props.corner_radius, Some(radius));
}

/// Replace one entry of a `.docx` package.
fn with_zip_entry(bytes: &[u8], name: &str, text: &str) -> Vec<u8> {
    let limits = craft_zip::Limits { max_entries: 1000, max_total_bytes: 32 * 1024 * 1024 };
    let mut archive = craft_zip::Archive::open(bytes, limits).expect("open zip");
    let names: Vec<String> = archive.names().map(|n| n.into_owned()).collect();
    let mut writer = craft_zip::Writer::new();
    for n in names {
        let data = if n == name { text.as_bytes().to_vec() } else { archive.read(&n, 8 * 1024 * 1024).expect("read").expect("entry") };
        writer.add(&n, &data, craft_zip::Compression::Deflated).expect("add");
    }
    writer.finish().expect("finish")
}

#[test]
fn comment_table_radius_follows_its_comment_id_not_file_order() {
    let mut doc = Document::from_text("");
    let radius_of = |id: u32| CornerRadius::uniform(id as f32);
    for id in [2u32, 9] {
        let mut t = Table::new(1, 1, 100.0);
        t.props.corner_radius = Some(radius_of(id));
        let part = doc.add_part(PartKind::Comment, vec![Block::Table(t).into(), Block::Para(Default::default()).into()]);
        doc.comments.insert(id, wordcraft_doc::Comment { part, ..Default::default() });
    }
    let bytes = wordcraft_docx::write(&doc).expect("write docx");

    // Valid files may list comments in any order: put comment 9 before comment 2.
    let xml = zip_entry_text(&bytes, "word/comments.xml");
    let start = xml.find("<w:comment ").expect("first comment");
    let end = xml.rfind("</w:comment>").expect("last comment") + "</w:comment>".len();
    let mut comments: Vec<String> =
        xml[start..end].split_inclusive("</w:comment>").map(str::to_string).filter(|c| c.contains("<w:comment ")).collect();
    assert_eq!(comments.len(), 2, "{xml}");
    comments.reverse();
    let reordered = format!("{}{}{}", &xml[..start], comments.concat(), &xml[end..]);
    assert!(reordered.find(r#"w:id="9""#) < reordered.find(r#"w:id="2""#), "{reordered}");

    let back = wordcraft_docx::read(&with_zip_entry(&bytes, "word/comments.xml", &reordered)).expect("read docx");
    for id in [2u32, 9] {
        let part = back.comments[&id].part;
        let table = back.parts[&part].blocks.iter().find_map(|b| b.as_table()).expect("comment table");
        assert_eq!(table.props.corner_radius, Some(radius_of(id)), "comment {id}");
    }
}

#[test]
fn text_that_looks_like_the_placeholder_does_not_stop_the_save() {
    let mut doc = Document::from_text("Notes on __WCTCR_ and \"__WCTCR_0\" in plain text");
    let mut t = Table::new(1, 1, 100.0);
    t.props.corner_radius = Some(CornerRadius::uniform(6.0));
    doc.body.push(Block::Table(t).into());
    let bytes = wordcraft_docx::write(&doc).expect("save succeeds");
    let back = wordcraft_docx::read(&bytes).expect("read docx");
    let table = back.body.iter().find_map(|b| b.as_table()).expect("table");
    assert_eq!(table.props.corner_radius, Some(CornerRadius::uniform(6.0)));
}

#[test]
fn comment_ids_the_reader_renumbers_keep_their_own_radius() {
    // "01" and "1" are different comments; the reader keys the first 1 and gives the second
    // the lowest free key.
    let mut doc = Document::from_text("");
    for id in [1u32, 2] {
        let mut t = Table::new(1, 1, 100.0);
        t.props.corner_radius = Some(CornerRadius::uniform(id as f32 * 3.0));
        let part = doc.add_part(PartKind::Comment, vec![Block::Table(t).into(), Block::Para(Default::default()).into()]);
        doc.comments.insert(id, wordcraft_doc::Comment { part, ..Default::default() });
    }
    let bytes = wordcraft_docx::write(&doc).expect("write docx");
    let xml = zip_entry_text(&bytes, "word/comments.xml");
    assert!(xml.contains(r#"w:id="1""#) && xml.contains(r#"w:id="2""#), "{xml}");
    let renumbered = xml.replacen(r#"w:id="1""#, r#"w:id="01""#, 1).replacen(r#"w:id="2""#, r#"w:id="1""#, 1);
    let back = wordcraft_docx::read(&with_zip_entry(&bytes, "word/comments.xml", &renumbered)).expect("read docx");

    let radius_of = |key: u32| {
        let part = back.comments[&key].part;
        back.parts[&part].blocks.iter().find_map(|b| b.as_table()).and_then(|t| t.props.corner_radius)
    };
    // File "01" became key 1 and file "1" the lowest free key, 0.
    assert_eq!(radius_of(1), Some(CornerRadius::uniform(3.0)));
    assert_eq!(radius_of(0), Some(CornerRadius::uniform(6.0)));
}

#[test]
fn building_block_tables_keep_their_radius_in_both_packages() {
    let mut doc = Document::from_text("");
    let mut t = Table::new(1, 1, 100.0);
    t.props.corner_radius = Some(CornerRadius::uniform(5.0));
    doc.glossary.push(wordcraft_doc::BuildingBlock {
        name: "Rounded".into(),
        gallery: "docParts".into(),
        category: "General".into(),
        blocks: vec![Block::Table(t).into(), Block::Para(Default::default()).into()],
        ..Default::default()
    });
    let zipped = wordcraft_docx::write(&doc).expect("write docx");
    let from_zip = wordcraft_docx::read(&zipped).expect("read docx");
    let from_flat = wordcraft_docx::read_xml(&wordcraft_docx::write_flat(&doc).expect("write flat")).expect("read flat");
    for (name, back) in [("zip", from_zip), ("flat", from_flat)] {
        let table = back.glossary[0].blocks.iter().find_map(|b| b.as_table()).expect("building block table");
        assert_eq!(table.props.corner_radius, Some(CornerRadius::uniform(5.0)), "{name}");
    }
}
