//! Live check (NOT run by `cargo test`): anonymous WEB_REMIX search
//! against music.youtube.com, parsed by `parse_search_summary`.
//! Run: `cargo run -p atune-innertube --example live_search --offline`
//! will fail (needs network); run without `--offline`.
#![allow(clippy::expect_used)] // example only, not production code.
use atune_innertube::InnertubeClient;

#[tokio::main]
async fn main() {
    let client = InnertubeClient::new().expect("client builds");
    match client.search_summary("bohemian rhapsody").await {
        Ok(page) => {
            let total: usize = page.summaries.iter().map(|s| s.items.len()).sum();
            println!(
                "live search ok: {} summaries, {total} items",
                page.summaries.len()
            );
            for item in page.summaries.into_iter().flat_map(|s| s.items).take(3) {
                println!("  {item:?}");
            }
        }
        Err(e) => {
            eprintln!("live search failed: {e}");
            std::process::exit(1);
        }
    }
}
