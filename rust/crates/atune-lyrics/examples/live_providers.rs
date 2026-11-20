//! Live check (NOT run by `cargo test`): try the 9 remaining lyrics
//! providers anonymously for "Bohemian Rhapsody" / Queen and report how
//! many parseable lyric lines each returns. Paxsenix needs an API key
//! from settings, so without one it reports zero results.
#![allow(clippy::expect_used)] // example only, not production code.
use atune_lyrics::{
    is_ttml, parse_lyrics, parse_ttml, BetterLyricsClient, BinimumClient, LrcRedClient,
    MegalobizClient, MusixmatchClient, PaxsenixClient, SimpMusicClient, UnisonClient,
    YouLyPlusClient,
};
use std::time::Duration;

const TITLE: &str = "Bohemian Rhapsody";
const ARTIST: &str = "Queen";
const ALBUM: &str = "A Night at the Opera";
const DURATION: i64 = 355;
const VIDEO_ID: &str = "fJ9rUzIMcZQ";

fn report(name: &str, texts: &[String]) {
    // Same routing as `displayLyricsText`: TTML goes through
    // `parse_ttml`, everything else through `parse_lyrics` (which
    // itself does not handle TTML, exactly like Kotlin's `parseLyrics`).
    let entries: usize = texts
        .iter()
        .map(|t| {
            if is_ttml(t) {
                parse_ttml(t).len()
            } else {
                parse_lyrics(t).len()
            }
        })
        .sum();
    let preview = texts
        .first()
        .map(|t| t.chars().take(80).collect::<String>());
    println!(
        "{name}: ok results={} entries={entries} preview={preview:?}",
        texts.len()
    );
}

async fn run<Fut>(name: &str, secs: u64, fut: Fut)
where
    Fut: std::future::Future<Output = Result<Vec<String>, String>>,
{
    match tokio::time::timeout(Duration::from_secs(secs), fut).await {
        Ok(Ok(texts)) => report(name, &texts),
        Ok(Err(e)) => println!("{name}: ERR {e}"),
        Err(_) => println!("{name}: TIMEOUT after {secs}s"),
    }
}

#[tokio::main]
async fn main() {
    let better = BetterLyricsClient::new().expect("betterlyrics client");
    run("betterlyrics", 60, async {
        Ok(better
            .get_all_lyrics(TITLE, ARTIST, Some(ALBUM), DURATION)
            .await)
    })
    .await;

    let youly = YouLyPlusClient::new().expect("youlyplus client");
    run("youlyplus", 60, async {
        Ok(youly
            .get_all_lyrics(TITLE, ARTIST, Some(ALBUM), DURATION)
            .await)
    })
    .await;

    let binimum = BinimumClient::new().expect("binimum client");
    run("binimum", 60, async {
        binimum
            .get_all_lyrics(TITLE, ARTIST, Some(ALBUM), DURATION)
            .await
            .map_err(|e| e.to_string())
    })
    .await;

    let lrcred = LrcRedClient::new().expect("lrcred client");
    run("lrcred", 60, async {
        lrcred
            .get_all_lyrics(TITLE, ARTIST, DURATION)
            .await
            .map_err(|e| e.to_string())
    })
    .await;

    let mega = MegalobizClient::new().expect("megalobiz client");
    run("megalobiz", 60, async {
        mega.get_lyrics(TITLE, ARTIST)
            .await
            .map(|text| vec![text])
            .map_err(|e| e.to_string())
    })
    .await;

    let simp = SimpMusicClient::new().expect("simpmusic client");
    run("simpmusic", 60, async {
        Ok(simp.get_all_lyrics(VIDEO_ID, DURATION).await)
    })
    .await;

    let unison = UnisonClient::new().expect("unison client");
    run("unison", 60, async {
        Ok(unison
            .get_all_lyrics(Some(VIDEO_ID), TITLE, ARTIST, Some(ALBUM), DURATION)
            .await
            .into_iter()
            .map(|item| item.lyrics)
            .collect())
    })
    .await;

    let pax = PaxsenixClient::new().expect("paxsenix client");
    run("paxsenix", 60, async {
        Ok(pax.get_all_lyrics(TITLE, ARTIST, DURATION).await)
    })
    .await;

    let musix = MusixmatchClient::new().expect("musixmatch client");
    run("musixmatch", 120, async {
        musix
            .get_all_lyrics(TITLE, ARTIST, Some(ALBUM), DURATION)
            .await
            .map_err(|e| e.to_string())
    })
    .await;
}
