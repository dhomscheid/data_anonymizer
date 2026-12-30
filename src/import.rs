use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use calamine::{Data, ExcelDateTime, Reader, Xlsx};

const DELIMITER_SNIFF_BYTES: u64 = 64 * 1024;
const DELIMITER_CANDIDATES: [u8; 3] = *b",;\t";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Csv,
    Xlsx,
    Xml,
}

impl FileFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
            Self::Xml => "xml",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DataTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl DataTable {
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    pub name: String,
    pub raw_rows: Vec<Vec<String>>,
    pub first_row: usize,
    pub header_row: usize,
    pub table: DataTable,
}

impl Sheet {
    pub fn from_raw_rows(name: String, mut raw_rows: Vec<Vec<String>>, first_row: usize) -> Self {
        trim_trailing_blank_rows(&mut raw_rows);
        let header_row = first_non_blank_row(&raw_rows).unwrap_or(0);
        let table = table_for_header(&raw_rows, header_row);
        Self {
            name,
            raw_rows,
            first_row: first_row.max(1),
            header_row,
            table,
        }
    }

    pub fn row_number(&self, raw_index: usize) -> usize {
        self.first_row.saturating_add(raw_index)
    }

    pub fn header_row_number(&self) -> usize {
        self.row_number(self.header_row)
    }

    pub fn first_data_row_number(&self) -> usize {
        self.header_row_number().saturating_add(1)
    }

    pub fn last_row_number(&self) -> usize {
        self.raw_rows
            .len()
            .checked_sub(1)
            .map_or(self.first_row, |last| self.row_number(last))
    }

    pub fn preamble_rows(&self) -> &[Vec<String>] {
        let end = self.header_row.min(self.raw_rows.len());
        &self.raw_rows[..end]
    }

    pub fn set_header_row(&mut self, raw_index: usize) -> bool {
        if raw_index >= self.raw_rows.len() || raw_index == self.header_row {
            return false;
        }
        self.header_row = raw_index;
        self.rebuild_table();
        true
    }

    pub fn rebuild_table(&mut self) {
        self.table = table_for_header(&self.raw_rows, self.header_row);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedFile {
    pub path: PathBuf,
    pub file_name: String,
    pub format: FileFormat,
    pub sheets: Vec<Sheet>,
}

pub fn load_file(path: &Path) -> Result<LoadedFile, String> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| path.display().to_string(), str::to_owned);
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);

    let format = match extension.as_deref() {
        Some("csv") => FileFormat::Csv,
        Some("xlsx") => FileFormat::Xlsx,
        Some(other) => {
            return Err(format!(
                "Unsupported file type \".{other}\". Please choose an .xlsx, .csv, .docx, .pdf, or .xml file."
            ));
        }
        None => {
            return Err(
                "The selected file has no extension. Please choose an .xlsx, .csv, .docx, .pdf, or .xml file."
                    .to_owned(),
            );
        }
    };

    let file = File::open(path)
        .map_err(|error| format!("Could not open \"{}\": {error}", path.display()))?;
    let sheets = match format {
        FileFormat::Csv => {
            let sheet = parse_csv(BufReader::new(file))
                .map_err(|error| format!("Could not read \"{file_name}\": {error}"))?;
            vec![sheet]
        }
        FileFormat::Xlsx => parse_xlsx(BufReader::new(file))
            .map_err(|error| format!("Could not read \"{file_name}\": {error}"))?,
        FileFormat::Xml => {
            return Err(
                "XML files are handled by the XML loader rather than the spreadsheet loader."
                    .to_owned(),
            );
        }
    };

    Ok(LoadedFile {
        path: path.to_path_buf(),
        file_name,
        format,
        sheets,
    })
}

fn parse_csv<R: Read + Seek>(mut reader: R) -> Result<Sheet, String> {
    let delimiter = detect_delimiter(&mut reader)?;
    let mut csv_reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(reader);

    let mut raw_rows = Vec::new();
    for (index, record) in csv_reader.byte_records().enumerate() {
        let record =
            record.map_err(|error| format!("CSV error near record {}: {error}", index + 1))?;
        let row = record
            .iter()
            .enumerate()
            .map(|(column, field)| {
                let field = if index == 0 && column == 0 {
                    field.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(field)
                } else {
                    field
                };
                decode_csv_field(field)
            })
            .collect();
        raw_rows.push(row);
    }

    let sheet = Sheet::from_raw_rows("CSV".to_owned(), raw_rows, 1);
    if sheet.raw_rows.is_empty() {
        return Err("The CSV file is empty.".to_owned());
    }
    Ok(sheet)
}

fn decode_csv_field(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => {
            let (decoded, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            decoded.into_owned()
        }
    }
}

fn detect_delimiter<R: Read + Seek>(reader: &mut R) -> Result<u8, String> {
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| format!("Could not read CSV file: {error}"))?;
    let mut sample = Vec::new();
    (&mut *reader)
        .take(DELIMITER_SNIFF_BYTES)
        .read_to_end(&mut sample)
        .map_err(|error| format!("Could not read CSV file: {error}"))?;
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| format!("Could not read CSV file: {error}"))?;

    let sample = sample.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&sample);
    let first_line = sample
        .split(|byte| *byte == b'\n' || *byte == b'\r')
        .find(|line| line.iter().any(|byte| !byte.is_ascii_whitespace()))
        .unwrap_or(&[]);

    let mut best_delimiter = b',';
    let mut best_count = 0;
    for candidate in DELIMITER_CANDIDATES {
        let count = count_unquoted(first_line, candidate);
        if count > best_count {
            best_count = count;
            best_delimiter = candidate;
        }
    }
    Ok(best_delimiter)
}

fn count_unquoted(line: &[u8], delimiter: u8) -> usize {
    let mut count = 0;
    let mut in_quotes = false;
    let mut index = 0;
    while index < line.len() {
        let byte = line[index];
        if byte == b'"' {
            if in_quotes && line.get(index + 1) == Some(&b'"') {
                index += 2;
                continue;
            }
            in_quotes = !in_quotes;
        } else if !in_quotes && byte == delimiter {
            count += 1;
        }
        index += 1;
    }
    count
}

fn parse_xlsx<R: Read + Seek>(reader: R) -> Result<Vec<Sheet>, String> {
    let mut workbook =
        Xlsx::new(reader).map_err(|error| format!("Could not read Excel workbook: {error}"))?;
    let sheet_names = workbook.sheet_names();
    if sheet_names.is_empty() {
        return Err("The Excel workbook contains no sheets.".to_owned());
    }

    let mut sheets = Vec::with_capacity(sheet_names.len());
    for sheet_name in sheet_names {
        let range = workbook
            .worksheet_range(&sheet_name)
            .map_err(|error| format!("Could not read sheet \"{sheet_name}\": {error}"))?;
        let first_row = range.start().map_or(1, |(row, _)| {
            usize::try_from(row).unwrap_or(0).saturating_add(1)
        });
        let raw_rows = range
            .rows()
            .map(|row| row.iter().map(cell_to_string).collect())
            .collect();
        sheets.push(Sheet::from_raw_rows(sheet_name, raw_rows, first_row));
    }
    Ok(sheets)
}

fn trim_trailing_blank_rows(raw_rows: &mut Vec<Vec<String>>) {
    while raw_rows
        .last()
        .is_some_and(|row| row.iter().all(|cell| cell.trim().is_empty()))
    {
        raw_rows.pop();
    }
}

fn first_non_blank_row(raw_rows: &[Vec<String>]) -> Option<usize> {
    raw_rows
        .iter()
        .position(|row| row.iter().any(|cell| !cell.trim().is_empty()))
}

fn non_empty_width(row: &[String]) -> usize {
    row.iter()
        .rposition(|cell| !cell.trim().is_empty())
        .map_or(0, |index| index + 1)
}

fn table_for_header(raw_rows: &[Vec<String>], header_row: usize) -> DataTable {
    if header_row >= raw_rows.len() {
        return DataTable::default();
    }

    let relevant = &raw_rows[header_row..];
    let width = relevant
        .iter()
        .map(|row| non_empty_width(row))
        .max()
        .unwrap_or(0);
    if width == 0 {
        return DataTable::default();
    }

    let header = &relevant[0];
    let columns = (0..width)
        .map(|index| {
            let name = header
                .get(index)
                .map(|cell| cell.trim())
                .unwrap_or_default();
            if name.is_empty() {
                format!("Column {}", index + 1)
            } else {
                name.to_owned()
            }
        })
        .collect();

    let rows = relevant[1..]
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.resize(width, String::new());
            row.truncate(width);
            row
        })
        .collect();

    DataTable { columns, rows }
}

fn cell_to_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(value) => value.clone(),
        Data::Int(value) => value.to_string(),
        Data::Float(value) => format_float(*value),
        Data::Bool(value) => if *value { "TRUE" } else { "FALSE" }.to_owned(),
        Data::DateTime(value) => format_excel_datetime(value),
        Data::DateTimeIso(value) | Data::DurationIso(value) => value.clone(),
        Data::Error(value) => value.to_string(),
    }
}

fn format_float(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

fn format_excel_datetime(value: &ExcelDateTime) -> String {
    let serial = value.as_f64();
    if value.is_duration() {
        let total_millis = (serial * 86_400_000.0).round().max(0.0) as u64;
        let hours = total_millis / 3_600_000;
        let minutes = (total_millis % 3_600_000) / 60_000;
        let seconds = (total_millis % 60_000) / 1_000;
        let millis = total_millis % 1_000;
        return if millis == 0 {
            format!("{hours:02}:{minutes:02}:{seconds:02}")
        } else {
            format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
        };
    }

    let (year, month, day, hour, minute, second, millis) = value.to_ymd_hms_milli();
    let time_only = (0.0..1.0).contains(&serial);
    let has_time = hour != 0 || minute != 0 || second != 0 || millis != 0;
    let date = format!("{year:04}-{month:02}-{day:02}");
    let time = if millis == 0 {
        format!("{hour:02}:{minute:02}:{second:02}")
    } else {
        format!("{hour:02}:{minute:02}:{second:02}.{millis:03}")
    };

    if time_only {
        time
    } else if has_time {
        format!("{date} {time}")
    } else {
        date
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn csv_table(csv: &[u8]) -> DataTable {
        parse_csv(Cursor::new(csv)).unwrap().table
    }

    #[test]
    fn csv_parses_headers_and_rows() {
        let table = csv_table(b"Name,City,Age\nAlice,Berlin,30\nBob,Paris,42\n");

        assert_eq!(table.columns, ["Name", "City", "Age"]);
        assert_eq!(
            table.rows,
            [["Alice", "Berlin", "30"], ["Bob", "Paris", "42"]]
        );
    }

    #[test]
    fn csv_autodetects_semicolon_with_bom_and_quoted_commas() {
        let csv = "\u{feff}Name;Amount;Note\n\"Smith, Alice\";\"1,50\";\"a;b\"\n";
        let table = csv_table(csv.as_bytes());

        assert_eq!(table.columns, ["Name", "Amount", "Note"]);
        assert_eq!(table.rows, [["Smith, Alice", "1,50", "a;b"]]);
    }

    #[test]
    fn csv_pads_short_rows_and_adds_columns_for_wide_rows() {
        let table = csv_table(b"A,,C\n1,2\n3,4,5,6\n");

        assert_eq!(table.columns, ["A", "Column 2", "C", "Column 4"]);
        assert_eq!(table.rows, [["1", "2", "", ""], ["3", "4", "5", "6"]]);
    }

    #[test]
    fn csv_falls_back_to_windows_1252_for_non_utf8_bytes() {
        let table = csv_table(b"Name,City\nJ\xf6rg,K\xf6ln\n");

        assert_eq!(table.rows, [["Jörg", "Köln"]]);
    }

    #[test]
    fn csv_rejects_empty_files() {
        let error = parse_csv(Cursor::new(b"\n\n".as_slice())).unwrap_err();
        assert_eq!(error, "The CSV file is empty.");
    }

    #[test]
    fn csv_can_use_a_later_row_as_header() {
        let mut sheet = parse_csv(Cursor::new(
            b"Report Title\nGenerated,2026-12-17\nID,Name,Phone\nP001,Alice,555\n",
        ))
        .unwrap();

        assert!(sheet.set_header_row(2));
        assert_eq!(sheet.preamble_rows().len(), 2);
        assert_eq!(sheet.header_row_number(), 3);
        assert_eq!(sheet.first_data_row_number(), 4);
        assert_eq!(sheet.table.columns, ["ID", "Name", "Phone"]);
        assert_eq!(sheet.table.rows, [["P001", "Alice", "555"]]);
    }

    #[test]
    fn sheet_trims_trailing_blanks_and_defaults_to_first_non_blank_header() {
        let raw_rows = vec![
            vec![],
            vec![" ".to_owned(), String::new()],
            vec!["Name".to_owned(), " Value ".to_owned(), String::new()],
            vec!["Alice".to_owned(), "1".to_owned(), String::new()],
            vec![String::new(), " ".to_owned(), String::new()],
        ];
        let sheet = Sheet::from_raw_rows("Test".to_owned(), raw_rows, 7);

        assert_eq!(sheet.header_row, 2);
        assert_eq!(sheet.header_row_number(), 9);
        assert_eq!(sheet.first_data_row_number(), 10);
        assert_eq!(sheet.preamble_rows().len(), 2);
        assert_eq!(sheet.table.columns, ["Name", "Value"]);
        assert_eq!(sheet.table.rows, [["Alice", "1"]]);
    }

    #[test]
    fn sheet_can_switch_header_row_and_keeps_preamble_rows() {
        let raw_rows = vec![
            vec!["Report".to_owned()],
            vec!["Generated".to_owned(), "2026".to_owned()],
            vec!["ID".to_owned(), "Name".to_owned(), "Phone".to_owned()],
            vec!["P001".to_owned(), "Alice".to_owned(), "555".to_owned()],
        ];
        let mut sheet = Sheet::from_raw_rows("Test".to_owned(), raw_rows, 3);

        assert_eq!(sheet.header_row, 0);

        assert!(sheet.set_header_row(2));
        assert_eq!(sheet.header_row_number(), 5);
        assert_eq!(sheet.first_data_row_number(), 6);
        assert_eq!(sheet.preamble_rows().len(), 2);
        assert_eq!(sheet.table.columns, ["ID", "Name", "Phone"]);
        assert_eq!(sheet.table.rows, [["P001", "Alice", "555"]]);
    }

    #[test]
    fn rebuilding_table_restores_raw_data_after_anonymization() {
        let raw_rows = vec![
            vec!["ID".to_owned(), "Name".to_owned()],
            vec!["C001".to_owned(), "Alice".to_owned()],
        ];
        let mut sheet = Sheet::from_raw_rows("Test".to_owned(), raw_rows, 1);
        sheet.table.rows[0][1] = "C001_Name".to_owned();

        sheet.rebuild_table();

        assert_eq!(sheet.table.rows, [["C001", "Alice"]]);
    }

    #[test]
    fn formats_excel_cell_values() {
        use calamine::ExcelDateTimeType;

        assert_eq!(cell_to_string(&Data::Int(42)), "42");
        assert_eq!(cell_to_string(&Data::Float(42.0)), "42");
        assert_eq!(cell_to_string(&Data::Float(42.5)), "42.5");
        assert_eq!(cell_to_string(&Data::Float(-0.0)), "0");
        assert_eq!(cell_to_string(&Data::Bool(true)), "TRUE");
        assert_eq!(cell_to_string(&Data::Bool(false)), "FALSE");
        assert_eq!(cell_to_string(&Data::Empty), "");
        assert_eq!(
            cell_to_string(&Data::Error(calamine::CellErrorType::Div0)),
            "#DIV/0!"
        );

        let date = ExcelDateTime::new(45943.0, ExcelDateTimeType::DateTime, false);
        assert_eq!(cell_to_string(&Data::DateTime(date)), "2025-10-13");

        let datetime = ExcelDateTime::new(45943.5, ExcelDateTimeType::DateTime, false);
        assert_eq!(
            cell_to_string(&Data::DateTime(datetime)),
            "2025-10-13 12:00:00"
        );

        let time = ExcelDateTime::new(0.5, ExcelDateTimeType::DateTime, false);
        assert_eq!(cell_to_string(&Data::DateTime(time)), "12:00:00");

        let duration = ExcelDateTime::new(1.5, ExcelDateTimeType::TimeDelta, false);
        assert_eq!(cell_to_string(&Data::DateTime(duration)), "36:00:00");
    }

    #[test]
    fn loads_workbook_sheets_and_values_from_xlsx() {
        let bytes = test_xlsx_bytes();
        let path =
            std::env::temp_dir().join(format!("data_anonymizer_test_{}.xlsx", std::process::id()));
        std::fs::write(&path, bytes).unwrap();

        let loaded = load_file(&path).unwrap();
        std::fs::remove_file(&path).ok();

        assert_eq!(
            loaded.file_name,
            path.file_name().unwrap().to_str().unwrap()
        );
        assert_eq!(loaded.format, FileFormat::Xlsx);
        assert_eq!(loaded.sheets.len(), 2);

        let people = &loaded.sheets[0];
        assert_eq!(people.name, "People");
        assert_eq!(people.first_row, 1);
        assert_eq!(people.header_row, 0);
        assert_eq!(people.table.columns, ["Name", "Age", "Active"]);
        assert_eq!(
            people.table.rows,
            [["Alice", "30", "TRUE"], ["Bob", "42.5", "FALSE"]]
        );

        let empty = &loaded.sheets[1];
        assert_eq!(empty.name, "Empty");
        assert!(empty.table.is_empty());
        assert!(empty.raw_rows.is_empty());
    }

    #[test]
    fn rejects_unsupported_extensions() {
        let error = load_file(Path::new("notes.txt")).unwrap_err();
        assert!(error.contains("Unsupported file type"));
    }

    fn test_xlsx_bytes() -> Vec<u8> {
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            let files = [
                (
                    "[Content_Types].xml",
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
                ),
                (
                    "_rels/.rels",
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
                ),
                (
                    "xl/workbook.xml",
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="People" sheetId="1" r:id="rId1"/>
    <sheet name="Empty" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Name</t></is></c>
      <c r="B1" t="inlineStr"><is><t>Age</t></is></c>
      <c r="C1" t="inlineStr"><is><t>Active</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Alice</t></is></c>
      <c r="B2"><v>30</v></c>
      <c r="C2" t="b"><v>1</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>Bob</t></is></c>
      <c r="B3"><v>42.5</v></c>
      <c r="C3" t="b"><v>0</v></c>
    </row>
  </sheetData>
</worksheet>"#,
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
</worksheet>"#,
                ),
            ];

            for (name, contents) in files {
                zip.start_file(name, options).unwrap();
                zip.write_all(contents.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        buffer.into_inner()
    }
}
