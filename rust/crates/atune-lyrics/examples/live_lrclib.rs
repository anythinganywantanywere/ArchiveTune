//! Live check (NOT run by `cargo test`): LRCLib + KuGou anonymous fetch
//! for "Bohemian Rhapsody" / Queen, parsed by `parse_lyrics`.
#![allow(clippy::expect_used)] // example only, not production code.
use atune_lyrics::{parse_lyrics, KugouClient, LrcLibClient};

#[tokio::main]
async fn main() {
    let lrc = LrcLibClient::new().expect("lrclib client");
    let text = lrc
        .get_lyrics("Bohemian Rhapsody", "Queen", 355, None)
        .await
        .expect("lrclib live fetch");
    let entries = parse_lyrics(&text);
    println!(
        "lrclib live ok: {} entries, first: {:?}",
        entries.len(),
        entries.first()
    );

    let kg = KugouClient::new().expect("kugou client");
    let songs = kg
        .search_songs("Bohemian Rhapsody")
        .await
        .expect("kugou song search");
    let hash = &songs
        .data
        .info
        .first()
        .expect("kugou song search returned a hit")
        .hash;
    let lrc_text = kg.get_lyrics_by_hash(hash).await.expect("kugou lyrics");
    let kentries = parse_lyrics(&lrc_text);
    println!("kugou live ok: hash {hash}, {} entries", kentries.len());
}
