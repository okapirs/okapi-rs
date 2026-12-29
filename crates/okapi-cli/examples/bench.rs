//! Times JSON or HTML to XLIFF in memory: the counterpart of oracle/bench/Bench.java.

use std::time::{Duration, Instant};
use std::{env, fs, hint};

use okapi_core::{Filter, decode};
use okapi_html::HtmlFilter;
use okapi_json::JsonFilter;
use okapi_xliff::Options;

fn main() {
    let json = JsonFilter::new(Default::default()).expect("the default configuration is valid");
    let html = HtmlFilter::default();
    for file in env::args().skip(1) {
        let filter: &dyn Filter = match file.ends_with(".json") {
            true => &json,
            false => &html,
        };
        let input = fs::read(&file).expect("readable input");
        let warm_until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < warm_until {
            hint::black_box(extract(filter, &input));
        }
        let runs = (60_000_000 / input.len().max(1)).clamp(15, 2000);
        let mut times: Vec<_> = (0..runs)
            .map(|_| {
                let start = Instant::now();
                hint::black_box(extract(filter, hint::black_box(&input)));
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let size = extract(filter, &input).len();
        println!(
            "{file}\t{}\t{size}\t{:.4}\t{:.4}",
            input.len(),
            times[0],
            times[times.len() / 2]
        );
    }
}

fn extract(filter: &dyn Filter, bytes: &[u8]) -> String {
    let (input, encoding) = decode(bytes).expect("UTF-8 input");
    let options = Options {
        original: "unknown",
        source_language: "en",
        target_language: Some("pl"),
        mime_type: filter.mime_type(),
        encoding: encoding.name(),
        config_id: None,
    };
    okapi_xliff::extract(filter, &input, options).expect("a valid document")
}
