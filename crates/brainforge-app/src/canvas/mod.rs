//! Canvas files (`.canvas`, [JSON Canvas 1.0](https://jsoncanvas.org)): cards of text,
//! files, links and groups on an infinite plane, joined by edges.
//!
//! Fields this module does not know are kept and written back unchanged, so a canvas
//! made in another app keeps everything it stored.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::time::Instant;

use egui::{Color32, Pos2, Rect, Vec2, pos2, vec2};
use serde_json::{Map, Value};
use thiserror::Error;

/// Smallest width and height of a card.
pub const MIN_SIZE: f32 = 40.0;
/// Size of a new text card.
pub const NEW_CARD: Vec2 = vec2(250.0, 60.0);

/// A canvas file that cannot be read.
#[derive(Debug, Error)]
pub enum CanvasError {
    /// The file is not JSON.
    #[error("invalid canvas: {0}")]
    Json(#[from] serde_json::Error),
    /// The JSON is not a canvas.
    #[error("invalid canvas: {0}")]
    Shape(String),
}

/// What a card shows.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    /// Markdown text.
    Text {
        /// The text.
        text: String,
    },
    /// A file of the vault.
    File {
        /// Vault path of the file.
        file: String,
        /// A heading or block of the file (`#Heading`), if any.
        subpath: Option<String>,
    },
    /// A web page.
    Link {
        /// The address.
        url: String,
    },
    /// A frame around other cards.
    Group {
        /// The group's title.
        label: Option<String>,
    },
    /// A card type this app does not know; drawn as an empty card.
    Other(String),
}

impl NodeKind {
    /// The JSON `type` of this kind.
    fn type_name(&self) -> &str {
        match self {
            Self::Text { .. } => "text",
            Self::File { .. } => "file",
            Self::Link { .. } => "link",
            Self::Group { .. } => "group",
            Self::Other(name) => name,
        }
    }
}

/// A card on the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Unique id, referred to by edges.
    pub id: String,
    /// Left, top, width and height, in canvas units.
    pub rect: Rect,
    /// A preset (`"1"` to `"6"`) or `#rrggbb`.
    pub color: Option<String>,
    /// What the card shows.
    pub kind: NodeKind,
    /// Fields kept as they were read.
    extra: Map<String, Value>,
}

/// A side of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The top edge.
    Top,
    /// The right edge.
    Right,
    /// The bottom edge.
    Bottom,
    /// The left edge.
    Left,
}

impl Side {
    /// Every side, clockwise from the top.
    pub const ALL: [Self; 4] = [Self::Top, Self::Right, Self::Bottom, Self::Left];

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "top" => Self::Top,
            "right" => Self::Right,
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Right => "right",
            Self::Bottom => "bottom",
            Self::Left => "left",
        }
    }

    /// The middle of this side of `rect`.
    pub fn anchor(self, rect: Rect) -> Pos2 {
        match self {
            Self::Top => rect.center_top(),
            Self::Right => rect.right_center(),
            Self::Bottom => rect.center_bottom(),
            Self::Left => rect.left_center(),
        }
    }

    /// The outward direction of this side.
    pub fn normal(self) -> Vec2 {
        match self {
            Self::Top => vec2(0.0, -1.0),
            Self::Right => vec2(1.0, 0.0),
            Self::Bottom => vec2(0.0, 1.0),
            Self::Left => vec2(-1.0, 0.0),
        }
    }

    /// The side of `rect` facing `point`.
    pub fn facing(rect: Rect, point: Pos2) -> Self {
        let offset = point - rect.center();
        // Scale by the rect's shape so a wide card picks its sides fairly.
        let scaled = vec2(
            offset.x / rect.width().max(1.0),
            offset.y / rect.height().max(1.0),
        );
        match (
            scaled.x.abs() > scaled.y.abs(),
            scaled.x > 0.0,
            scaled.y > 0.0,
        ) {
            (true, true, _) => Self::Right,
            (true, false, _) => Self::Left,
            (false, _, true) => Self::Bottom,
            (false, _, false) => Self::Top,
        }
    }
}

/// A line between two cards.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    /// Unique id.
    pub id: String,
    /// Id of the card the edge starts at.
    pub from_node: String,
    /// Side it leaves from (`None`: the side facing the other card).
    pub from_side: Option<Side>,
    /// Id of the card the edge ends at.
    pub to_node: String,
    /// Side it arrives at (`None`: the side facing the other card).
    pub to_side: Option<Side>,
    /// Arrowhead at the start (default: none).
    pub from_arrow: bool,
    /// Arrowhead at the end (default: one).
    pub to_arrow: bool,
    /// A preset (`"1"` to `"6"`) or `#rrggbb`.
    pub color: Option<String>,
    /// Text shown on the edge.
    pub label: Option<String>,
    extra: Map<String, Value>,
}

/// A whole canvas file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Canvas {
    /// Cards, from bottom to top.
    pub nodes: Vec<Node>,
    /// Edges.
    pub edges: Vec<Edge>,
    extra: Map<String, Value>,
}

/// Take a text field out of a JSON object.
fn take_text(object: &mut Map<String, Value>, key: &str) -> Option<String> {
    match object.remove(key)? {
        Value::String(text) => Some(text),
        other => {
            // Not text: leave it for writing back as it was.
            object.insert(key.to_owned(), other);
            None
        }
    }
}

/// Take a number field out of a JSON object (0 when missing).
fn take_number(object: &mut Map<String, Value>, key: &str) -> f32 {
    // `as f32`: canvas coordinates are far inside f32's exact integer range.
    object
        .remove(key)
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0) as f32
}

/// A coordinate as JSON: whole numbers without a fraction, as other apps write them.
fn number(value: f32) -> Value {
    let rounded = value.round();
    if (value - rounded).abs() < f32::EPSILON {
        // `as i64`: the value is whole and in range (see `take_number`).
        Value::from(rounded as i64)
    } else {
        Value::from(f64::from(value))
    }
}

fn put(object: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        object.insert(key.to_owned(), Value::from(value));
    }
}

impl Node {
    fn from_json(mut object: Map<String, Value>) -> Result<Self, CanvasError> {
        let id = take_text(&mut object, "id")
            .ok_or_else(|| CanvasError::Shape("a node has no id".to_owned()))?;
        let rect = Rect::from_min_size(
            pos2(take_number(&mut object, "x"), take_number(&mut object, "y")),
            vec2(
                take_number(&mut object, "width"),
                take_number(&mut object, "height"),
            ),
        );
        let color = take_text(&mut object, "color");
        let kind = match take_text(&mut object, "type").as_deref() {
            Some("text") => NodeKind::Text {
                text: take_text(&mut object, "text").unwrap_or_default(),
            },
            Some("file") => NodeKind::File {
                file: take_text(&mut object, "file").unwrap_or_default(),
                subpath: take_text(&mut object, "subpath"),
            },
            Some("link") => NodeKind::Link {
                url: take_text(&mut object, "url").unwrap_or_default(),
            },
            Some("group") => NodeKind::Group {
                label: take_text(&mut object, "label"),
            },
            Some(other) => NodeKind::Other(other.to_owned()),
            None => return Err(CanvasError::Shape(format!("node {id} has no type"))),
        };
        Ok(Self {
            id,
            rect,
            color,
            kind,
            extra: object,
        })
    }

    fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("id".to_owned(), Value::from(self.id.as_str()));
        object.insert("type".to_owned(), Value::from(self.kind.type_name()));
        match &self.kind {
            NodeKind::Text { text } => put(&mut object, "text", Some(text)),
            NodeKind::File { file, subpath } => {
                put(&mut object, "file", Some(file));
                put(&mut object, "subpath", subpath.as_deref());
            }
            NodeKind::Link { url } => put(&mut object, "url", Some(url)),
            NodeKind::Group { label } => put(&mut object, "label", label.as_deref()),
            NodeKind::Other(_) => {}
        }
        object.insert("x".to_owned(), number(self.rect.min.x));
        object.insert("y".to_owned(), number(self.rect.min.y));
        object.insert("width".to_owned(), number(self.rect.width()));
        object.insert("height".to_owned(), number(self.rect.height()));
        put(&mut object, "color", self.color.as_deref());
        object.extend(self.extra.clone());
        Value::Object(object)
    }

    /// True for group cards.
    pub fn is_group(&self) -> bool {
        matches!(self.kind, NodeKind::Group { .. })
    }
}

impl Edge {
    fn from_json(mut object: Map<String, Value>) -> Result<Self, CanvasError> {
        let missing = |field: &str| CanvasError::Shape(format!("an edge has no {field}"));
        let id = take_text(&mut object, "id").ok_or_else(|| missing("id"))?;
        let from_node = take_text(&mut object, "fromNode").ok_or_else(|| missing("fromNode"))?;
        let to_node = take_text(&mut object, "toNode").ok_or_else(|| missing("toNode"))?;
        let mut side = |key: &str| {
            let text = take_text(&mut object, key)?;
            let side = Side::parse(&text);
            if side.is_none() {
                object.insert(key.to_owned(), Value::from(text));
            }
            side
        };
        let (from_side, to_side) = (side("fromSide"), side("toSide"));
        let from_arrow = take_text(&mut object, "fromEnd").is_some_and(|end| end == "arrow");
        let to_arrow = take_text(&mut object, "toEnd").is_none_or(|end| end == "arrow");
        Ok(Self {
            id,
            from_node,
            from_side,
            to_node,
            to_side,
            from_arrow,
            to_arrow,
            color: take_text(&mut object, "color"),
            label: take_text(&mut object, "label"),
            extra: object,
        })
    }

    fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("id".to_owned(), Value::from(self.id.as_str()));
        object.insert("fromNode".to_owned(), Value::from(self.from_node.as_str()));
        put(&mut object, "fromSide", self.from_side.map(Side::name));
        // Only ends that differ from the defaults are written.
        put(&mut object, "fromEnd", self.from_arrow.then_some("arrow"));
        object.insert("toNode".to_owned(), Value::from(self.to_node.as_str()));
        put(&mut object, "toSide", self.to_side.map(Side::name));
        put(&mut object, "toEnd", (!self.to_arrow).then_some("none"));
        put(&mut object, "color", self.color.as_deref());
        put(&mut object, "label", self.label.as_deref());
        object.extend(self.extra.clone());
        Value::Object(object)
    }
}

/// The objects of the array `key` of a canvas.
fn objects(
    object: &mut Map<String, Value>,
    key: &str,
) -> Result<Vec<Map<String, Value>>, CanvasError> {
    match object.remove(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                Value::Object(object) => Ok(object),
                _ => Err(CanvasError::Shape(format!("{key} holds a non-object"))),
            })
            .collect(),
        Some(_) => Err(CanvasError::Shape(format!("{key} is not a list"))),
    }
}

/// A random 16-digit hex id, the form Obsidian uses.
fn new_id() -> String {
    // `RandomState` is seeded randomly per instance; hashing the instant gives a fresh
    // number without a random number crate.
    format!("{:016x}", RandomState::new().hash_one(Instant::now()))
}

impl Canvas {
    /// Read a canvas file. An empty file is an empty canvas.
    ///
    /// # Arguments
    ///
    /// * `text` - The file's JSON
    ///
    /// # Errors
    ///
    /// Returns [`CanvasError::Json`] for text that is not JSON, and
    /// [`CanvasError::Shape`] for JSON that is not a canvas.
    ///
    /// # Examples
    ///
    /// ```
    /// use brainforge_app::canvas::Canvas;
    ///
    /// let canvas = Canvas::parse(
    ///     r#"{"nodes":[{"id":"a","type":"text","text":"Hi","x":0,"y":0,"width":200,"height":60}]}"#,
    /// )?;
    /// assert_eq!(canvas.nodes.len(), 1);
    /// # Ok::<(), brainforge_app::canvas::CanvasError>(())
    /// ```
    pub fn parse(text: &str) -> Result<Self, CanvasError> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let Value::Object(mut object) = serde_json::from_str(text)? else {
            return Err(CanvasError::Shape("not a JSON object".to_owned()));
        };
        let nodes = objects(&mut object, "nodes")?
            .into_iter()
            .map(Node::from_json)
            .collect::<Result<_, _>>()?;
        let edges = objects(&mut object, "edges")?
            .into_iter()
            .map(Edge::from_json)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            nodes,
            edges,
            extra: object,
        })
    }

    /// The canvas as JSON, indented with tabs like Obsidian writes it.
    pub fn to_json(&self) -> String {
        let mut object = Map::new();
        object.insert(
            "nodes".to_owned(),
            Value::Array(self.nodes.iter().map(Node::to_json).collect()),
        );
        object.insert(
            "edges".to_owned(),
            Value::Array(self.edges.iter().map(Edge::to_json).collect()),
        );
        object.extend(self.extra.clone());
        let mut out = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b"\t");
        let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
        // Writing a `Value` to memory cannot fail, and its output is always UTF-8.
        serde::Serialize::serialize(&Value::Object(object), &mut serializer)
            .expect("a JSON value always serializes");
        String::from_utf8(out).expect("serde_json writes UTF-8")
    }

    /// Card indices by id, built once to look up the ends of many edges.
    pub fn ids(&self) -> NodeIds<'_> {
        NodeIds(
            self.nodes
                .iter()
                .enumerate()
                .map(|(index, node)| (node.id.as_str(), index))
                .collect(),
        )
    }

    /// The topmost card at `point`: cards above groups, later cards above earlier.
    pub fn node_at(&self, point: Pos2) -> Option<usize> {
        let hit = |groups: bool| {
            self.nodes
                .iter()
                .rposition(|node| node.is_group() == groups && node.rect.contains(point))
        };
        hit(false).or_else(|| hit(true))
    }

    /// The cards inside group `group` (wholly within its frame), which move with it.
    pub fn inside(&self, group: usize) -> Vec<usize> {
        let Some(frame) = self.nodes.get(group).filter(|node| node.is_group()) else {
            return Vec::new();
        };
        let frame = frame.rect;
        self.nodes
            .iter()
            .enumerate()
            .filter(|&(index, node)| index != group && frame.contains_rect(node.rect))
            .map(|(index, _)| index)
            .collect()
    }

    /// Add a text card with its top-left corner at `at`.
    ///
    /// # Returns
    ///
    /// The new card's index
    pub fn add_text(&mut self, at: Pos2, text: &str) -> usize {
        self.nodes.push(Node {
            id: new_id(),
            rect: Rect::from_min_size(at, NEW_CARD),
            color: None,
            kind: NodeKind::Text {
                text: text.to_owned(),
            },
            extra: Map::new(),
        });
        self.nodes.len() - 1
    }

    /// Join card `from` to card `to` with an arrow, unless they are already joined.
    ///
    /// # Returns
    ///
    /// True if an edge was added
    pub fn connect(&mut self, from: usize, from_side: Side, to: usize, to_side: Side) -> bool {
        let (Some(start), Some(end)) = (self.nodes.get(from), self.nodes.get(to)) else {
            return false;
        };
        let joined = self.edges.iter().any(|edge| {
            edge.from_node == start.id && edge.to_node == end.id
                || edge.from_node == end.id && edge.to_node == start.id
        });
        if from == to || joined {
            return false;
        }
        self.edges.push(Edge {
            id: new_id(),
            from_node: start.id.clone(),
            from_side: Some(from_side),
            to_node: end.id.clone(),
            to_side: Some(to_side),
            from_arrow: false,
            to_arrow: true,
            color: None,
            label: None,
            extra: Map::new(),
        });
        true
    }

    /// Delete card `index` and the edges that touch it.
    pub fn remove_node(&mut self, index: usize) {
        if index >= self.nodes.len() {
            return;
        }
        let node = self.nodes.remove(index);
        self.edges
            .retain(|edge| edge.from_node != node.id && edge.to_node != node.id);
    }

    /// Where edge `edge` runs: start, end, and the sides it leaves and arrives at.
    ///
    /// # Arguments
    ///
    /// * `edge` - One of this canvas's edges
    /// * `ids` - This canvas's [`Canvas::ids`]
    ///
    /// # Returns
    ///
    /// `None` if a card it joins does not exist
    pub fn edge_ends(
        &self,
        edge: &Edge,
        ids: &NodeIds<'_>,
    ) -> Option<((Pos2, Side), (Pos2, Side))> {
        let from = self.nodes.get(*ids.0.get(edge.from_node.as_str())?)?.rect;
        let to = self.nodes.get(*ids.0.get(edge.to_node.as_str())?)?.rect;
        let from_side = edge
            .from_side
            .unwrap_or_else(|| Side::facing(from, to.center()));
        let to_side = edge
            .to_side
            .unwrap_or_else(|| Side::facing(to, from.center()));
        Some((
            (from_side.anchor(from), from_side),
            (to_side.anchor(to), to_side),
        ))
    }

    /// The four control points of edge `edge`'s curve (a cubic Bezier); `ids` is this
    /// canvas's [`Canvas::ids`].
    pub fn edge_curve(&self, edge: &Edge, ids: &NodeIds<'_>) -> Option<[Pos2; 4]> {
        let ((start, start_side), (end, end_side)) = self.edge_ends(edge, ids)?;
        // The curve leaves each card straight out, further for distant cards.
        let reach = (start.distance(end) * 0.4).clamp(30.0, 200.0);
        Some([
            start,
            start + start_side.normal() * reach,
            end + end_side.normal() * reach,
            end,
        ])
    }

    /// The edge nearest `point` within `tolerance` canvas units.
    pub fn edge_at(&self, point: Pos2, tolerance: f32) -> Option<usize> {
        let ids = self.ids();
        self.edges
            .iter()
            .enumerate()
            .filter_map(|(index, edge)| {
                let curve = self.edge_curve(edge, &ids)?;
                // A Bezier curve stays inside the box of its control points, so most
                // edges are ruled out without sampling.
                let bounds = Rect::from_points(&curve).expand(tolerance);
                if !bounds.contains(point) {
                    return None;
                }
                let distance = (0..=CURVE_SAMPLES)
                    .map(|step| bezier(&curve, step as f32 / CURVE_SAMPLES as f32))
                    .map(|sample| sample.distance(point))
                    .fold(f32::INFINITY, f32::min);
                (distance <= tolerance).then_some((index, distance))
            })
            .min_by(|left, right| left.1.total_cmp(&right.1))
            .map(|(index, _)| index)
    }

    /// The corners of every card, for fitting the view.
    pub fn corners(&self) -> Vec<Vec2> {
        self.nodes
            .iter()
            .flat_map(|node| [node.rect.min.to_vec2(), node.rect.max.to_vec2()])
            .collect()
    }
}

/// Card indices by card id (see [`Canvas::ids`]).
#[derive(Debug, Clone)]
pub struct NodeIds<'a>(HashMap<&'a str, usize>);

/// Points tested along a curve when looking for the edge under the pointer.
const CURVE_SAMPLES: usize = 24;

/// The point at `t` (0 to 1) along a cubic Bezier curve.
pub fn bezier(curve: &[Pos2; 4], t: f32) -> Pos2 {
    let u = 1.0 - t;
    let [a, b, c, d] = curve.map(Pos2::to_vec2);
    (a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t)).to_pos2()
}

/// The display color of a canvas color: presets `"1"` to `"6"` or `#rrggbb`.
pub fn color(value: &str) -> Option<Color32> {
    Some(match value {
        "1" => Color32::from_rgb(0xfb, 0x46, 0x4c),
        "2" => Color32::from_rgb(0xe9, 0x97, 0x3f),
        "3" => Color32::from_rgb(0xe0, 0xde, 0x71),
        "4" => Color32::from_rgb(0x44, 0xcf, 0x6e),
        "5" => Color32::from_rgb(0x53, 0xdf, 0xdd),
        "6" => Color32::from_rgb(0xa8, 0x82, 0xff),
        hex => Color32::from_hex(hex).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r##"{
        "nodes": [
            {"id": "g", "type": "group", "label": "Ideas", "x": -20, "y": -20,
             "width": 600, "height": 300, "background": "bg.png"},
            {"id": "t", "type": "text", "text": "Hello", "x": 0, "y": 0, "width": 200,
             "height": 60, "color": "2"},
            {"id": "f", "type": "file", "file": "Note.md", "subpath": "#Part", "x": 300,
             "y": 0, "width": 200, "height": 100.5},
            {"id": "l", "type": "link", "url": "https://a.b", "x": 900, "y": 0,
             "width": 200, "height": 60},
            {"id": "w", "type": "widget", "x": 0, "y": 900, "width": 50, "height": 50}
        ],
        "edges": [
            {"id": "e", "fromNode": "t", "toNode": "f", "toEnd": "none", "label": "see"},
            {"id": "e2", "fromNode": "f", "fromSide": "bottom", "toNode": "l",
             "toSide": "middle", "style": "dashed"}
        ],
        "metadata": {"version": "1.0"}
    }"##;

    #[test]
    fn canvases_round_trip_with_unknown_fields() {
        // Arrange
        let canvas = Canvas::parse(SAMPLE).expect("valid canvas");

        // Act
        let again = Canvas::parse(&canvas.to_json()).expect("written canvas parses");

        // Assert
        assert_eq!(again, canvas);
        assert_eq!(canvas.nodes.len(), 5);
        assert!(matches!(&canvas.nodes[4].kind, NodeKind::Other(name) if name == "widget"));
        assert!(!canvas.edges[0].to_arrow);
        assert_eq!(canvas.edges[1].from_side, Some(Side::Bottom));
        let json = canvas.to_json();
        for kept in [
            "\"background\": \"bg.png\"",
            "\"toSide\": \"middle\"",
            "\"version\"",
        ] {
            assert!(json.contains(kept), "{kept} kept in {json}");
        }
        assert!(json.contains("\"height\": 100.5") && json.contains("\"width\": 200,"));
    }

    #[test]
    fn invalid_canvases_are_errors() {
        assert!(matches!(Canvas::parse("{"), Err(CanvasError::Json(_))));
        assert!(matches!(Canvas::parse("[]"), Err(CanvasError::Shape(_))));
        assert!(matches!(
            Canvas::parse(r#"{"nodes": [{"type": "text"}]}"#),
            Err(CanvasError::Shape(_))
        ));
        assert_eq!(Canvas::parse("").expect("empty canvas"), Canvas::default());
    }

    #[test]
    fn hits_prefer_cards_over_groups_and_groups_carry_their_cards() {
        let canvas = Canvas::parse(SAMPLE).expect("valid canvas");

        assert_eq!(canvas.node_at(pos2(10.0, 10.0)), Some(1));
        assert_eq!(canvas.node_at(pos2(10.0, 200.0)), Some(0));
        assert_eq!(canvas.node_at(pos2(5000.0, 0.0)), None);
        assert_eq!(canvas.inside(0), [1, 2]);
        assert!(canvas.inside(1).is_empty());
    }

    #[test]
    fn edges_connect_facing_sides_and_can_be_found() {
        // Arrange
        let mut canvas = Canvas::parse(SAMPLE).expect("valid canvas");

        // Act
        let ends = canvas
            .edge_ends(&canvas.edges[0], &canvas.ids())
            .expect("both cards exist");
        let found = canvas.edge_at(pos2(250.0, 40.0), 5.0);
        let added = canvas.connect(1, Side::Bottom, 3, Side::Top);
        let repeated = canvas.connect(3, Side::Top, 1, Side::Bottom);
        canvas.remove_node(2);

        // Assert
        assert_eq!(ends.0, (pos2(200.0, 30.0), Side::Right));
        assert_eq!(ends.1, (pos2(300.0, 50.25), Side::Left));
        assert_eq!(found, Some(0));
        assert!(added && !repeated);
        assert_eq!(canvas.edges.len(), 1);
        assert_eq!(canvas.edges[0].to_node, "l");
    }

    #[test]
    fn colors_and_new_cards() {
        let mut canvas = Canvas::default();
        let index = canvas.add_text(pos2(5.0, 5.0), "new");

        assert_eq!(color("4"), Some(Color32::from_rgb(0x44, 0xcf, 0x6e)));
        assert_eq!(color("#102030"), Some(Color32::from_rgb(0x10, 0x20, 0x30)));
        assert_eq!(color("nope"), None);
        assert_eq!(canvas.nodes[index].rect.size(), NEW_CARD);
        assert_eq!(canvas.nodes[index].id.len(), 16);
        assert_eq!(bezier(&[pos2(0.0, 0.0); 4], 0.5), pos2(0.0, 0.0));
    }
}
