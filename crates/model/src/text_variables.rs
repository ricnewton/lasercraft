//! Variable text (Studio's "Set variable", LightBurn's variable text): fields
//! in a text's content that each copy fills in.
//!
//! The content keeps the template and the layout draws it resolved, so
//! editing shows `No. {serial}` while the canvas and the job show `No. 007`.
//! Every character a field draws points back to the field's opening brace,
//! so a caret or a letter of a field lands on the field as a whole.
//!
//! - `{serial}`: `serial_start + serial_step × index`, zero-padded to
//!   `serial_digits`, between `serial_prefix` and `serial_suffix`.
//! - `{date}` or `{date:FORMAT}`: the stamped local time `date_s`, formatted
//!   with `%Y %y %m %d %H %M %S %%` (default `%Y-%m-%d`).
//! - `{csv:Column}`: the named column of CSV data row `index`.
//!
//! A `{` with no closing `}` is drawn as it is. Shaping stays a pure function
//! of the text's source: the editor stamps `date_s` with the local clock when
//! a dated text is made without one and on every advance.
use crate::text::TextError;
use serde::{Deserialize, Serialize};

const MAX_CSV_BYTES: usize = 1 << 20;
const MAX_CSV_ROWS: usize = 10_000;
const MAX_CSV_COLUMNS: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextVariables {
    /// The copy being made: `{serial}` counts from it and `{csv:…}` reads
    /// this data row (0 is the first row after the header). Next and Prev
    /// move it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub index: u32,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub serial_start: i64,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub serial_step: i64,
    /// Zero-pad the serial number to this many digits.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(max = 20))]
    pub serial_digits: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub serial_prefix: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub serial_suffix: String,
    /// The local time `{date}` fields show, in seconds since 1970-01-01 on
    /// the local clock; 0 asks the editor to stamp the current time.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub date_s: i64,
    /// Rows a `{csv:Column}` field reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csv: Option<CsvTable>,
}
/// Comma-separated data: the header row's names and the rows below it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CsvTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}
impl Default for TextVariables {
    fn default() -> Self {
        Self {
            index: 0,
            serial_start: 1,
            serial_step: 1,
            serial_digits: 0,
            serial_prefix: String::new(),
            serial_suffix: String::new(),
            date_s: 0,
            csv: None,
        }
    }
}
fn one() -> i64 {
    1
}
fn is_one(value: &i64) -> bool {
    *value == 1
}
fn is_zero<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}
fn error(message: impl Into<String>) -> TextError {
    TextError::Variable(message.into())
}
impl TextVariables {
    pub fn validate(&self) -> Result<(), TextError> {
        if self.serial_digits > 20 {
            return Err(error("A serial number has at most 20 digits"));
        }
        for affix in [&self.serial_prefix, &self.serial_suffix] {
            if affix.len() > 256 || affix.chars().any(char::is_control) {
                return Err(error("Serial prefix and suffix are one short line"));
            }
        }
        if let Some(csv) = &self.csv {
            csv.validate()?;
        }
        Ok(())
    }
    /// True when the template has a `{date}` field.
    pub fn has_date(template: &str) -> bool {
        template.contains("{date}") || template.contains("{date:")
    }
    /// The serial number this copy shows.
    pub fn serial(&self) -> Result<String, TextError> {
        let value = i64::from(self.index)
            .checked_mul(self.serial_step)
            .and_then(|step| step.checked_add(self.serial_start))
            .ok_or_else(|| error("The serial number is out of range"))?;
        let digits = self.serial_digits as usize;
        let number = if value < 0 {
            format!("-{:0digits$}", value.unsigned_abs())
        } else {
            format!("{value:0digits$}")
        };
        Ok(format!(
            "{}{number}{}",
            self.serial_prefix, self.serial_suffix
        ))
    }
    /// The template with every field filled in, and for each byte of it the
    /// byte of the template it came from.
    pub fn resolve(&self, template: &str) -> Result<(String, Vec<usize>), TextError> {
        let mut text = String::with_capacity(template.len());
        let mut origins = Vec::with_capacity(template.len());
        let mut rest = 0;
        while let Some(open) = template[rest..].find('{').map(|at| rest + at) {
            let Some(close) = template[open..].find('}').map(|at| open + at) else {
                break;
            };
            text.push_str(&template[rest..open]);
            origins.extend(rest..open);
            text.push_str(&self.field(&template[open + 1..close])?);
            origins.resize(text.len(), open);
            rest = close + 1;
        }
        text.push_str(&template[rest..]);
        origins.extend(rest..template.len());
        Ok((text, origins))
    }
    fn field(&self, field: &str) -> Result<String, TextError> {
        let (name, argument) = field.split_once(':').unwrap_or((field, ""));
        match name {
            "serial" if argument.is_empty() => self.serial(),
            "date" => format_date(
                self.date_s,
                if argument.is_empty() {
                    "%Y-%m-%d"
                } else {
                    argument
                },
            ),
            "csv" => {
                let csv = self
                    .csv
                    .as_ref()
                    .ok_or_else(|| error(format!("{{{field}}} needs CSV data; import a CSV")))?;
                let column = csv
                    .columns
                    .iter()
                    .position(|c| c == argument)
                    .ok_or_else(|| error(format!("The CSV has no column \"{argument}\"")))?;
                let row = csv.rows.get(self.index as usize).ok_or_else(|| {
                    error(format!(
                        "The CSV has {} rows, so there is no row {}",
                        csv.rows.len(),
                        u64::from(self.index) + 1
                    ))
                })?;
                Ok(row.get(column).cloned().unwrap_or_default())
            }
            _ => Err(error(format!(
                "Unknown field {{{field}}}; use {{serial}}, {{date}} or {{csv:Column}}"
            ))),
        }
    }
}
impl CsvTable {
    /// Parses RFC 4180 CSV: the first row names the columns; quoted fields
    /// may hold commas, newlines and doubled quotes. Short rows are padded.
    pub fn parse(source: &str) -> Result<Self, TextError> {
        if source.len() > MAX_CSV_BYTES {
            return Err(TextError::ResourceLimit("A CSV is at most 1 MiB".into()));
        }
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let mut records: Vec<Vec<String>> = vec![];
        let mut record = vec![];
        let mut field = String::new();
        let mut chars = source.chars().peekable();
        let mut quoted = false;
        let mut had_quote = false;
        // Only a blank line is skipped: a record of empty fields (",", or
        // "") is kept, so later rows keep their copy numbers.
        let push =
            |records: &mut Vec<Vec<String>>, record: &mut Vec<String>, had_quote: &mut bool| {
                let record = std::mem::take(record);
                let had_quote = std::mem::take(had_quote);
                if record.len() > 1 || !record[0].is_empty() || had_quote {
                    records.push(record);
                }
            };
        while let Some(c) = chars.next() {
            match c {
                '"' if quoted && chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' if quoted => quoted = false,
                '"' if field.is_empty() => {
                    quoted = true;
                    had_quote = true;
                }
                '\r' => {}
                ',' if !quoted => record.push(std::mem::take(&mut field)),
                '\n' if !quoted => {
                    record.push(std::mem::take(&mut field));
                    push(&mut records, &mut record, &mut had_quote);
                }
                c => field.push(c),
            }
        }
        if quoted {
            return Err(error("The CSV ends inside a quoted field"));
        }
        if !field.is_empty() || !record.is_empty() || had_quote {
            record.push(field);
            push(&mut records, &mut record, &mut had_quote);
        }
        let mut records = records.into_iter();
        let columns = records
            .next()
            .ok_or_else(|| error("The CSV has no header row"))?;
        let rows = records
            .enumerate()
            .map(|(i, mut row)| {
                if row.len() > columns.len() {
                    return Err(error(format!(
                        "CSV row {} has {} fields but the header names {}",
                        i + 1,
                        row.len(),
                        columns.len()
                    )));
                }
                row.resize(columns.len(), String::new());
                Ok(row)
            })
            .collect::<Result<_, _>>()?;
        let table = Self { columns, rows };
        table.validate()?;
        Ok(table)
    }
    fn validate(&self) -> Result<(), TextError> {
        let bytes: usize = self.rows.iter().flatten().map(String::len).sum();
        if bytes > MAX_CSV_BYTES
            || self.rows.len() > MAX_CSV_ROWS
            || self.columns.len() > MAX_CSV_COLUMNS
        {
            return Err(TextError::ResourceLimit(
                "A CSV is at most 1 MiB, 10000 rows and 64 columns".into(),
            ));
        }
        let refused = |s: &String| !crate::text::refused_characters(s).is_empty();
        if self
            .columns
            .iter()
            .chain(self.rows.iter().flatten())
            .any(refused)
        {
            return Err(error("CSV fields can't hold control characters"));
        }
        Ok(())
    }
}
/// Formats local seconds since 1970 with a small strftime subset.
fn format_date(seconds: i64, format: &str) -> Result<String, TextError> {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let part = match chars.next() {
            Some('Y') => format!("{year:04}"),
            Some('y') => format!("{:02}", year.rem_euclid(100)),
            Some('m') => format!("{month:02}"),
            Some('d') => format!("{day:02}"),
            Some('H') => format!("{:02}", time / 3600),
            Some('M') => format!("{:02}", time / 60 % 60),
            Some('S') => format!("{:02}", time % 60),
            Some('%') => "%".into(),
            _ => {
                return Err(error("Date formats use %Y %y %m %d %H %M %S and %%"));
            }
        };
        out.push_str(&part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables() -> TextVariables {
        TextVariables {
            serial_start: 7,
            serial_digits: 3,
            ..TextVariables::default()
        }
    }

    #[test]
    fn resolves_fields_and_maps_them_to_their_brace() {
        let (text, origins) = variables().resolve("No. {serial}!").unwrap();
        assert_eq!(text, "No. 007!");
        assert_eq!(origins, [0, 1, 2, 3, 4, 4, 4, 12]);
        // An unclosed brace is drawn as typed; no fields, no change.
        assert_eq!(variables().resolve("a {b").unwrap().0, "a {b");
        let error = variables().resolve("{nope}").unwrap_err();
        assert_eq!(crate::ErrorCode::code(&error), "text_variable");
    }

    #[test]
    fn serial_counts_pads_and_wraps_in_its_affixes() {
        let mut v = TextVariables {
            serial_start: 98,
            serial_step: 2,
            serial_digits: 4,
            serial_prefix: "SN-".into(),
            serial_suffix: "/A".into(),
            index: 3,
            ..TextVariables::default()
        };
        assert_eq!(v.serial().unwrap(), "SN-0104/A");
        v.serial_digits = 0;
        v.serial_start = -10;
        v.index = 0;
        v.serial_prefix.clear();
        v.serial_suffix.clear();
        assert_eq!(v.serial().unwrap(), "-10");
        assert_eq!(TextVariables::default().serial().unwrap(), "1");
    }

    #[test]
    fn dates_format_a_fixed_clock() {
        // 2026-12-06 14:05:09 on the local clock.
        let v = TextVariables {
            date_s: 1_796_565_909,
            ..TextVariables::default()
        };
        let resolve = |t: &str| v.resolve(t).unwrap().0;
        assert_eq!(resolve("{date}"), "2026-12-06");
        assert_eq!(
            resolve("{date:%d/%m/%y %H:%M:%S %%}"),
            "06/12/26 14:05:09 %"
        );
        assert_eq!(format_date(0, "%Y-%m-%d").unwrap(), "1970-01-01");
        assert_eq!(format_date(951_782_400, "%Y-%m-%d").unwrap(), "2000-02-29");
        assert!(v.resolve("{date:%Q}").is_err());
        assert!(TextVariables::has_date("Made {date:%Y}"));
        assert!(!TextVariables::has_date("{serial}"));
    }

    #[test]
    fn csv_keeps_records_of_empty_fields_and_skips_blank_lines() {
        let csv = CsvTable::parse("Name,Note\nAlice,A\n,\n\nBob,B\n").unwrap();
        assert_eq!(
            csv.rows,
            [vec!["Alice", "A"], vec!["", ""], vec!["Bob", "B"]]
        );
        let csv = CsvTable::parse("Name\nAlice\n\"\"\nBob\n").unwrap();
        assert_eq!(csv.rows, [vec!["Alice"], vec![""], vec!["Bob"]]);
    }

    #[test]
    fn csv_parses_quoted_fields_and_reads_the_current_row() {
        let csv = CsvTable::parse(
            "\u{feff}Name,Note\r\n\"Smith, Jo\",\"said \"\"hi\"\"\"\r\nAda,\"two\nlines\"\r\nBo\r\n\r\n",
        )
        .unwrap();
        assert_eq!(csv.columns, ["Name", "Note"]);
        assert_eq!(
            csv.rows,
            [
                vec!["Smith, Jo", "said \"hi\""],
                vec!["Ada", "two\nlines"],
                vec!["Bo", ""]
            ]
        );
        let mut v = TextVariables {
            csv: Some(csv),
            ..TextVariables::default()
        };
        assert_eq!(
            v.resolve("{csv:Name}: {csv:Note}").unwrap().0,
            "Smith, Jo: said \"hi\""
        );
        v.index = 1;
        assert_eq!(v.resolve("{csv:Note}").unwrap().0, "two\nlines");
        let missing = v.resolve("{csv:Nmae}").unwrap_err();
        assert_eq!(missing.to_string(), "The CSV has no column \"Nmae\"");
        v.index = 3;
        assert!(v.resolve("{csv:Name}").is_err());
        assert!(TextVariables::default().resolve("{csv:Name}").is_err());
        assert!(CsvTable::parse("a,b\n\"open").is_err());
        assert!(CsvTable::parse("a\n1,2").is_err());
        assert!(CsvTable::parse("").is_err());
    }
}
