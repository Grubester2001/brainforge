//! Canvas tabs: moving, joining, deleting and adding cards, opening file cards, and the
//! module switch. Every change is checked in the saved file.

use egui::{Event, Key, Pos2, vec2};

use super::*;
use crate::canvas::{Canvas, NodeKind, Side};
use crate::modules::Module;
use crate::workspace::canvas::CanvasView;

const BOARD: &str = r#"{"nodes": [
    {"id": "a", "type": "text", "text": "Alpha", "x": 0, "y": 0, "width": 200, "height": 100},
    {"id": "b", "type": "text", "text": "Beta", "x": 400, "y": 0, "width": 200, "height": 100},
    {"id": "n", "type": "file", "file": "Home.md", "x": 0, "y": 300, "width": 200, "height": 100}
]}"#;

/// The fixture vault plus `Board.canvas`, opened.
fn board() -> (Fixture, Harness<'static, Workspace>) {
    let fixture = fixture();
    fs::write(fixture.vault.path().join("Board.canvas"), BOARD).unwrap();
    // Short frames: a double click must fit in egui's 0.3 s.
    let mut harness = harness_stepped(&fixture, FakeClipboard::default(), 1.0 / 60.0);
    open(&mut harness, "Board.canvas");
    (fixture, harness)
}

fn view(workspace: &Workspace) -> &CanvasView {
    let pane = workspace.pane(workspace.active_pane).unwrap();
    match &pane.tabs[pane.active].content {
        TabContent::Canvas(view) => view,
        _ => panic!("not a canvas tab"),
    }
}

fn card(harness: &Harness<'_, Workspace>, index: usize) -> egui::Rect {
    view(harness.state()).screen_rect(index).unwrap()
}

/// The canvas as saved.
fn saved(fixture: &Fixture) -> Canvas {
    Canvas::parse(&read(fixture, "Board.canvas")).unwrap()
}

/// Press at `from`, move to `to` and let go.
fn drag(harness: &mut Harness<'_, Workspace>, from: Pos2, to: Pos2) {
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    harness.hover_at(from + (to - from) * 0.5);
    harness.step();
    harness.hover_at(to);
    harness.step();
    harness.drop_at(to);
    harness.run();
}

fn click(harness: &mut Harness<'_, Workspace>, at: Pos2) {
    harness.hover_at(at);
    harness.step();
    harness.drag_at(at);
    harness.step();
    harness.drop_at(at);
    harness.step();
}

/// Let half a second pass, so the next click does not continue a double click.
fn pause(harness: &mut Harness<'_, Workspace>) {
    for _ in 0..30 {
        harness.step();
    }
}

fn double_click(harness: &mut Harness<'_, Workspace>, at: Pos2) {
    pause(harness);
    click(harness, at);
    click(harness, at);
    harness.run();
}

#[test]
fn dragging_a_card_moves_it_and_saves() {
    // Arrange
    let (fixture, mut harness) = board();
    let start = card(&harness, 0).center();

    // Act
    drag(&mut harness, start, start + vec2(60.0, 30.0));

    // Assert
    let moved = saved(&fixture).nodes[0].rect;
    assert!(moved.min.x > 0.0 && moved.min.y > 0.0, "moved to {moved:?}");
    assert_eq!(moved.min, moved.min.round());
    assert_eq!(moved.size(), vec2(200.0, 100.0));
    assert_eq!(saved(&fixture).nodes[1].rect.min.x, 400.0);
}

#[test]
fn dragging_from_a_side_handle_joins_cards() {
    // Arrange
    let (fixture, mut harness) = board();
    let first = card(&harness, 0).center();
    click(&mut harness, first);
    let handle = card(&harness, 0).right_center();

    // Act
    let target = card(&harness, 1).center();
    drag(&mut harness, handle, target);

    // Assert
    let edges = saved(&fixture).edges;
    assert_eq!(edges.len(), 1);
    assert_eq!(
        (edges[0].from_node.as_str(), edges[0].to_node.as_str()),
        ("a", "b")
    );
    assert_eq!(
        (edges[0].from_side, edges[0].to_side),
        (Some(Side::Right), Some(Side::Left))
    );
}

#[test]
fn delete_removes_the_selected_card() {
    // Arrange
    let (fixture, mut harness) = board();
    let second = card(&harness, 1).center();
    click(&mut harness, second);

    // Act
    harness.key_press(Key::Delete);
    harness.run();

    // Assert
    let ids: Vec<String> = saved(&fixture)
        .nodes
        .into_iter()
        .map(|node| node.id)
        .collect();
    assert_eq!(ids, ["a", "n"]);
}

#[test]
fn double_clicks_add_text_cards_and_open_file_cards() {
    // Arrange
    let (fixture, mut harness) = board();
    // Empty spots: right of the file card, and between the top cards.
    let empty = Pos2::new(card(&harness, 1).center().x, card(&harness, 2).center().y);
    let elsewhere = Pos2::new(
        (card(&harness, 0).right() + card(&harness, 1).left()) / 2.0,
        card(&harness, 0).bottom() + 20.0,
    );

    // Act
    double_click(&mut harness, empty);
    harness.event(Event::Text("Idea".to_owned()));
    harness.run();
    pause(&mut harness);
    click(&mut harness, elsewhere);
    harness.run();
    let added = saved(&fixture).nodes.last().cloned().unwrap();
    let file = card(&harness, 2).center();
    double_click(&mut harness, file);

    // Assert
    assert_eq!(
        added.kind,
        NodeKind::Text {
            text: "Idea".to_owned()
        }
    );
    assert_eq!(saved(&fixture).nodes.len(), 4);
    assert_eq!(harness.state().active_path().unwrap().as_str(), "Home.md");
}

#[test]
fn new_canvas_command_and_module_switch() {
    // Arrange
    let fixture = fixture();
    fs::write(fixture.vault.path().join("Board.canvas"), BOARD).unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());

    // Act
    run(&mut harness, Command::NewCanvas);
    let created = view(harness.state()).canvas().cloned();
    harness
        .state_mut()
        .modules
        .set_enabled(Module::Canvas, false);
    run(&mut harness, Command::NewCanvas);
    open(&mut harness, "Board.canvas");

    // Assert
    assert_eq!(created, Some(Canvas::default()));
    assert!(fixture.vault.path().join("Untitled.canvas").exists());
    assert!(!fixture.vault.path().join("Untitled 1.canvas").exists());
    let pane = harness.state().pane(harness.state().active_pane).unwrap();
    assert!(matches!(
        pane.tabs[pane.active].content,
        TabContent::File(_)
    ));
}
