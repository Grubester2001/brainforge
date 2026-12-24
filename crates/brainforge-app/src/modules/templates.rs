//! Template expansion: `{{title}}`, `{{date}}`, `{{time}}`, `{{date:FORMAT}}` and
//! `{{time:FORMAT}}`, as in Obsidian's core Templates plugin.

use chrono::NaiveDateTime;

use super::dates::format_date;

/// What template variables are replaced with.
#[derive(Debug, Clone, Copy)]
pub struct TemplateContext<'a> {
    /// The note's name, for `{{title}}`.
    pub title: &'a str,
    /// The date and time for `{{date}}` and `{{time}}` (a periodic note's own date).
    pub when: NaiveDateTime,
    /// Format of a bare `{{date}}`.
    pub date_format: &'a str,
    /// Format of a bare `{{time}}`.
    pub time_format: &'a str,
}

/// Replace the template variables in `template`; unknown `{{...}}` stay as they are.
///
/// # Arguments
///
/// * `template` - Template text
/// * `context` - Title, date and default formats
///
/// # Returns
///
/// The expanded text
///
/// # Examples
///
/// ```
/// use brainforge_app::modules::templates::{TemplateContext, expand};
/// use chrono::NaiveDate;
///
/// let when = NaiveDate::from_ymd_opt(2026, 5, 4).unwrap().and_hms_opt(9, 30, 0).unwrap();
/// let context = TemplateContext {
///     title: "Standup",
///     when,
///     date_format: "YYYY-MM-DD",
///     time_format: "HH:mm",
/// };
/// assert_eq!(expand("# {{title}} {{date}} {{time:h A}}", &context), "# Standup 2026-05-04 9 AM");
/// ```
pub fn expand(template: &str, context: &TemplateContext<'_>) -> String {
    let mut text = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        text.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            // An unclosed `{{` is plain text.
            text.push_str(&rest[open..]);
            return text;
        };
        let inner = &after[..close];
        let (name, format) = match inner.split_once(':') {
            Some((name, format)) => (name.trim(), Some(format.trim())),
            None => (inner.trim(), None),
        };
        match (name.to_ascii_lowercase().as_str(), format) {
            ("title", None) => text.push_str(context.title),
            ("date", format) => {
                text.push_str(&format_date(
                    format.unwrap_or(context.date_format),
                    context.when,
                ));
            }
            ("time", format) => {
                text.push_str(&format_date(
                    format.unwrap_or(context.time_format),
                    context.when,
                ));
            }
            _ => {
                text.push_str("{{");
                text.push_str(inner);
                text.push_str("}}");
            }
        }
        rest = &after[close + 2..];
    }
    text.push_str(rest);
    text
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    fn context() -> TemplateContext<'static> {
        TemplateContext {
            title: "Plan",
            when: NaiveDate::from_ymd_opt(2026, 12, 23)
                .unwrap()
                .and_hms_opt(16, 45, 0)
                .unwrap(),
            date_format: "DD/MM/YYYY",
            time_format: "HH:mm",
        }
    }

    #[test]
    fn replaces_variables_with_default_and_custom_formats() {
        let text = expand(
            "{{Title}} | {{ date }} | {{time}} | {{date:dddd}} | {{time: h:mm A }}",
            &context(),
        );

        assert_eq!(text, "Plan | 23/12/2026 | 16:45 | Wednesday | 4:45 PM");
    }

    #[test]
    fn leaves_unknown_and_unclosed_variables_alone() {
        assert_eq!(
            expand("{{weather}} and {{title:x}} and {{date", &context()),
            "{{weather}} and {{title:x}} and {{date"
        );
        assert_eq!(expand("plain é text", &context()), "plain é text");
    }
}
