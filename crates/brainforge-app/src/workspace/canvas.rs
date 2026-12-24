//! The tab of a `.canvas` file: cards and edges on a plane that pans (drag the
//! background) and zooms (scroll wheel). Cards move by dragging, resize from their
//! bottom-right corner, and join by dragging from a side handle onto another card.
//! Double-click the background for a new text card, a text card to edit it, a file
//! card to open the file. Delete removes the selected card or edge.

use std::collections::HashMap;
use std::path::Path;

use brainforge_core::{Vault, VaultPath};
use egui::epaint::CubicBezierShape;
use egui::{
    Color32, CornerRadius, FontId, Image, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    TextEdit, Ui, Vec2, WidgetInfo,
};

use super::util::{unique_path, write_vault_file};
use super::{OpenIn, Workspace};
use crate::canvas::{Canvas, MIN_SIZE, NEW_CARD, NodeKind, Side, bezier, color};
use crate::graph::render::Camera;
use crate::media::{FileKind, file_uri};

/// Radius of the side handles that start an edge, in pixels.
const HANDLE_RADIUS: f32 = 6.0;
/// Size of the resize grip in a selected card's corner, in pixels.
const GRIP: f32 = 14.0;
/// Text size of cards at zoom 1.
const TEXT_SIZE: f32 = 14.0;
/// Space between a card's edge and its text at zoom 1.
const PADDING: f32 = 10.0;
/// Text smaller than this many pixels is not drawn (unreadable when zoomed out).
const MIN_TEXT_PIXELS: f32 = 3.0;
/// Characters of a note shown on its card.
const PREVIEW_CHARS: usize = 1_500;
/// Fit never zooms in past this, so a canvas with one small card stays life-size.
const MAX_FIT_ZOOM: f32 = 1.0;

/// What a click on the canvas asks the workspace to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasAction {
    /// Open a file card's file.
    Open(VaultPath, OpenIn),
    /// Open a link card's page.
    OpenUrl(String),
    /// Write the canvas file.
    Save(String),
}

/// The selected card or edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selection {
    Node(usize),
    Edge(usize),
}

/// What a drag is doing.
#[derive(Debug, Clone, PartialEq)]
enum Drag {
    Pan,
    /// Moving a card, and the cards inside it if it is a group.
    Move {
        node: usize,
        carried: Vec<usize>,
    },
    Resize(usize),
    /// Drawing a new edge from a card's side to the pointer.
    Connect {
        from: usize,
        side: Side,
        to: Pos2,
    },
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Handle(usize, Side),
    Grip(usize),
    Node(usize),
    Edge(usize),
    Nothing,
}

/// The state of a canvas tab.
#[derive(Debug)]
pub struct CanvasView {
    canvas: Result<Canvas, String>,
    /// The file's text as last read or written.
    source: String,
    camera: Camera,
    fitted: bool,
    selected: Option<Selection>,
    drag: Option<Drag>,
    /// The text card being edited, and whether its editor still needs the focus.
    editing: Option<(usize, bool)>,
    /// Start of the file cards' notes, by vault path.
    previews: HashMap<String, Option<String>>,
    generation: Option<u64>,
    /// The canvas changed and should be written.
    changed: bool,
    /// Where the canvas was drawn last frame.
    view_rect: Rect,
}

/// A card's or edge's color, or `fallback` without one.
fn tint(value: Option<&str>, fallback: Color32) -> Color32 {
    value.and_then(color).unwrap_or(fallback)
}

impl CanvasView {
    /// A view of the canvas file holding `source`.
    pub fn new(source: String) -> Self {
        Self {
            canvas: Canvas::parse(&source).map_err(|error| error.to_string()),
            source,
            camera: Camera::default(),
            fitted: false,
            selected: None,
            drag: None,
            editing: None,
            previews: HashMap::new(),
            generation: None,
            changed: false,
            view_rect: Rect::NOTHING,
        }
    }

    /// The canvas, if the file is valid.
    pub fn canvas(&self) -> Option<&Canvas> {
        self.canvas.as_ref().ok()
    }

    /// Where card `index` was drawn on screen last frame.
    pub fn screen_rect(&self, index: usize) -> Option<Rect> {
        let node = self.canvas().and_then(|canvas| canvas.nodes.get(index))?;
        Some(self.to_screen(node.rect))
    }

    fn to_screen(&self, rect: Rect) -> Rect {
        Rect::from_min_max(
            self.camera.to_screen(self.view_rect, rect.min.to_vec2()),
            self.camera.to_screen(self.view_rect, rect.max.to_vec2()),
        )
    }

    fn to_canvas(&self, screen: Pos2) -> Pos2 {
        self.camera.to_graph(self.view_rect, screen).to_pos2()
    }

    /// Re-read the file when the vault changed, unless a drag or an edit is under way.
    fn refresh(&mut self, vault: &Vault, path: &VaultPath, generation: u64) {
        if self.generation == Some(generation) {
            return;
        }
        self.generation = Some(generation);
        self.previews.clear();
        if self.drag.is_some() || self.editing.is_some() {
            return;
        }
        if let Ok(source) = vault.read_text(path)
            && source != self.source
        {
            self.canvas = Canvas::parse(&source).map_err(|error| error.to_string());
            self.source = source;
            self.selected = None;
        }
    }

    /// What is at screen position `screen`.
    fn hit(&self, screen: Pos2) -> Hit {
        let Some(canvas) = self.canvas() else {
            return Hit::Nothing;
        };
        if let Some(Selection::Node(index)) = self.selected
            && let Some(node) = canvas.nodes.get(index)
        {
            let rect = self.to_screen(node.rect);
            let handle = Side::ALL
                .into_iter()
                .find(|side| side.anchor(rect).distance(screen) <= HANDLE_RADIUS + 2.0);
            if let Some(side) = handle {
                return Hit::Handle(index, side);
            }
            if Rect::from_min_max(rect.max - Vec2::splat(GRIP), rect.max).contains(screen) {
                return Hit::Grip(index);
            }
        }
        let point = self.to_canvas(screen);
        if let Some(index) = canvas.node_at(point) {
            return Hit::Node(index);
        }
        canvas
            .edge_at(point, HANDLE_RADIUS / self.camera.zoom)
            .map_or(Hit::Nothing, Hit::Edge)
    }

    /// Draw the tab and handle the pointer and keys.
    ///
    /// # Arguments
    ///
    /// * `ui` - Where to draw
    /// * `vault` - For file cards' previews and for changes to the file
    /// * `root` - The vault folder, for file cards' images
    /// * `path` - The `.canvas` file
    /// * `generation` - The vault's change counter; the file is re-read when it moves
    ///
    /// # Returns
    ///
    /// What the user asked for, if anything
    pub fn show(
        &mut self,
        ui: &mut Ui,
        vault: &Vault,
        root: &Path,
        path: &VaultPath,
        generation: u64,
    ) -> Option<CanvasAction> {
        self.refresh(vault, path, generation);
        if let Err(error) = &self.canvas {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return None;
        }
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Canvas, true, "Canvas"));
        self.view_rect = rect;
        if !self.fitted {
            let corners = self.canvas().map(Canvas::corners).unwrap_or_default();
            self.camera.fit(rect, &corners);
            self.camera.zoom = self.camera.zoom.min(MAX_FIT_ZOOM);
            self.fitted = true;
        }
        let action = self.interact(ui, &response);
        self.load_previews(vault);
        self.paint(ui, root);
        self.edit_text(ui, response.id);
        if let Some(action) = action {
            return Some(action);
        }
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        let json = self.canvas().map(Canvas::to_json)?;
        self.source = json.clone();
        Some(CanvasAction::Save(json))
    }

    /// The canvas, to change (only called once it parsed).
    fn canvas_mut(&mut self) -> Option<&mut Canvas> {
        self.canvas.as_mut().ok()
    }

    /// Pointer, scroll and key handling.
    fn interact(&mut self, ui: &Ui, response: &egui::Response) -> Option<CanvasAction> {
        let zoom = self.camera.zoom;
        if response.drag_started()
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        {
            self.drag = Some(match self.hit(origin) {
                Hit::Handle(from, side) => Drag::Connect {
                    from,
                    side,
                    to: self.to_canvas(origin),
                },
                Hit::Grip(node) => Drag::Resize(node),
                Hit::Node(node) => {
                    self.selected = Some(Selection::Node(node));
                    let carried = self
                        .canvas()
                        .map(|canvas| canvas.inside(node))
                        .unwrap_or_default();
                    Drag::Move { node, carried }
                }
                Hit::Edge(_) | Hit::Nothing => Drag::Pan,
            });
        }
        if response.dragged() {
            let delta = response.drag_delta() / zoom;
            let pointer = response
                .interact_pointer_pos()
                .map(|pointer| self.to_canvas(pointer));
            let mut drag = self.drag.take();
            match (&mut drag, self.canvas.as_mut()) {
                (Some(Drag::Pan), _) => self.camera.center -= delta,
                (Some(Drag::Move { node, carried }), Ok(canvas)) => {
                    for index in std::iter::once(&*node).chain(carried.iter()) {
                        if let Some(card) = canvas.nodes.get_mut(*index) {
                            card.rect = card.rect.translate(delta);
                        }
                    }
                }
                (Some(Drag::Resize(node)), Ok(canvas)) => {
                    if let Some(card) = canvas.nodes.get_mut(*node) {
                        let size = (card.rect.size() + delta).max(Vec2::splat(MIN_SIZE));
                        card.rect = Rect::from_min_size(card.rect.min, size);
                    }
                }
                (Some(Drag::Connect { to, .. }), _) => {
                    if let Some(pointer) = pointer {
                        *to = pointer;
                    }
                }
                _ => {}
            }
            self.drag = drag;
        }
        if response.drag_stopped() {
            self.finish_drag();
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if scroll != 0.0
                && let Some(pointer) = response.hover_pos()
            {
                self.camera
                    .zoom_at(self.view_rect, pointer, (scroll * 0.0015).exp());
            }
        }
        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            self.selected = match self.hit(pointer) {
                Hit::Handle(node, _) | Hit::Grip(node) | Hit::Node(node) => {
                    Some(Selection::Node(node))
                }
                Hit::Edge(edge) => Some(Selection::Edge(edge)),
                Hit::Nothing => None,
            };
        }
        if response.double_clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            return self.double_click(ui, pointer);
        }
        // Clicking the canvas gives it the focus; any other focused widget is typing.
        let typing = ui.memory(|memory| memory.focused().is_some_and(|id| id != response.id));
        if !typing
            && self.editing.is_none()
            && ui.input(|input| input.key_pressed(Key::Delete) || input.key_pressed(Key::Backspace))
        {
            self.delete_selected();
        }
        None
    }

    /// End a drag: snap moved or resized cards to whole units, or add the new edge.
    fn finish_drag(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let Some(canvas) = self.canvas.as_mut().ok() else {
            return;
        };
        match drag {
            Drag::Pan => {}
            Drag::Move { node, carried } => {
                for index in std::iter::once(node).chain(carried) {
                    if let Some(card) = canvas.nodes.get_mut(index) {
                        card.rect = Rect::from_min_size(card.rect.min.round(), card.rect.size());
                    }
                }
                self.changed = true;
            }
            Drag::Resize(node) => {
                if let Some(card) = canvas.nodes.get_mut(node) {
                    card.rect = Rect::from_min_size(card.rect.min, card.rect.size().round());
                }
                self.changed = true;
            }
            Drag::Connect { from, side, to } => {
                if let Some(target) = canvas.node_at(to).filter(|&target| target != from)
                    && let Some(start) = canvas.nodes.get(from)
                {
                    let arrival = Side::facing(canvas.nodes[target].rect, side.anchor(start.rect));
                    self.changed |= canvas.connect(from, side, target, arrival);
                }
            }
        }
    }

    fn double_click(&mut self, ui: &Ui, pointer: Pos2) -> Option<CanvasAction> {
        match self.hit(pointer) {
            Hit::Node(index) | Hit::Grip(index) | Hit::Handle(index, _) => {
                // A copy: the match below changes `self`. Double-clicks are rare.
                let kind = self.canvas()?.nodes.get(index)?.kind.clone();
                match &kind {
                    NodeKind::Text { .. } => self.editing = Some((index, true)),
                    NodeKind::File { file, .. } => {
                        let how = if ui.input(|input| input.modifiers.command) {
                            OpenIn::NewTab
                        } else {
                            OpenIn::Current
                        };
                        return VaultPath::new(file)
                            .ok()
                            .map(|path| CanvasAction::Open(path, how));
                    }
                    NodeKind::Link { url } => return Some(CanvasAction::OpenUrl(url.clone())),
                    NodeKind::Group { .. } | NodeKind::Other(_) => {}
                }
            }
            Hit::Edge(_) | Hit::Nothing => {
                let at = (self.to_canvas(pointer) - NEW_CARD / 2.0).round();
                let index = self.canvas_mut()?.add_text(at, "");
                self.selected = Some(Selection::Node(index));
                self.editing = Some((index, true));
                self.changed = true;
            }
        }
        None
    }

    fn delete_selected(&mut self) {
        let Some(selected) = self.selected.take() else {
            return;
        };
        let Some(canvas) = self.canvas_mut() else {
            return;
        };
        match selected {
            Selection::Node(index) => canvas.remove_node(index),
            Selection::Edge(index) if index < canvas.edges.len() => {
                canvas.edges.remove(index);
            }
            Selection::Edge(_) => return,
        }
        self.changed = true;
    }

    /// Read the start of each file card's note that is not cached yet.
    fn load_previews(&mut self, vault: &Vault) {
        let Some(canvas) = self.canvas.as_ref().ok() else {
            return;
        };
        for node in &canvas.nodes {
            if let NodeKind::File { file, .. } = &node.kind
                && FileKind::of(file) == FileKind::Note
                && !self.previews.contains_key(file)
            {
                let text = VaultPath::new(file)
                    .ok()
                    .and_then(|path| vault.read_text(&path).ok())
                    .map(|text| text.chars().take(PREVIEW_CHARS).collect());
                self.previews.insert(file.clone(), text);
            }
        }
    }

    /// Draw groups, then edges, then cards, then the handles and the edge being drawn.
    fn paint(&self, ui: &Ui, root: &Path) {
        let Some(canvas) = self.canvas() else {
            return;
        };
        let visuals = ui.visuals();
        let painter = ui.painter_at(self.view_rect);
        painter.rect_filled(self.view_rect, 0.0, visuals.extreme_bg_color);
        let zoom = self.camera.zoom;
        let line = visuals.widgets.noninteractive.fg_stroke.color;
        let accent = visuals.selection.stroke.color;
        let text_size = TEXT_SIZE * zoom;
        let groups = canvas
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.is_group());
        let cards = canvas
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| !node.is_group());
        for (index, node) in groups.chain(cards) {
            let rect = self.to_screen(node.rect);
            if !rect.intersects(self.view_rect) {
                continue;
            }
            let selected = self.selected == Some(Selection::Node(index));
            let border = tint(node.color.as_deref(), line);
            let fill = if node.is_group() {
                border.gamma_multiply(0.08)
            } else {
                visuals.panel_fill
            };
            let radius = CornerRadius::from(6.0 * zoom);
            painter.rect_filled(rect, radius, fill);
            if node.color.is_some() && !node.is_group() {
                painter.rect_filled(rect, radius, border.gamma_multiply(0.12));
            }
            let stroke = if selected {
                Stroke::new(2.0, accent)
            } else {
                Stroke::new(1.0, border)
            };
            painter.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
            let editing = self.editing.is_some_and(|(edited, _)| edited == index);
            if text_size >= MIN_TEXT_PIXELS && !editing {
                self.paint_content(ui, &painter, node, rect, root);
            }
        }
        let ids = canvas.ids();
        for (index, edge) in canvas.edges.iter().enumerate() {
            let Some(curve) = canvas.edge_curve(edge, &ids) else {
                continue;
            };
            let points = curve.map(|point| self.camera.to_screen(self.view_rect, point.to_vec2()));
            let selected = self.selected == Some(Selection::Edge(index));
            let color = if selected {
                accent
            } else {
                tint(edge.color.as_deref(), line)
            };
            let width = if selected { 3.0 } else { 1.5 };
            painter.add(CubicBezierShape::from_points_stroke(
                points,
                false,
                Color32::TRANSPARENT,
                Stroke::new(width, color),
            ));
            let arrow = (10.0 * zoom).clamp(4.0, 14.0);
            if edge.to_arrow {
                painter.add(arrowhead(points[3], points[3] - points[2], arrow, color));
            }
            if edge.from_arrow {
                painter.add(arrowhead(points[0], points[0] - points[1], arrow, color));
            }
            if let Some(label) = edge
                .label
                .as_deref()
                .filter(|_| text_size >= MIN_TEXT_PIXELS)
            {
                let galley = painter.layout_no_wrap(
                    label.to_owned(),
                    FontId::proportional(text_size),
                    color,
                );
                let middle = bezier(&points, 0.5);
                let label_rect = Rect::from_center_size(middle, galley.size()).expand(3.0);
                painter.rect_filled(label_rect, 3.0, visuals.extreme_bg_color);
                painter.galley(label_rect.min + Vec2::splat(3.0), galley, color);
            }
        }
        if let Some(Selection::Node(index)) = self.selected
            && let Some(node) = canvas.nodes.get(index)
        {
            let rect = self.to_screen(node.rect);
            for side in Side::ALL {
                painter.circle(
                    side.anchor(rect),
                    HANDLE_RADIUS,
                    visuals.panel_fill,
                    Stroke::new(1.5, accent),
                );
            }
            let corner = rect.max;
            painter.add(Shape::convex_polygon(
                vec![
                    corner,
                    corner - Vec2::new(GRIP, 0.0),
                    corner - Vec2::new(0.0, GRIP),
                ],
                accent.gamma_multiply(0.6),
                Stroke::NONE,
            ));
        }
        if let Some(Drag::Connect { from, side, to }) = &self.drag
            && let Some(node) = canvas.nodes.get(*from)
        {
            let start = side.anchor(self.to_screen(node.rect));
            let end = self.camera.to_screen(self.view_rect, to.to_vec2());
            painter.line_segment([start, end], Stroke::new(1.5, accent));
        }
    }

    /// Draw what a card holds inside `rect` (its screen rectangle).
    fn paint_content(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        node: &crate::canvas::Node,
        rect: Rect,
        root: &Path,
    ) {
        let zoom = self.camera.zoom;
        let visuals = ui.visuals();
        let font = FontId::proportional(TEXT_SIZE * zoom);
        let padding = PADDING * zoom;
        let inner = rect.shrink(padding);
        let painter = painter.with_clip_rect(rect.intersect(self.view_rect));
        let write = |text: String, color: Color32, at: Pos2| {
            let galley = painter.layout(text, font.clone(), color, inner.width().max(1.0));
            let height = galley.size().y;
            painter.galley(at, galley, color);
            height
        };
        let text_color = visuals.text_color();
        match &node.kind {
            NodeKind::Text { text } => {
                write(text.clone(), text_color, inner.min);
            }
            NodeKind::File { file, subpath } => {
                let name = file.rsplit('/').next().unwrap_or(file);
                let title = format!("{name}{}", subpath.as_deref().unwrap_or(""));
                let below = write(title, visuals.strong_text_color(), inner.min);
                let body = Rect::from_min_max(inner.min + Vec2::new(0.0, below + 4.0), inner.max);
                match FileKind::of(file) {
                    FileKind::Image => {
                        let uri = file_uri(&root.join(file));
                        Image::new(uri).paint_at(ui, body);
                    }
                    FileKind::Note => match self.previews.get(file) {
                        Some(Some(preview)) => {
                            write(preview.clone(), visuals.weak_text_color(), body.min);
                        }
                        _ => {
                            write(
                                "File not found".to_owned(),
                                visuals.error_fg_color,
                                body.min,
                            );
                        }
                    },
                    FileKind::Pdf | FileKind::Audio | FileKind::Video | FileKind::Other => {}
                }
            }
            NodeKind::Link { url } => {
                write(url.clone(), visuals.hyperlink_color, inner.min);
            }
            NodeKind::Group { label } => {
                if let Some(label) = label {
                    let galley = painter.layout_no_wrap(
                        label.clone(),
                        FontId::proportional(16.0 * zoom),
                        text_color,
                    );
                    let at = rect.min - Vec2::new(0.0, galley.size().y + 4.0 * zoom);
                    // Group titles sit above the frame, outside its clip rectangle.
                    ui.painter_at(self.view_rect).galley(at, galley, text_color);
                }
            }
            NodeKind::Other(kind) => {
                write(kind.clone(), visuals.weak_text_color(), inner.min);
            }
        }
    }

    /// The in-place editor of the text card being edited; written when it loses focus.
    /// `canvas` (the canvas's widget id) names the editor for screen readers.
    fn edit_text(&mut self, ui: &mut Ui, canvas: egui::Id) {
        let Some((index, needs_focus)) = self.editing else {
            return;
        };
        let zoom = self.camera.zoom;
        let Some(rect) = self.screen_rect(index) else {
            self.editing = None;
            return;
        };
        let Some(NodeKind::Text { text }) = self
            .canvas
            .as_mut()
            .ok()
            .and_then(|canvas| canvas.nodes.get_mut(index))
            .map(|node| &mut node.kind)
        else {
            self.editing = None;
            return;
        };
        let editor = TextEdit::multiline(text)
            .frame(egui::Frame::NONE)
            .font(FontId::proportional(TEXT_SIZE * zoom))
            .desired_width(rect.width() - 2.0 * PADDING * zoom);
        let response = ui
            .put(rect.shrink(PADDING * zoom), editor)
            .labelled_by(canvas);
        if needs_focus {
            response.request_focus();
            self.editing = Some((index, false));
        } else if response.lost_focus() || !response.has_focus() {
            self.editing = None;
            self.changed = true;
        }
    }
}

/// A filled triangle pointing along `direction` with its tip at `tip`.
fn arrowhead(tip: Pos2, direction: Vec2, size: f32, color: Color32) -> Shape {
    let forward = direction.normalized();
    let forward = if forward.is_finite() {
        forward
    } else {
        Vec2::X
    };
    let back = tip - forward * size;
    let across = forward.rot90() * (size * 0.5);
    Shape::convex_polygon(vec![tip, back + across, back - across], color, Stroke::NONE)
}

impl Workspace {
    /// Create `Untitled.canvas` (numbered if taken) and open it.
    pub(super) fn create_canvas(&mut self, ctx: &egui::Context) {
        let created = unique_path(&self.vault, "", "Untitled", "canvas").and_then(|path| {
            self.vault
                .create_file(&path, Canvas::default().to_json().as_bytes())?;
            Ok(path)
        });
        match created {
            Ok(path) => {
                self.invalidate(true);
                self.open_file(ctx, &path, OpenIn::Current);
            }
            Err(error) => self.error = Some(format!("Cannot create a canvas: {error:#}")),
        }
    }

    /// Write a canvas file.
    pub(super) fn save_canvas(&mut self, path: &VaultPath, json: &str) {
        match write_vault_file(&self.vault, path, json.as_bytes()) {
            Ok(()) => self.invalidate(false),
            Err(error) => self.error = Some(format!("Cannot save {path}: {error:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    #[test]
    fn arrowheads_point_along_the_edge() {
        let Shape::Path(path) = arrowhead(pos2(10.0, 0.0), Vec2::X, 4.0, Color32::RED) else {
            panic!("an arrowhead is a path");
        };
        assert_eq!(path.points[0], pos2(10.0, 0.0));
        assert_eq!(path.points[1], pos2(6.0, -2.0));
        assert_eq!(path.points[2], pos2(6.0, 2.0));
        assert!(matches!(
            arrowhead(Pos2::ZERO, Vec2::ZERO, 4.0, Color32::RED),
            Shape::Path(_)
        ));
    }

    #[test]
    fn invalid_canvas_files_keep_their_error() {
        assert!(CanvasView::new("[]".to_owned()).canvas().is_none());
        assert!(CanvasView::new(String::new()).canvas().is_some());
    }
}
