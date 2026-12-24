//! Database view cost: the rows of a filtered, sorted base over a 10,000-note vault.
//! Rows are recomputed whenever the vault changes while a base tab is shown, so this
//! should stay within a few frames.

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::hint::black_box;

use brainforge_app::bases::Base;
use brainforge_core::Vault;
use criterion::{Criterion, criterion_group, criterion_main};

/// Notes in the benchmark vault.
const NOTES: usize = 10_000;

const BASE: &str = "filters: file.hasTag(\"tag-3\") && rating > 2\nformulas:\n  \
                    score: rating * 10\nviews:\n  - order: [file.name, author, \
                    formula.score]\n    sort:\n      - property: rating\n        \
                    direction: DESC\n";

fn base_rows(criterion: &mut Criterion) {
    let folder = tempfile::tempdir().expect("temp dir");
    for index in 0..NOTES {
        let text = format!(
            "---\nauthor: Author {}\nrating: {}\n---\n# Note {index}\n\n#tag-{}\n",
            index % 97,
            index % 5,
            index % 10
        );
        std::fs::write(folder.path().join(format!("Note {index}.md")), text).expect("write note");
    }
    let vault = Vault::open(folder.path(), None).expect("open vault");
    let base = Base::parse(BASE).expect("valid base");
    criterion.bench_function("base rows over 10,000 notes", |bench| {
        bench.iter(|| black_box(base.rows(0, &vault, "2026-12-24")));
    });
}

criterion_group!(benches, base_rows);
criterion_main!(benches);
