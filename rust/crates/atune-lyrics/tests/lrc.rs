#![allow(clippy::expect_used)] // tests may expect; production code must not.
use atune_lyrics::parse_lrc_line;

#[test]
fn lrc_line_parses_timestamp() {
    let line = parse_lrc_line("[01:23.45] hello").expect("timed line");
    assert_eq!(line.start_ms, 83_450);
    assert_eq!(line.text, " hello");
}

#[test]
fn lrc_line_rejects_plain_text() {
    assert!(parse_lrc_line("no timestamp here").is_none());
}
