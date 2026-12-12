//! Table Design › Borders › Corner Radius (`table.cornerRadius`).

use serde_json::json;
use wordcraft_doc::props::CornerRadius;
use wordcraft_doc::{Document, StoryRef};

use crate::{Selection, Session};

/// A document with one 2 x 2 table, the caret in its first cell.
fn session() -> Session {
    let mut s = Session::new(Document::from_text(""));
    s.run("insert.table", &json!({"rows": 2, "cols": 2})).unwrap();
    s
}

fn radius(s: &Session) -> Option<CornerRadius> {
    let (tp, _, _) = s.sel.focus.path.cell().expect("caret in a cell");
    s.doc.table(StoryRef::Body, &tp).expect("table").props.corner_radius
}

#[test]
fn corner_radius_sets_all_then_one_corner_and_undoes() {
    let mut s = session();
    s.run("table.cornerRadius", &json!({"radius": 8})).unwrap();
    assert_eq!(radius(&s), Some(CornerRadius::uniform(8.0)));

    // One corner changes; the others keep theirs.
    s.run("table.cornerRadius", &json!({"topEnd": 2})).unwrap();
    let r = radius(&s).expect("rounded");
    assert!(r.top_end < r.top_start && r.top_start == r.bottom_end && r.bottom_end == r.bottom_start, "{r:?}");

    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(radius(&s), Some(CornerRadius::uniform(8.0)), "undo puts the corner back");

    // Zero everywhere is square: no radius at all, so the table saves as before.
    s.run("table.cornerRadius", &json!({"radius": 0})).unwrap();
    assert_eq!(radius(&s), None);
}

#[test]
fn corner_radius_refuses_bad_values_and_changes_nothing() {
    let mut s = session();
    let before = s.doc.clone();
    for bad in [json!({}), json!({"radius": -1}), json!({"radius": "big"}), json!({"topStart": 1e9})] {
        assert!(s.run("table.cornerRadius", &bad).is_err(), "{bad}");
        assert_eq!(s.doc, before, "{bad}");
    }
}

#[test]
fn corner_radius_needs_a_table() {
    let mut s = Session::new(Document::from_text("No table here."));
    s.sel = Selection::caret(s.doc.end_of(StoryRef::Body));
    assert!(s.run("table.cornerRadius", &json!({"radius": 8})).is_err());
}
