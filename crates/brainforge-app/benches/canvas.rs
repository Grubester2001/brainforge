//! Canvas costs for a 2,000-card board: reading and writing the file (on open and on
//! every change) and finding what is under the pointer (on every click and drag).

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::fmt::Write as _;
use std::hint::black_box;

use brainforge_app::canvas::Canvas;
use criterion::{Criterion, criterion_group, criterion_main};
use egui::pos2;

/// Cards on the benchmark board, in a 50-wide grid, each joined to the next.
const CARDS: usize = 2_000;

fn board() -> String {
    let mut nodes = String::new();
    let mut edges = String::new();
    for index in 0..CARDS {
        let (x, y) = ((index % 50) * 300, (index / 50) * 200);
        let separator = if index == 0 { "" } else { "," };
        write!(
            nodes,
            r#"{separator}{{"id":"n{index}","type":"text","text":"Card {index}","x":{x},"y":{y},"width":250,"height":120}}"#
        )
        .expect("writing to a String cannot fail");
        if index > 0 {
            let comma = if index == 1 { "" } else { "," };
            write!(
                edges,
                r#"{comma}{{"id":"e{index}","fromNode":"n{}","toNode":"n{index}"}}"#,
                index - 1
            )
            .expect("writing to a String cannot fail");
        }
    }
    format!(r#"{{"nodes":[{nodes}],"edges":[{edges}]}}"#)
}

fn canvas_costs(criterion: &mut Criterion) {
    let text = board();
    let canvas = Canvas::parse(&text).expect("valid board");
    criterion.bench_function("read a 2,000-card canvas", |bench| {
        bench.iter(|| black_box(Canvas::parse(black_box(&text))));
    });
    criterion.bench_function("write a 2,000-card canvas", |bench| {
        bench.iter(|| black_box(canvas.to_json()));
    });
    criterion.bench_function("card and edge under the pointer, 2,000 cards", |bench| {
        bench.iter(|| {
            let point = black_box(pos2(7_480.0, 3_950.0));
            black_box((canvas.node_at(point), canvas.edge_at(point, 6.0)))
        });
    });
}

criterion_group!(benches, canvas_costs);
criterion_main!(benches);
