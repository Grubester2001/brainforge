//! Database views ("bases"): `.base` files that show the vault's files as a table,
//! filtered and sorted by their properties, in Obsidian's Bases format.
//!
//! ```yaml
//! filters:
//!   and:
//!     - file.hasTag("book")
//!     - 'status != "done"'
//! formulas:
//!   pages_left: pages - read
//! properties:
//!   note.author:
//!     displayName: Author
//! views:
//!   - type: table
//!     name: Reading list
//!     order: [file.name, author, formula.pages_left]
//!     sort:
//!       - property: author
//!         direction: ASC
//!     limit: 50
//! ```
//!
//! Only table views are drawn; other view types show as tables.

pub mod expr;

use std::cell::{Cell, OnceCell};
use std::cmp::Ordering;
use std::collections::HashMap;

use brainforge_core::{FileId, Vault, VaultPath};
use brainforge_markdown::{Frontmatter, NoteMetadata, PropertyValue};
use chrono::{DateTime, Local};
use rayon::prelude::*;
use thiserror::Error;

use self::expr::{Expr, ParseError, Scope, Value, evaluate, parse};

/// Deepest chain of formulas that use other formulas (stops cycles).
const MAX_FORMULA_DEPTH: u8 = 8;

/// The text of a new base: every note, newest first.
pub const NEW_BASE: &str = "views:\n  - type: table\n    name: Table\n    order:\n      \
                            - file.name\n      - file.mtime\n    sort:\n      \
                            - property: file.mtime\n        direction: DESC\n";

/// A `.base` file that cannot be used.
#[derive(Debug, Error)]
pub enum BaseError {
    /// The file is not valid YAML in the expected shape.
    #[error("invalid base: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
    /// A filter or formula does not parse.
    #[error("invalid expression {source_text:?}: {error}")]
    Expression {
        /// The expression as written.
        source_text: String,
        /// What is wrong with it.
        error: ParseError,
    },
}

/// A filter: an expression, or a group of filters.
#[derive(Debug, Clone, PartialEq)]
pub enum Filter {
    /// Every filter matches.
    All(Vec<Filter>),
    /// At least one filter matches.
    Any(Vec<Filter>),
    /// No filter matches.
    None(Vec<Filter>),
    /// The expression is truthy.
    Expr(Expr),
}

impl Filter {
    fn matches(&self, scope: &dyn Scope) -> bool {
        match self {
            Self::All(filters) => filters.iter().all(|filter| filter.matches(scope)),
            Self::Any(filters) => filters.iter().any(|filter| filter.matches(scope)),
            Self::None(filters) => !filters.iter().any(|filter| filter.matches(scope)),
            Self::Expr(expr) => evaluate(expr, scope).is_truthy(),
        }
    }
}

/// A property a column or sort refers to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PropertyId {
    /// `file.<name>`
    File(String),
    /// `note.<name>` or a bare name
    Note(String),
    /// `formula.<name>`
    Formula(String),
}

impl PropertyId {
    /// Read `file.name`, `note.author`, `author` or `formula.total`.
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        if let Some(name) = text.strip_prefix("file.") {
            Self::File(name.to_owned())
        } else if let Some(name) = text.strip_prefix("formula.") {
            Self::Formula(name.to_owned())
        } else {
            Self::Note(text.strip_prefix("note.").unwrap_or(text).to_owned())
        }
    }

    /// The name without its `file.`/`note.`/`formula.` part.
    pub fn name(&self) -> &str {
        match self {
            Self::File(name) | Self::Note(name) | Self::Formula(name) => name,
        }
    }

    /// The written form, e.g. `note.author`.
    fn key(&self) -> String {
        match self {
            Self::File(name) => format!("file.{name}"),
            Self::Note(name) => format!("note.{name}"),
            Self::Formula(name) => format!("formula.{name}"),
        }
    }

    fn value(&self, scope: &dyn Scope) -> Value {
        match self {
            Self::File(name) => scope.file(name),
            Self::Note(name) => scope.note(name),
            Self::Formula(name) => scope.formula(name),
        }
    }
}

/// One sort key of a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortKey {
    /// What to sort by.
    pub property: PropertyId,
    /// Largest first.
    pub descending: bool,
}

/// One view of a base.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// Name shown in the view switcher.
    pub name: String,
    /// The view's own filter, on top of the base's.
    pub filter: Option<Filter>,
    /// Columns, in order.
    pub columns: Vec<PropertyId>,
    /// Sort keys, most important first.
    pub sort: Vec<SortKey>,
    /// Most rows shown.
    pub limit: Option<usize>,
}

/// A parsed `.base` file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Base {
    filter: Option<Filter>,
    formulas: HashMap<String, Expr>,
    display_names: HashMap<PropertyId, String>,
    views: Vec<View>,
}

/// The YAML shapes of a `.base` file.
mod raw {
    use std::collections::HashMap;

    use serde::Deserialize;

    #[derive(Debug, Default, Deserialize)]
    #[serde(default)]
    pub struct Base {
        pub filters: Option<Filter>,
        pub formulas: HashMap<String, String>,
        pub properties: HashMap<String, Property>,
        pub views: Vec<View>,
    }

    /// `#[serde(untagged)]` tries each variant in turn: a string, else a group.
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    pub enum Filter {
        Expr(String),
        Group {
            and: Option<Vec<Filter>>,
            or: Option<Vec<Filter>>,
            not: Option<Vec<Filter>>,
        },
    }

    #[derive(Debug, Default, Deserialize)]
    #[serde(default)]
    pub struct Property {
        #[serde(rename = "displayName")]
        pub display_name: Option<String>,
    }

    #[derive(Debug, Default, Deserialize)]
    #[serde(default)]
    pub struct View {
        pub name: Option<String>,
        pub filters: Option<Filter>,
        pub order: Vec<String>,
        pub sort: Vec<Sort>,
        pub limit: Option<usize>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Sort {
        pub property: String,
        #[serde(default)]
        pub direction: String,
    }
}

fn expression(source: &str) -> Result<Expr, BaseError> {
    parse(source).map_err(|error| BaseError::Expression {
        source_text: source.to_owned(),
        error,
    })
}

fn filter(raw: raw::Filter) -> Result<Filter, BaseError> {
    let group = |filters: Vec<raw::Filter>| -> Result<Vec<Filter>, BaseError> {
        filters.into_iter().map(filter).collect()
    };
    match raw {
        raw::Filter::Expr(source) => Ok(Filter::Expr(expression(&source)?)),
        raw::Filter::Group { and, or, not } => {
            let mut parts = Vec::new();
            if let Some(filters) = and {
                parts.push(Filter::All(group(filters)?));
            }
            if let Some(filters) = or {
                parts.push(Filter::Any(group(filters)?));
            }
            if let Some(filters) = not {
                parts.push(Filter::None(group(filters)?));
            }
            Ok(match parts.len() {
                1 => parts.remove(0),
                _ => Filter::All(parts),
            })
        }
    }
}

impl Base {
    /// Parse a `.base` file.
    ///
    /// # Arguments
    ///
    /// * `text` - The file's YAML
    ///
    /// # Errors
    ///
    /// Returns [`BaseError::Yaml`] for YAML that is not a base, and
    /// [`BaseError::Expression`] for a filter or formula that does not parse.
    ///
    /// # Examples
    ///
    /// ```
    /// use brainforge_app::bases::Base;
    ///
    /// let base = Base::parse("filters: file.hasTag(\"book\")\nviews:\n  - name: Books\n")?;
    /// assert_eq!(base.views()[0].name, "Books");
    /// # Ok::<(), brainforge_app::bases::BaseError>(())
    /// ```
    pub fn parse(text: &str) -> Result<Self, BaseError> {
        // An empty file is a base with nothing set.
        let raw: raw::Base = if text.trim().is_empty() {
            raw::Base::default()
        } else {
            serde_yaml_ng::from_str(text)?
        };
        let formulas = raw
            .formulas
            .iter()
            .map(|(name, source)| Ok((name.clone(), expression(source)?)))
            .collect::<Result<_, BaseError>>()?;
        let display_names = raw
            .properties
            .into_iter()
            .filter_map(|(key, property)| Some((PropertyId::parse(&key), property.display_name?)))
            .collect();
        let mut views = raw
            .views
            .into_iter()
            .enumerate()
            .map(|(index, view)| {
                Ok(View {
                    name: view.name.unwrap_or_else(|| format!("View {}", index + 1)),
                    filter: view.filters.map(filter).transpose()?,
                    columns: view
                        .order
                        .iter()
                        .map(|key| PropertyId::parse(key))
                        .collect(),
                    sort: view
                        .sort
                        .iter()
                        .map(|sort| SortKey {
                            property: PropertyId::parse(&sort.property),
                            descending: sort.direction.eq_ignore_ascii_case("desc"),
                        })
                        .collect(),
                    limit: view.limit,
                })
            })
            .collect::<Result<Vec<_>, BaseError>>()?;
        for view in &mut views {
            if view.columns.is_empty() {
                view.columns.push(PropertyId::File("name".to_owned()));
            }
        }
        if views.is_empty() {
            views.push(View {
                name: "Table".to_owned(),
                filter: None,
                columns: vec![PropertyId::File("name".to_owned())],
                sort: Vec::new(),
                limit: None,
            });
        }
        Ok(Self {
            filter: raw.filters.map(filter).transpose()?,
            formulas,
            display_names,
            views,
        })
    }

    /// The views, in file order (at least one).
    pub fn views(&self) -> &[View] {
        &self.views
    }

    /// The column title of `property`: its display name, else its name.
    pub fn label(&self, property: &PropertyId) -> String {
        self.display_names
            .get(property)
            .cloned()
            .unwrap_or_else(|| match property {
                PropertyId::File(_) => property.key(),
                PropertyId::Note(name) | PropertyId::Formula(name) => name.clone(),
            })
    }

    /// The rows of view `view`: every file matching the base's and the view's filters,
    /// with its column values, in the view's sort order and within its limit.
    ///
    /// # Arguments
    ///
    /// * `view` - Index into [`Base::views`]
    /// * `vault` - Where the files and their metadata come from
    /// * `today` - Today's date (`YYYY-MM-DD`), for `today()`
    ///
    /// # Returns
    ///
    /// The rows; none for a view index out of range
    pub fn rows(&self, view: usize, vault: &Vault, today: &str) -> Vec<Row> {
        let Some(view) = self.views.get(view) else {
            return Vec::new();
        };
        let index = vault.index();
        let files: Vec<(FileId, &VaultPath)> = index.files().collect();
        // Each file is checked on its own, so the work spreads over all cores.
        let mut rows: Vec<Row> = files
            .par_iter()
            .filter_map(|&(id, path)| {
                let scope = FileScope {
                    vault,
                    id,
                    path,
                    metadata: index.metadata(id),
                    frontmatter: OnceCell::new(),
                    formulas: &self.formulas,
                    depth: Cell::new(0),
                    today,
                };
                let keep = [&self.filter, &view.filter]
                    .into_iter()
                    .flatten()
                    .all(|filter| filter.matches(&scope));
                keep.then(|| Row {
                    path: path.clone(),
                    cells: view.columns.iter().map(|id| id.value(&scope)).collect(),
                    sort_values: view
                        .sort
                        .iter()
                        .map(|key| key.property.value(&scope))
                        .collect(),
                })
            })
            .collect();
        let sort = &view.sort;
        rows.par_sort_by(|left, right| {
            let by_keys = sort
                .iter()
                .zip(left.sort_values.iter().zip(&right.sort_values))
                .map(|(key, (left, right))| ordered(left, right, key.descending))
                .find(|ordering| ordering.is_ne());
            // Ties (and unsorted views) fall back to path order, so rows keep their place.
            by_keys.unwrap_or_else(|| left.path.cmp(&right.path))
        });
        if let Some(limit) = view.limit {
            rows.truncate(limit);
        }
        rows
    }
}

/// Compare two values, optionally reversed; values that cannot be compared tie.
pub fn ordered(left: &Value, right: &Value, descending: bool) -> Ordering {
    let ordering = left.compare(right).unwrap_or(Ordering::Equal);
    if descending {
        ordering.reverse()
    } else {
        ordering
    }
}

/// One file shown by a view.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The file.
    pub path: VaultPath,
    /// The value of each column of the view.
    pub cells: Vec<Value>,
    sort_values: Vec<Value>,
}

/// The values of names for one file.
struct FileScope<'a> {
    vault: &'a Vault,
    id: FileId,
    path: &'a VaultPath,
    metadata: Option<&'a NoteMetadata>,
    /// Parsed on first use: most filters only look at file properties and tags.
    frontmatter: OnceCell<Option<Frontmatter>>,
    formulas: &'a HashMap<String, Expr>,
    depth: Cell<u8>,
    today: &'a str,
}

/// A frontmatter value as an expression value.
fn property_value(value: &PropertyValue) -> Value {
    match value {
        PropertyValue::Empty => Value::Null,
        PropertyValue::Text(text) | PropertyValue::Date(text) | PropertyValue::DateTime(text) => {
            Value::Text(text.clone())
        }
        PropertyValue::List(items) => Value::List(items.iter().cloned().map(Value::Text).collect()),
        PropertyValue::Number(number) => Value::Number(*number),
        PropertyValue::Checkbox(checked) => Value::Bool(*checked),
    }
}

/// Text of a method argument with `#`, `[[` and `]]` taken off.
fn argument_text(value: &Value) -> String {
    value
        .to_string()
        .trim()
        .trim_start_matches('#')
        .trim_start_matches("[[")
        .trim_end_matches("]]")
        .to_owned()
}

impl FileScope<'_> {
    fn frontmatter(&self) -> Option<&Frontmatter> {
        self.frontmatter
            .get_or_init(|| Some(Frontmatter::parse(self.metadata?.frontmatter()?)))
            .as_ref()
    }

    fn has_tag(&self, wanted: &str) -> bool {
        self.metadata.is_some_and(|metadata| {
            metadata.tags().iter().any(|tag| {
                let tag = tag.as_str();
                // `book` also matches nested tags such as `book/fiction`.
                tag.eq_ignore_ascii_case(wanted)
                    || tag.get(..wanted.len()).is_some_and(|prefix| {
                        prefix.eq_ignore_ascii_case(wanted)
                            && tag.as_bytes().get(wanted.len()) == Some(&b'/')
                    })
            })
        })
    }

    fn has_link(&self, wanted: &str) -> bool {
        let index = self.vault.index();
        let wanted = wanted.trim_end_matches(".md");
        self.metadata.is_some_and(|metadata| {
            metadata.links().iter().any(|link| {
                index
                    .resolve(link.target(), self.path)
                    .and_then(|id| index.path(id))
                    .is_some_and(|target| {
                        let without_extension = target.as_str().trim_end_matches(".md");
                        without_extension.eq_ignore_ascii_case(wanted)
                            || target.stem().eq_ignore_ascii_case(wanted)
                    })
            })
        })
    }
}

impl Scope for FileScope<'_> {
    fn file(&self, name: &str) -> Value {
        let stamp = || self.vault.index().stamp(self.id);
        match name {
            "name" => Value::Text(self.path.file_name().to_owned()),
            "basename" => Value::Text(self.path.stem().to_owned()),
            "path" => Value::Text(self.path.as_str().to_owned()),
            "folder" => Value::Text(self.path.parent().to_owned()),
            "ext" => Value::Text(self.path.extension().unwrap_or("").to_owned()),
            // `as f64`: sizes beyond 2^53 bytes lose precision, which no file reaches.
            "size" => stamp().map_or(Value::Null, |stamp| Value::Number(stamp.size() as f64)),
            "mtime" => stamp().map_or(Value::Null, |stamp| {
                // `as i64` cannot overflow before the year 2262.
                let time = DateTime::from_timestamp_nanos(stamp.modified_nanos() as i64);
                Value::Text(
                    time.with_timezone(&Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string(),
                )
            }),
            "tags" => Value::List(
                self.metadata
                    .map(|metadata| {
                        metadata
                            .tags()
                            .iter()
                            .map(|tag| Value::Text(format!("#{}", tag.as_str())))
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            "links" => Value::List(
                self.metadata
                    .map(|metadata| {
                        metadata
                            .links()
                            .iter()
                            .map(|link| Value::Text(link.target().to_owned()))
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            _ => Value::Null,
        }
    }

    fn file_method(&self, method: &str, arguments: &[Value]) -> Value {
        let mut wanted = arguments.iter().map(argument_text);
        Value::Bool(match method {
            "hasTag" => wanted.any(|tag| self.has_tag(&tag)),
            "hasLink" => wanted.any(|target| self.has_link(&target)),
            "hasProperty" => wanted.any(|name| {
                self.frontmatter()
                    .is_some_and(|frontmatter| frontmatter.get(&name).is_some())
            }),
            "inFolder" => wanted.any(|folder| {
                let folder = folder.trim_matches('/');
                let parent = self.path.parent();
                folder.is_empty()
                    || parent == folder
                    || parent
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/'))
            }),
            _ => return Value::Null,
        })
    }

    fn note(&self, name: &str) -> Value {
        self.frontmatter()
            .and_then(|frontmatter| frontmatter.get(name))
            .map_or(Value::Null, property_value)
    }

    fn formula(&self, name: &str) -> Value {
        let Some(expr) = self.formulas.get(name) else {
            return Value::Null;
        };
        let depth = self.depth.get();
        if depth >= MAX_FORMULA_DEPTH {
            return Value::Null;
        }
        self.depth.set(depth + 1);
        let value = evaluate(expr, self);
        self.depth.set(depth);
        value
    }

    fn today(&self) -> Value {
        Value::Text(self.today.to_owned())
    }
}

/// Today's local date as `YYYY-MM-DD`.
pub fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const BOOKS: &str = r#"
filters:
  and:
    - file.hasTag("book")
    - 'file.inFolder("Library")'
formulas:
  left: pages - read
  loop: formula.loop + 1
properties:
  note.author:
    displayName: Author
views:
  - type: table
    name: Unread
    filters:
      not:
        - 'status == "done"'
    order: [file.basename, author, formula.left, formula.loop]
    sort:
      - property: formula.left
        direction: DESC
  - name: First
    limit: 1
"#;

    fn vault() -> (tempfile::TempDir, Vault) {
        let folder = tempfile::tempdir().expect("temp dir");
        let notes = [
            (
                "Library/Dune.md",
                "---\nauthor: Herbert\npages: 600\nread: 100\n---\n#book",
            ),
            (
                "Library/Emma.md",
                "---\nauthor: Austen\npages: 400\nread: 50\n---\n#book/novel",
            ),
            (
                "Library/Done.md",
                "---\nstatus: done\npages: 10\nread: 10\n---\n#book",
            ),
            ("Library/Plan.md", "No tag [[Dune]]"),
            ("Elsewhere.md", "#book"),
        ];
        for (path, text) in notes {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("create folder");
            fs::write(path, text).expect("write note");
        }
        let vault = Vault::open(folder.path(), None).expect("open vault");
        (folder, vault)
    }

    #[test]
    fn views_filter_sort_and_limit_rows() {
        // Arrange
        let (_folder, vault) = vault();
        let base = Base::parse(BOOKS).expect("valid base");

        // Act
        let unread = base.rows(0, &vault, "2026-12-24");
        let first = base.rows(1, &vault, "2026-12-24");

        // Assert
        let names: Vec<String> = unread.iter().map(|row| row.cells[0].to_string()).collect();
        assert_eq!(names, ["Dune", "Emma"]);
        assert_eq!(unread[0].cells[1], Value::Text("Herbert".to_owned()));
        assert_eq!(unread[0].cells[2], Value::Number(500.0));
        // A formula using itself stops instead of recursing forever.
        assert_eq!(unread[0].cells[3], Value::Null);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].path.as_str(), "Library/Done.md");
        assert_eq!(base.label(&base.views()[0].columns[1]), "Author");
        assert_eq!(base.label(&base.views()[0].columns[0]), "file.basename");
    }

    #[test]
    fn file_methods_match_links_and_properties() {
        // Arrange
        let (_folder, vault) = vault();
        let base = Base::parse(
            "filters:\n  or:\n    - file.hasLink(\"[[Dune]]\")\n    - file.hasProperty(\"status\")\n",
        )
        .expect("valid base");

        // Act
        let rows = base.rows(0, &vault, "2026-12-24");

        // Assert
        let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
        assert_eq!(paths, ["Library/Done.md", "Library/Plan.md"]);
    }

    #[test]
    fn empty_and_invalid_bases() {
        assert_eq!(Base::parse("").expect("empty base").views().len(), 1);
        assert_eq!(
            Base::parse(NEW_BASE).expect("new base").views()[0]
                .sort
                .len(),
            1
        );
        assert!(matches!(Base::parse("views: 3"), Err(BaseError::Yaml(_))));
        assert!(matches!(
            Base::parse("filters: 'a =='"),
            Err(BaseError::Expression { .. })
        ));
    }
}
