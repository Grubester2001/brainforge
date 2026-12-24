//! Folders of user-written TOML files next to the settings file, such as themes and
//! translations.

use std::fs;
use std::path::Path;

use serde::de::DeserializeOwned;

/// Every `*.toml` file in a folder, parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct TomlFolder<T> {
    /// File name without `.toml`, and the parsed contents, sorted by file name.
    pub entries: Vec<(String, T)>,
    /// One message per file that could not be read or parsed.
    pub problems: Vec<String>,
}

impl<T: DeserializeOwned> TomlFolder<T> {
    /// Read and parse every `*.toml` file in `folder`. A missing folder is empty.
    ///
    /// # Arguments
    ///
    /// * `folder` - Folder to read (not its subfolders)
    pub fn read(folder: &Path) -> Self {
        let mut folder_contents = Self {
            entries: Vec::new(),
            problems: Vec::new(),
        };
        let Ok(listing) = fs::read_dir(folder) else {
            return folder_contents;
        };
        for path in listing.filter_map(|entry| Some(entry.ok()?.path())) {
            if path.extension().is_none_or(|extension| extension != "toml") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            match parse(&path) {
                Ok(value) => folder_contents.entries.push((stem.to_owned(), value)),
                Err(error) => {
                    tracing::warn!(file = %path.display(), %error, "invalid user file");
                    folder_contents
                        .problems
                        .push(format!("{stem}.toml: {error}"));
                }
            }
        }
        // `sort_by` with `cmp` on the names; directory order differs between systems.
        folder_contents
            .entries
            .sort_by(|left, right| left.0.cmp(&right.0));
        folder_contents.problems.sort();
        folder_contents
    }

    /// Read and parse only `<name>.toml` in `folder`.
    ///
    /// # Arguments
    ///
    /// * `folder` - Folder holding the file
    /// * `name` - File name without `.toml`
    ///
    /// # Errors
    ///
    /// Returns a message naming the file if it cannot be read or parsed.
    pub fn read_one(folder: &Path, name: &str) -> Result<T, String> {
        parse(&folder.join(format!("{name}.toml"))).map_err(|error| format!("{name}.toml: {error}"))
    }

    /// The contents of `<name>.toml`, if it was read.
    ///
    /// # Arguments
    ///
    /// * `name` - File name without `.toml`
    pub fn get(&self, name: &str) -> Option<&T> {
        self.entries
            .iter()
            .find(|(stem, _)| stem == name)
            .map(|(_, value)| value)
    }
}

/// Read and parse one TOML file.
fn parse<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    toml::from_str(&text).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, PartialEq, Deserialize)]
    struct Entry {
        name: String,
    }

    #[test]
    fn reads_sorted_toml_files_and_reports_broken_ones() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("b.toml"), "name = \"B\"").unwrap();
        fs::write(folder.path().join("a.toml"), "name = \"A\"").unwrap();
        fs::write(folder.path().join("broken.toml"), "name = ").unwrap();
        fs::write(folder.path().join("notes.txt"), "name = \"X\"").unwrap();

        let read = TomlFolder::<Entry>::read(folder.path());

        let names: Vec<&str> = read.entries.iter().map(|(stem, _)| stem.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(read.get("b").unwrap().name, "B");
        assert_eq!(read.problems.len(), 1);
        assert!(read.problems[0].starts_with("broken.toml"));
        assert_eq!(
            TomlFolder::<Entry>::read_one(folder.path(), "a")
                .unwrap()
                .name,
            "A"
        );
        assert!(
            TomlFolder::<Entry>::read_one(folder.path(), "missing")
                .unwrap_err()
                .starts_with("missing.toml")
        );
    }

    #[test]
    fn a_missing_folder_is_empty() {
        let read = TomlFolder::<Entry>::read(Path::new("/no/such/folder"));

        assert!(read.entries.is_empty() && read.problems.is_empty());
    }
}
