//! Core module costs: finding the previous daily note in a large vault (every path's
//! name is parsed as a date), and expanding a template. Both run on a key press, so
//! each must take well under a 16 ms frame. Also converting one long note, which the
//! format converter does for every note of a vault.

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::hint::black_box;

use brainforge_app::modules::converter::{Conversions, LinkLookup, convert};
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

/// Every Markdown link resolves; no Zettelkasten notes.
struct AllLinks;

impl LinkLookup for AllLinks {
    fn wikilink_target(&self, destination: &str) -> Option<String> {
        Some(destination.trim_end_matches(".md").to_owned())
    }

    fn zettel_name(&self, _id: &str) -> Option<String> {
        None
    }
}

fn note_conversion(criterion: &mut Criterion) {
    let section = "## Day\n\n{{[[TODO]]}} read ^^key^^ ideas in [the plan](Plan.md), \
                   #[[big project]] and `::code::`\n\n```\n::kept::\n```\n\n";
    let note = section.repeat(100);
    let conversions = Conversions {
        highlights: true,
        roam_tasks: true,
        roam_tags: true,
        markdown_links: true,
        zettelkasten: true,
    };
    criterion.bench_function("convert a 100-section note", |bench| {
        bench.iter(|| black_box(convert(black_box(&note), conversions, &AllLinks)));
    });
}

criterion_group!(
    benches,
    previous_daily_note,
    template_expansion,
    note_conversion
);
criterion_main!(benches);
