//! `petal run --host ui-headless --layout`: what is wrong with where a frame's
//! text went, read off its draw commands and targets.
//!
//! Text is measured as `text_width` answers under this host, so a script that
//! measures what it draws and this report agree. The host has no font: a
//! window's is usually narrower.

use petal_ui::text::headless_text_width;
use serde_json::Value as Json;

/// `x0, y0, x1, y1`.
type Box4 = [f64; 4];

struct Text<'a> {
    text: &'a str,
    /// Where it is drawn, whole.
    full: Box4,
    /// The part its clip leaves.
    seen: Box4,
}

/// Boxes closer than this are touching, not overlapping: letters do not fill
/// their line.
const SLACK: f64 = 3.0;

fn meet(a: Box4, b: Box4) -> Box4 {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn empty(b: Box4) -> bool {
    b[2] <= b[0] || b[3] <= b[1]
}

fn inside(inner: Box4, outer: Box4) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[2] <= outer[2] && inner[3] <= outer[3]
}

fn rect(c: &Json) -> Box4 {
    let n = |k: &str| c[k].as_f64().unwrap_or(0.0);
    [n("x"), n("y"), n("x") + n("w"), n("y") + n("h")]
}

/// The width of a `text` command.
pub fn width(c: &Json) -> i64 {
    headless_text_width(
        c["text"].as_str().unwrap_or(""),
        c["size"].as_i64().unwrap_or(0),
        c["spacing"].as_f64().unwrap_or(0.0),
    )
}

/// The texts still to be seen at the end of the frame, in draw order. What is
/// drawn into a canvas is placed by whoever draws the canvas, and left out.
fn texts<'a>(commands: &[&'a Json]) -> Vec<Text<'a>> {
    const ALL: Box4 = [f64::MIN, f64::MIN, f64::MAX, f64::MAX];
    let mut out: Vec<Text> = Vec::new();
    let mut clips = vec![ALL];
    let mut canvas = false;
    for c in commands {
        let clip = *clips.last().unwrap_or(&ALL);
        let opaque = c["a"].as_f64().is_none_or(|a| a >= 255.0);
        match c["op"].as_str().unwrap_or("") {
            "set_target" => canvas = c["id"].as_u64() != Some(0),
            _ if canvas => {}
            "clip" => *clips.last_mut().expect("never empty") = rect(c),
            "clip_none" => *clips.last_mut().expect("never empty") = ALL,
            "clip_push" => clips.push(meet(clip, rect(c))),
            "clip_pop" if clips.len() > 1 => {
                clips.pop();
            }
            // A panel drawn over them hides what is under it.
            "rect" if opaque => {
                let cover = meet(rect(c), clip);
                out.retain(|t| !inside(t.seen, cover));
            }
            "text" if c["a"].as_f64() != Some(0.0) => {
                let text = c["text"].as_str().unwrap_or("");
                let (x, y) = (c["x"].as_f64().unwrap_or(0.0), c["y"].as_f64().unwrap_or(0.0));
                let full = [x, y, x + width(c) as f64, y + c["size"].as_f64().unwrap_or(0.0)];
                let seen = meet(full, clip);
                if !text.trim().is_empty() && !empty(seen) {
                    out.push(Text { text, full, seen });
                }
            }
            _ => {}
        }
    }
    out
}

/// One line for each text that leaves the window, runs out of the target it
/// is in, or overlaps another text.
pub fn problems(record: &Json, commands: &[&Json]) -> Vec<String> {
    let texts = texts(commands);
    let mut out = Vec::new();
    let size = |i: usize| record["size"][i].as_f64().unwrap_or(f64::MAX);
    let window = [0.0, 0.0, size(0), size(1)];
    let targets: Vec<(&str, Box4)> = record["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| (t["id"].as_str().unwrap_or(""), rect(t)))
        .collect();
    let past = |t: &Text, b: Box4| (b[0] - t.seen[0]).max(t.seen[2] - b[2]);
    for t in &texts {
        if past(t, window) >= 1.0 || t.seen[1] < 0.0 || t.seen[3] > window[3] {
            out.push(format!("layout: text {:?} leaves the window", t.text));
            continue;
        }
        // The smallest target around the middle of the text is the one it labels.
        let mid = [(t.full[0] + t.full[2]) / 2.0, (t.full[1] + t.full[3]) / 2.0];
        let area = |b: Box4| (b[2] - b[0]) * (b[3] - b[1]);
        let around = targets
            .iter()
            .filter(|(_, b)| inside([mid[0], mid[1], mid[0], mid[1]], *b))
            .min_by(|a, b| area(a.1).total_cmp(&area(b.1)));
        if let Some((id, b)) = around
            && past(t, *b) >= 1.0
        {
            out.push(format!("layout: text {:?} runs {:.0} px out of target {id:?}", t.text, past(t, *b)));
        }
    }
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            let common = meet(a.seen, b.seen);
            let (w, h) = (common[2] - common[0], common[3] - common[1]);
            // The same words a pixel or two away are a shadow.
            let shadow = a.text == b.text && (a.full[0] - b.full[0]).abs() <= 2.0 && (a.full[1] - b.full[1]).abs() <= 2.0;
            if w > SLACK && h > SLACK && !shadow {
                out.push(format!("layout: text {:?} and text {:?} overlap by {w:.0}x{h:.0} px", a.text, b.text));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(commands: Json, targets: Json) -> Vec<String> {
        let record = json!({"size": [200, 100], "targets": targets});
        let list: Vec<&Json> = commands.as_array().unwrap().iter().collect();
        problems(&record, &list)
    }

    fn text(s: &str, x: i32, y: i32) -> Json {
        json!({"op": "text", "text": s, "x": x, "y": y, "size": 10})
    }

    #[test]
    fn it_names_what_leaves_the_window_its_button_or_meets_other_text() {
        // Ten characters at size 10 are 60 px wide.
        assert_eq!(report(json!([text("0123456789", 150, 5)]), json!([])), [
            "layout: text \"0123456789\" leaves the window"
        ]);
        let button = json!([{"id": "Add", "x": 10, "y": 0, "w": 50, "h": 20}]);
        assert_eq!(report(json!([text("0123456789", 12, 5)]), button), [
            "layout: text \"0123456789\" runs 12 px out of target \"Add\""
        ]);
        assert_eq!(report(json!([text("0123456789", 10, 5), text("abc", 60, 7)]), json!([])), [
            "layout: text \"0123456789\" and text \"abc\" overlap by 10x8 px"
        ]);
    }

    #[test]
    fn covered_clipped_shadowed_and_neighbouring_text_is_fine() {
        let panel = json!({"op": "rect", "x": 0, "y": 0, "w": 200, "h": 100});
        let clip = json!({"op": "clip_push", "x": 0, "y": 0, "w": 40, "h": 100});
        let pop = json!({"op": "clip_pop"});
        for ok in [
            json!([text("under", 10, 5), panel, text("over", 10, 5)]),
            json!([clip, text("0123456789", 10, 5), pop, text("abc", 45, 5)]),
            json!([text("abc", 10, 5), text("abc", 11, 6)]),
            json!([text("abc", 10, 5), text("abc", 10, 15)]),
        ] {
            assert_eq!(report(ok.clone(), json!([])), [""; 0], "{ok}");
        }
    }
}
