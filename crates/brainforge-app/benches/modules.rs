//! Core module costs: finding the previous daily note in a large vault (every path's
//! name is parsed as a date), and expanding a template. Both run on a key press, so
//! each must take well under a 16 ms frame.

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::hint::black_box;

use brainforge_app::modules::templates::{TemplateContext, expand};
use brainforge_app::modules::{NoteSeries, adjacent_note};
use brainforge_core::VaultPath;
use chrono::{Days, NaiveDate};
use criterion::{Criterion, criterion_group, criterion_main};

/// Daily notes in the benchmark vault (ten years).
const DAILY_NOTES: u64 = 3_650;
/// Other notes in the benchmark vault.
const OTHER_NOTES: usize = 10_000;

/// A vault of ten years of daily notes in `Journal/` plus many unrelated notes.
fn vault_paths(first_day: NaiveDate) -> Vec<VaultPath> {
    let daily = (0..DAILY_NOTES).map(|offset| {
        let day = first_day + Days::new(offset);
        format!("Journal/{}.md", day.format("%Y-%m-%d"))
    });
    let others = (0..OTHER_NOTES).map(|index| format!("Notes/Topic {index}.md"));
    daily
        .chain(others)
        .map(|path| VaultPath::new(&path).expect("valid benchmark path"))
        .collect()
}

fn previous_daily_note(criterion: &mut Criterion) {
    let first_day = NaiveDate::from_ymd_opt(2016, 1, 1).expect("valid date");
    let paths = vault_paths(first_day);
    let series = NoteSeries {
        folder: "Journal".to_owned(),
        format: "YYYY-MM-DD".to_owned(),
        template: String::new(),
    };
    let from = first_day + Days::new(DAILY_NOTES / 2);
    criterion.bench_function("previous daily note among 13,650 files", |bench| {
        bench.iter(|| black_box(adjacent_note(&series, paths.iter(), black_box(from), false)));
    });
}

fn template_expansion(criterion: &mut Criterion) {
    let section = "## {{title}}\n\nCreated {{date}} at {{time}} ({{date:dddd, MMMM Do YYYY}})\n\n";
    let template = section.repeat(20);
    let when = NaiveDate::from_ymd_opt(2026, 12, 23)
        .and_then(|date| date.and_hms_opt(9, 30, 0))
        .expect("valid date");
    let context = TemplateContext {
        title: "Meeting",
        when,
        date_format: "YYYY-MM-DD",
        time_format: "HH:mm",
    };
    criterion.bench_function("expand a 20-section template", |bench| {
        bench.iter(|| black_box(expand(black_box(&template), &context)));
    });
}

criterion_group!(benches, previous_daily_note, template_expansion);
criterion_main!(benches);
