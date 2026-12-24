//! Export costs for a long note (about 40 pages): HTML and PDF. Export runs when the
//! user picks a file, so it should finish well within a second.

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::fmt::Write as _;
use std::hint::black_box;

use brainforge_export::NoResolver;
use brainforge_export::html::to_html;
use brainforge_export::pdf::to_pdf;
use criterion::{Criterion, criterion_group, criterion_main};

/// Sections in the benchmark note.
const SECTIONS: usize = 100;

/// A long note mixing every common block type.
fn long_note() -> String {
    let mut note = String::new();
    for section in 0..SECTIONS {
        let _ = write!(
            note,
            "## Section {section}\n\n\
             Some **bold** and *italic* text with a [link](https://example.com) and \
             `inline code`, long enough to wrap over a couple of lines in the PDF.\n\n\
             - first item\n- [ ] a task\n- [x] a done task\n\n\
             ```rust\nfn section_{section}() -> usize {{\n    {section}\n}}\n```\n\n\
             | Key | Value |\n|---|---|\n| a | {section} |\n\n\
             > A quote to finish the section.\n\n"
        );
    }
    note
}

fn exports(criterion: &mut Criterion) {
    let note = long_note();
    criterion.bench_function("HTML export of a 100-section note", |bench| {
        bench.iter(|| black_box(to_html("Long", black_box(&note), &NoResolver)));
    });
    criterion.bench_function("PDF export of a 100-section note", |bench| {
        bench.iter(|| black_box(to_pdf("Long", black_box(&note), &NoResolver)));
    });
}

criterion_group!(benches, exports);
criterion_main!(benches);
