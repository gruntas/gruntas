//! The wire documents of a machine's presence and status board that carry
//! its form and its six-hour load history (`fixtures/sealed_records.json`),
//! read by the current types and by the types as they were before those
//! fields: the corpus a reader in another language can be held to.

use gruntas_core::presence::{Announcement, Form};
use gruntas_core::status::Board;
use serde::Deserialize;
use serde_json::Value;

fn corpus() -> Value {
    serde_json::from_str(include_str!("fixtures/sealed_records.json")).unwrap()
}

/// The presence as it was before `form`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviousAnnouncement {
    device: String,
    name: String,
    version: String,
    online_since_ms: i64,
}

/// The board as it was before `loadHistory`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviousBoard {
    device: String,
    published_at: String,
    #[serde(default)]
    sessions: Vec<String>,
}

#[test]
fn ic01_every_presence_case_reads_as_its_form_now_and_without_it_before() {
    let corpus = corpus();
    let cases = corpus["presence"].as_array().unwrap();
    assert!(cases.len() >= 6);
    for c in cases {
        let now: Announcement = serde_json::from_value(c["doc"].clone()).unwrap();
        let want = c["form"].as_str().map(|f| match f {
            "desktop" => Form::Desktop,
            "laptop" => Form::Laptop,
            "mini" => Form::Mini,
            other => panic!("the corpus names a form this test does not know: {other}"),
        });
        assert_eq!(now.form, want, "{}", c["case"]);
        let before: PreviousAnnouncement = serde_json::from_value(c["doc"].clone()).unwrap();
        assert_eq!(
            (
                before.device,
                before.name,
                before.version,
                before.online_since_ms
            ),
            (
                "d".into(),
                "n".into(),
                c["doc"]["version"].as_str().unwrap().into(),
                1
            ),
            "{}",
            c["case"]
        );
    }
}

#[test]
fn ic01_every_board_case_reads_as_its_history_now_and_without_it_before() {
    let corpus = corpus();
    let cases = corpus["board"].as_array().unwrap();
    assert!(cases.len() >= 4);
    for c in cases {
        let now: Board = serde_json::from_value(c["doc"].clone()).unwrap();
        let want: Vec<u64> = c["load"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_u64().unwrap())
            .collect();
        let got: Vec<u64> = now
            .load_history
            .iter()
            .map(|s| u64::from(s.percent))
            .collect();
        assert_eq!(got, want, "{}", c["case"]);
        let before: PreviousBoard = serde_json::from_value(c["doc"].clone()).unwrap();
        assert_eq!(
            (
                before.device.as_str(),
                before.published_at.as_str(),
                before.sessions.len()
            ),
            ("d", "2026-11-30T06:00:00Z", 0),
            "{}",
            c["case"]
        );
    }
}
