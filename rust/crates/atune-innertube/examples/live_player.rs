//! Live check: anonymous WEB_REMIX `player` POST for fJ9rUzIMcZQ.
//! Expected: HTTP 200, playability UNPLAYABLE, videoDetails present.
//! Run: cargo run -p atune-innertube --example live_player --offline=false
#![allow(clippy::expect_used, clippy::print_stdout)]
use atune_innertube::{parse_player_response, InnertubeClient};

#[tokio::main]
async fn main() {
    let client = InnertubeClient::new().expect("client");
    let raw = client
        .player_raw("fJ9rUzIMcZQ")
        .await
        .expect("player request");
    let summary = parse_player_response(&raw).expect("player parse");
    println!(
        "player live ok: playability {:?}, title {:?}, length {:?}s, audio formats {}, video formats {}",
        summary.playability,
        summary.title,
        summary.length_seconds,
        summary.audio_formats.len(),
        summary.video_formats.len()
    );
}
