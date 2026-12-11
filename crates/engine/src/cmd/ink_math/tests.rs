use serde_json::json;
use wordcraft_doc::para::InlineObject;

use crate::{CmdError, Session};

fn session() -> Session {
    let mut s = Session::new(wordcraft_doc::Document::new());
    s.run("document.setText", &json!({"text": "Area of a circle: \nNext line."})).unwrap();
    s
}

fn equations(s: &Session) -> Vec<String> {
    s.doc
        .body
        .iter()
        .filter_map(|b| b.as_para())
        .flat_map(|p| p.objects.iter())
        .filter_map(|o| match o {
            InlineObject::Equation { linear, .. } => Some(linear.clone()),
            _ => None,
        })
        .collect()
}

fn ink_count(s: &Session) -> usize {
    s.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| p.objects.iter()).filter(|o| o.ink().is_some()).count()
}

/// Typed (or corrected) linear text goes in as a real equation, one undo step, whatever strokes come
/// with it.
#[test]
fn typed_text_inserts_a_real_equation_in_one_undo_step() {
    let mut s = session();
    let before = s.doc.plain_text(wordcraft_doc::StoryRef::Body);
    let r = s.run("insert.inkEquation", &json!({"text": " A=πr^2 ", "strokes": [[[0, 0], [10, 10]]]})).unwrap();
    assert_eq!(r["recognized"], json!(false), "typed, not read");
    let eqs = equations(&s);
    assert_eq!(eqs.len(), 1, "{eqs:?}");
    assert!(eqs[0].contains('π') && eqs[0].contains('r'), "the equation holds what was typed: {eqs:?}");
    assert!(s.math.is_none(), "the inserted equation isn't left open for editing");
    s.run("edit.undo", &json!({})).unwrap();
    assert!(equations(&s).is_empty());
    assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body), before);
}

/// Strokes alone need a recogniser; without a handwriting add-in the command says so and changes
/// nothing. Nothing at all opens the Math Input box instead.
#[test]
fn strokes_without_a_recogniser_are_refused_with_a_way_forward() {
    let mut s = session();
    let before = s.doc.clone();
    let err = s.run("insert.inkEquation", &json!({"strokes": [[[0, 0], [5, 9], [10, 0]], [[2, 5], [8, 5]]]})).unwrap_err();
    let CmdError::Failed(msg) = err else { panic!("a failure, not {err:?}") };
    assert!(msg.contains("add-in") && msg.contains("type the equation"), "{msg}");
    assert_eq!(s.doc, before, "nothing changed");
    assert!(super::recognize(&s, &[vec![[0.0, 0.0]]]).is_none(), "no recogniser is wired in yet");

    let r = s.run("insert.inkEquation", &json!({})).unwrap();
    assert_eq!(r["opened"], json!("inkEquation"));
    assert!(s.ui_requests.iter().any(|q| q["open"] == json!("inkEquation")), "the window is asked to open the box");
    assert!(equations(&s).is_empty());
}

/// Malformed strokes and text are refused, not inserted.
#[test]
fn hostile_strokes_and_text_are_refused() {
    let mut s = session();
    for bad in [
        json!({"strokes": "x"}),
        json!({"strokes": [[["a", 1]]]}),
        json!({"strokes": [[[1]]]}),
        json!({"strokes": [[[1, 2, 3]]]}),
        json!({"strokes": [[]]}),
        json!({"text": 5}),
        json!({"text": "x".repeat(70_000)}),
        json!({"strokes": vec![vec![[0, 0]]; super::MAX_STROKES + 1]}),
    ] {
        assert!(s.run("insert.inkEquation", &bad).is_err(), "{bad}");
    }
    assert!(equations(&s).is_empty());
}

/// Ink to Math takes the lasso-selected strokes: without a recogniser it refuses, keeps the ink and
/// opens the box with the strokes; given the text it replaces the strokes with the equation.
#[test]
fn ink_to_math_turns_the_lasso_selected_strokes_into_an_equation() {
    let mut s = session();
    assert!(s.run("draw.inkToMath", &json!({"text": "x"})).is_err(), "nothing selected");
    s.run("draw.stroke", &json!({"page": 0, "points": [[100, 300], [140, 340]]})).unwrap();
    s.run("draw.stroke", &json!({"page": 0, "points": [[100, 340], [140, 300]]})).unwrap();
    s.run("draw.lasso", &json!({"page": 0, "points": [[80, 280], [160, 280], [160, 360], [80, 360]]})).unwrap();
    assert_eq!(ink_count(&s), 2);

    s.ui_requests.clear();
    let err = s.run("draw.inkToMath", &json!({})).unwrap_err();
    assert!(err.to_string().contains("add-in"), "{err}");
    assert_eq!(ink_count(&s), 2, "the ink stays");
    let ask = s.ui_requests.iter().find(|q| q["open"] == json!("inkEquation")).expect("the box opens with the ink");
    assert_eq!(ask["strokes"].as_array().map(Vec::len), Some(2), "both strokes go to the box");

    let r = s.run("draw.inkToMath", &json!({"text": "x^2"})).unwrap();
    assert_eq!(r["removed"], json!(2));
    assert_eq!(ink_count(&s), 0, "the strokes became the equation");
    assert_eq!(equations(&s).len(), 1);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!((ink_count(&s), equations(&s).len()), (2, 0), "one undo step brings the ink back");
}
