//! Appearance costs paid every frame or on every theme save: translating interface
//! text (each label goes through `t`, so a frame does hundreds of lookups), filling
//! placeholders, and painting a user theme's colors over its base.

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::collections::HashMap;
use std::hint::black_box;

use brainforge_app::i18n::{self, Catalog, Locale, t, tf};
use brainforge_app::theme::CustomTheme;
use criterion::{Criterion, criterion_group, criterion_main};

/// Entries in the benchmark translation, about the size of a full interface.
const MESSAGES: usize = 2_000;

fn translation(criterion: &mut Criterion) {
    criterion.bench_function("t: english, no catalog", |bench| {
        bench.iter(|| t(black_box("Readable line length")));
    });
    let mut messages: HashMap<String, String> = (0..MESSAGES)
        .map(|index| (format!("Message {index}"), format!("Nachricht {index}")))
        .collect();
    messages.insert("Readable line length".into(), "Lesbare Zeilenlänge".into());
    let locale = Locale {
        name: "Deutsch".into(),
        messages,
    };
    i18n::install(Some(Catalog::new(&locale)));
    criterion.bench_function("t: translated", |bench| {
        bench.iter(|| t(black_box("Readable line length")));
    });
    criterion.bench_function("tf: one placeholder", |bench| {
        bench.iter(|| {
            tf(
                black_box("Also used by: {commands}"),
                &[("commands", "Bold")],
            )
        });
    });
    i18n::install(None);
}

fn theme_paint(criterion: &mut Criterion) {
    let theme: CustomTheme = toml::from_str(
        "name = \"Forest\"\n[colors]\npanel = \"#1b2b22\"\nwindow = \"#20332a\"\n\
         accent = \"#3fa66b\"\ntext = \"#e0eee5\"\nlink = \"#7fd1a0\"\n",
    )
    .expect("valid theme");
    criterion.bench_function("user theme visuals", |bench| {
        bench.iter(|| black_box(&theme).visuals());
    });
}

criterion_group!(benches, translation, theme_paint);
criterion_main!(benches);
