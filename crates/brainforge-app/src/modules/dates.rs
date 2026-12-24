//! Date formats in the moment.js syntax Obsidian uses (`YYYY-MM-DD`, `gggg-[W]ww`,
//! `dddd, MMMM Do`), so formats copied from Obsidian settings work unchanged.
//!
//! Supported tokens: `YYYY YY Q M MM MMM MMMM D DD Do DDD DDDD d ddd dddd E W WW GGGG w ww
//! gggg H HH h hh m mm s ss A a`. Text in `[brackets]` is copied as is, and any other
//! character is kept literally. Weeks follow moment's English defaults: `w`/`gggg` weeks
//! start on Sunday with week 1 holding January 1; `W`/`GGGG` are ISO weeks.

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike, Weekday};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// Every token, longest first so `YYYY` wins over `YY` (the order matching relies on).
const TOKENS: [&str; 34] = [
    "YYYY", "GGGG", "gggg", "MMMM", "dddd", "DDDD", "MMM", "ddd", "DDD", "YY", "MM", "Do", "DD",
    "WW", "ww", "HH", "hh", "mm", "ss", "Q", "M", "D", "d", "E", "W", "w", "H", "h", "m", "s", "A",
    "a", "X", "x",
];

/// One piece of a parsed format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece<'a> {
    Token(&'a str),
    Literal(&'a str),
}

/// Split a format into tokens and literal text.
fn pieces(format: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut rest = format;
    while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[') {
            // `[text]` is literal; an unclosed `[` runs to the end.
            let end = inner.find(']').unwrap_or(inner.len());
            pieces.push(Piece::Literal(&inner[..end]));
            rest = inner.get(end + 1..).unwrap_or("");
            continue;
        }
        if let Some(token) = TOKENS.iter().find(|token| rest.starts_with(**token)) {
            // `X`/`x` (Unix time) are not supported; keep them literally.
            pieces.push(if matches!(*token, "X" | "x") {
                Piece::Literal(token)
            } else {
                Piece::Token(token)
            });
            rest = &rest[token.len()..];
            continue;
        }
        let width = rest.chars().next().map_or(1, char::len_utf8);
        pieces.push(Piece::Literal(&rest[..width]));
        rest = &rest[width..];
    }
    pieces
}

/// Days from Sunday (0) to Saturday (6).
fn from_sunday(weekday: Weekday) -> i64 {
    i64::from(weekday.num_days_from_sunday())
}

/// Moment's English week-year and week: weeks start on Sunday and week 1 is the week
/// holding January 1.
fn locale_week(date: NaiveDate) -> (i32, u32) {
    let week_start = date - chrono::Days::new(from_sunday(date.weekday()) as u64);
    // The week belongs to the year its Saturday is in (January 1 is always in week 1).
    let week_year = (week_start + chrono::Days::new(6)).year();
    let first = NaiveDate::from_ymd_opt(week_year, 1, 1).unwrap_or(date);
    let first_start = first - chrono::Days::new(from_sunday(first.weekday()) as u64);
    let week = (week_start - first_start).num_days() / 7 + 1;
    (week_year, week as u32)
}

/// English ordinal: 1st, 2nd, 3rd, 4th, 11th, 21st.
fn ordinal(number: u32) -> String {
    let suffix = match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{number}{suffix}")
}

/// Format a date and time.
///
/// # Arguments
///
/// * `format` - A moment.js format, e.g. `YYYY-MM-DD`
/// * `when` - The date and time to format
///
/// # Returns
///
/// The formatted text
///
/// # Examples
///
/// ```
/// use brainforge_app::modules::dates::format_date;
/// use chrono::NaiveDate;
///
/// let when = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap().and_hms_opt(14, 5, 0).unwrap();
/// assert_eq!(format_date("dddd, MMMM Do YYYY [at] h:mm A", when), "Sunday, March 1st 2026 at 2:05 PM");
/// ```
pub fn format_date(format: &str, when: NaiveDateTime) -> String {
    let date = when.date();
    let mut text = String::with_capacity(format.len() + 8);
    for piece in pieces(format) {
        let token = match piece {
            Piece::Literal(literal) => {
                text.push_str(literal);
                continue;
            }
            Piece::Token(token) => token,
        };
        let month = date.month0() as usize;
        let weekday = from_sunday(date.weekday()) as usize;
        let hour12 = match when.hour() % 12 {
            0 => 12,
            hour => hour,
        };
        let part = match token {
            "YYYY" => format!("{:04}", date.year()),
            "YY" => format!("{:02}", date.year().rem_euclid(100)),
            "Q" => (month / 3 + 1).to_string(),
            "M" => date.month().to_string(),
            "MM" => format!("{:02}", date.month()),
            "MMM" => MONTHS[month][..3].to_owned(),
            "MMMM" => MONTHS[month].to_owned(),
            "D" => date.day().to_string(),
            "DD" => format!("{:02}", date.day()),
            "Do" => ordinal(date.day()),
            "DDD" => date.ordinal().to_string(),
            "DDDD" => format!("{:03}", date.ordinal()),
            "d" => weekday.to_string(),
            "ddd" => WEEKDAYS[weekday][..3].to_owned(),
            "dddd" => WEEKDAYS[weekday].to_owned(),
            "E" => date.weekday().number_from_monday().to_string(),
            "W" => date.iso_week().week().to_string(),
            "WW" => format!("{:02}", date.iso_week().week()),
            "GGGG" => format!("{:04}", date.iso_week().year()),
            "w" => locale_week(date).1.to_string(),
            "ww" => format!("{:02}", locale_week(date).1),
            "gggg" => format!("{:04}", locale_week(date).0),
            "H" => when.hour().to_string(),
            "HH" => format!("{:02}", when.hour()),
            "h" => hour12.to_string(),
            "hh" => format!("{hour12:02}"),
            "m" => when.minute().to_string(),
            "mm" => format!("{:02}", when.minute()),
            "s" => when.second().to_string(),
            "ss" => format!("{:02}", when.second()),
            "A" => if when.hour() < 12 { "AM" } else { "PM" }.to_owned(),
            "a" => if when.hour() < 12 { "am" } else { "pm" }.to_owned(),
            other => other.to_owned(),
        };
        text.push_str(&part);
    }
    text
}

/// Read a date written in `format` (the inverse of [`format_date`] for formats with a
/// year, month and day; weekday names are checked loosely and times are ignored).
///
/// # Arguments
///
/// * `format` - A moment.js format with `YYYY`, a month and a day token
/// * `text` - The whole text to read, e.g. a daily note's file name
///
/// # Returns
///
/// The date, or `None` if `text` is not a date in `format`
pub fn parse_date(format: &str, text: &str) -> Option<NaiveDate> {
    let (mut year, mut month, mut day) = (None, None, None);
    let mut rest = text;
    for piece in pieces(format) {
        match piece {
            Piece::Literal(literal) => rest = rest.strip_prefix(literal)?,
            Piece::Token(token) => {
                let (value, after) = read_token(token, rest)?;
                match token {
                    "YYYY" => year = Some(value as i32),
                    "YY" => year = Some(2000 + value as i32),
                    "M" | "MM" | "MMM" | "MMMM" => month = Some(value),
                    "D" | "DD" | "Do" => day = Some(value),
                    _ => {}
                }
                rest = after;
            }
        }
    }
    if !rest.is_empty() {
        return None;
    }
    NaiveDate::from_ymd_opt(year?, month?, day?)
}

/// Read one token's value from the start of `text`; returns it and the rest.
fn read_token<'t>(token: &str, text: &'t str) -> Option<(u32, &'t str)> {
    let names = |list: &[&str], short: bool| {
        list.iter().enumerate().find_map(|(index, name)| {
            let name = if short { &name[..3] } else { name };
            let head = text.get(..name.len())?;
            head.eq_ignore_ascii_case(name)
                .then(|| (index as u32 + 1, &text[name.len()..]))
        })
    };
    let digits = |min: usize, max: usize| {
        let count = text
            .bytes()
            .take(max)
            .take_while(u8::is_ascii_digit)
            .count();
        (count >= min).then(|| (text[..count].parse().ok(), &text[count..]))
    };
    match token {
        "MMMM" => names(&MONTHS, false),
        "MMM" => names(&MONTHS, true),
        "dddd" => names(&WEEKDAYS, false),
        "ddd" => names(&WEEKDAYS, true),
        "A" | "a" => {
            let head = text.get(..2)?;
            (head.eq_ignore_ascii_case("am") || head.eq_ignore_ascii_case("pm"))
                .then(|| (0, &text[2..]))
        }
        "Do" => {
            let (value, after) = digits(1, 2)?;
            // Any two-letter suffix ("st", "nd", "rd", "th").
            Some((value?, after.get(2..)?))
        }
        "YYYY" | "GGGG" | "gggg" => digits(4, 4).and_then(|(value, after)| Some((value?, after))),
        "DDDD" => digits(3, 3).and_then(|(value, after)| Some((value?, after))),
        "YY" | "MM" | "DD" | "WW" | "ww" | "HH" | "hh" | "mm" | "ss" => {
            digits(2, 2).and_then(|(value, after)| Some((value?, after)))
        }
        "DDD" => digits(1, 3).and_then(|(value, after)| Some((value?, after))),
        _ => digits(1, 2).and_then(|(value, after)| Some((value?, after))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(9, 7, 3)
            .unwrap()
    }

    #[test]
    fn formats_common_obsidian_formats() {
        let when = at(2026, 1, 4);

        assert_eq!(format_date("YYYY-MM-DD", when), "2026-01-04");
        assert_eq!(format_date("YYYYMMDDHHmm", when), "202601040907");
        assert_eq!(
            format_date("ddd D MMM YY, hh:mm:ss a", when),
            "Sun 4 Jan 26, 09:07:03 am"
        );
        assert_eq!(format_date("[Week] W [of] GGGG", when), "Week 1 of 2026");
        assert_eq!(
            format_date("YYYY/MM-MMMM/Q DDDD", when),
            "2026/01-January/1 004"
        );
        assert_eq!(format_date("[unclosed", when), "unclosed");
        assert_eq!(format_date("T X é", when), "T X é");
    }

    #[test]
    fn locale_and_iso_weeks_follow_moment() {
        // 2026-01-01 is a Thursday: Sunday-start week 1 is Dec 28 - Jan 3.
        assert_eq!(format_date("gggg-[W]ww", at(2025, 12, 28)), "2026-W01");
        assert_eq!(format_date("gggg-[W]ww", at(2026, 1, 4)), "2026-W02");
        // ISO: the week with the year's first Thursday; Dec 29, 2025 is in 2026-W01.
        assert_eq!(format_date("GGGG-[W]WW", at(2025, 12, 29)), "2026-W01");
        assert_eq!(format_date("GGGG-[W]WW E", at(2027, 1, 3)), "2026-W53 7");
    }

    #[test]
    fn ordinals_and_twelve_hour_clock() {
        let noon = NaiveDate::from_ymd_opt(2026, 2, 22)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();

        assert_eq!(format_date("Do h A", noon), "22nd 12 PM");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(23), "23rd");
        assert_eq!(ordinal(101), "101st");
    }

    #[test]
    fn parses_what_it_formats() {
        let formats = [
            "YYYY-MM-DD",
            "DD.MM.YYYY",
            "dddd, MMMM Do YYYY",
            "YYYY/MMM/D",
            "YYMMDD",
        ];
        for format in formats {
            let date = at(2026, 11, 3);
            let text = format_date(format, date);

            assert_eq!(
                parse_date(format, &text),
                Some(date.date()),
                "{format}: {text}"
            );
        }
    }

    #[test]
    fn parse_rejects_text_that_does_not_fit() {
        assert_eq!(parse_date("YYYY-MM-DD", "2026-13-01"), None);
        assert_eq!(parse_date("YYYY-MM-DD", "2026-01-01 notes"), None);
        assert_eq!(parse_date("YYYY-MM-DD", "Meeting"), None);
        assert_eq!(parse_date("gggg-[W]ww", "2026-W03"), None);
    }
}
