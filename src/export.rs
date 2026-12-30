use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use rust_xlsxwriter::{Workbook, Worksheet};

use crate::import::{FileFormat, LoadedFile, Sheet};

pub fn default_save_file_name(file: &LoadedFile) -> String {
    let stem = file
        .path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&file.file_name);
    format!("{stem}_anonymized.{}", file.format.extension())
}

pub fn resolve_export_target(
    path: &Path,
    fallback_format: FileFormat,
) -> Result<(PathBuf, FileFormat), String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| !extension.is_empty());

    if fallback_format == FileFormat::Xml {
        return match extension.as_deref() {
            Some("xml") => Ok((path.to_path_buf(), FileFormat::Xml)),
            Some(other) => Err(format!(
                "Unsupported save format \".{other}\". Please save XML files as .xml."
            )),
            None => {
                let mut path = path.to_path_buf();
                path.set_extension("xml");
                Ok((path, FileFormat::Xml))
            }
        };
    }

    match extension.as_deref() {
        Some("csv") => Ok((path.to_path_buf(), FileFormat::Csv)),
        Some("xlsx") => Ok((path.to_path_buf(), FileFormat::Xlsx)),
        Some(other) => Err(format!(
            "Unsupported save format \".{other}\". Please choose an .xlsx or .csv file."
        )),
        None => {
            let mut path = path.to_path_buf();
            path.set_extension(fallback_format.extension());
            Ok((path, fallback_format))
        }
    }
}

pub fn save_copy(
    path: &Path,
    format: FileFormat,
    file: &LoadedFile,
    selected_sheet: usize,
) -> Result<(), String> {
    match format {
        FileFormat::Csv => {
            let sheet = file
                .sheets
                .get(selected_sheet)
                .ok_or_else(|| "Could not find the current sheet to export.".to_owned())?;
            if sheet.raw_rows.is_empty() {
                return Err(
                    "The current sheet is empty. Switch to a non-empty sheet or save as XLSX."
                        .to_owned(),
                );
            }
            write_csv(path, sheet)
        }
        FileFormat::Xlsx => write_xlsx(path, file),
        FileFormat::Xml => Err("XML exports are handled by the XML exporter.".to_owned()),
    }
}

fn write_csv(path: &Path, sheet: &Sheet) -> Result<(), String> {
    let file = File::create(path)
        .map_err(|error| format!("Could not create \"{}\": {error}", path.display()))?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))?;

    let mut csv_writer = csv::WriterBuilder::new().from_writer(writer);
    for row in sheet.preamble_rows() {
        csv_writer
            .write_record(row.iter().map(String::as_str))
            .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))?;
    }
    if !sheet.table.columns.is_empty() {
        csv_writer
            .write_record(sheet.table.columns.iter().map(String::as_str))
            .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))?;
    }
    for row in &sheet.table.rows {
        csv_writer
            .write_record(row.iter().map(String::as_str))
            .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))?;
    }
    csv_writer
        .flush()
        .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))
}

fn write_xlsx(path: &Path, file: &LoadedFile) -> Result<(), String> {
    let mut workbook = Workbook::new();

    for sheet in &file.sheets {
        let worksheet = workbook.add_worksheet();
        if !sheet.name.is_empty() {
            worksheet
                .set_name(sheet.name.as_str())
                .map_err(|error| format!("Could not write sheet \"{}\": {error}", sheet.name))?;
        }

        let base_row = sheet.first_row.saturating_sub(1);
        for (raw_index, row) in sheet.preamble_rows().iter().enumerate() {
            let row_number = xlsx_row_number(base_row.saturating_add(raw_index))?;
            write_xlsx_row(worksheet, row_number, row, &sheet.name)?;
        }

        let header_row_number = xlsx_row_number(base_row.saturating_add(sheet.header_row))?;
        if !sheet.table.columns.is_empty() {
            write_xlsx_row(
                worksheet,
                header_row_number,
                &sheet.table.columns,
                &sheet.name,
            )?;
        }

        let first_data_row = header_row_number as usize + 1;
        for (row_index, row) in sheet.table.rows.iter().enumerate() {
            let row_number = xlsx_row_number(first_data_row.saturating_add(row_index))?;
            write_xlsx_row(worksheet, row_number, row, &sheet.name)?;
        }
    }

    workbook
        .save(path)
        .map_err(|error| format!("Could not save \"{}\": {error}", path.display()))
}

fn xlsx_row_number(zero_based_row: usize) -> Result<u32, String> {
    u32::try_from(zero_based_row).map_err(|_| "Too many rows to export to XLSX.".to_owned())
}

fn write_xlsx_row(
    worksheet: &mut Worksheet,
    row_number: u32,
    cells: &[String],
    sheet_name: &str,
) -> Result<(), String> {
    for (column_index, cell) in cells.iter().enumerate() {
        if cell.is_empty() {
            continue;
        }
        let column = u16::try_from(column_index)
            .map_err(|_| "Too many columns to export to XLSX.".to_owned())?;
        worksheet
            .write_string(row_number, column, cell.as_str())
            .map_err(|error| format!("Could not write sheet \"{sheet_name}\": {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{self, DataTable};
    use std::fs;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "data_anonymizer_export_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    fn sample_loaded_file() -> LoadedFile {
        let sales_table = DataTable {
            columns: vec![
                "ID".to_owned(),
                "Customer Name".to_owned(),
                "Phone".to_owned(),
            ],
            rows: vec![
                vec![
                    "C001".to_owned(),
                    "C001_Customer Name".to_owned(),
                    "C001_Phone".to_owned(),
                ],
                vec![
                    "C002".to_owned(),
                    "C002_Customer Name".to_owned(),
                    "C002_Phone".to_owned(),
                ],
            ],
        };
        let sales_raw_rows = vec![
            sales_table.columns.clone(),
            sales_table.rows[0].clone(),
            sales_table.rows[1].clone(),
        ];
        let notes_table = DataTable {
            columns: vec!["Text".to_owned()],
            rows: vec![vec!["Hello, \"world\"\nnext line".to_owned()]],
        };
        let notes_raw_rows = vec![notes_table.columns.clone(), notes_table.rows[0].clone()];

        LoadedFile {
            path: PathBuf::from("/tmp/source.xlsx"),
            file_name: "source.xlsx".to_owned(),
            format: FileFormat::Xlsx,
            sheets: vec![
                Sheet {
                    name: "Sales".to_owned(),
                    raw_rows: sales_raw_rows,
                    first_row: 1,
                    header_row: 0,
                    table: sales_table,
                },
                Sheet {
                    name: "Notes".to_owned(),
                    raw_rows: notes_raw_rows,
                    first_row: 1,
                    header_row: 0,
                    table: notes_table,
                },
                Sheet {
                    name: "Empty".to_owned(),
                    raw_rows: Vec::new(),
                    first_row: 1,
                    header_row: 0,
                    table: DataTable::default(),
                },
            ],
        }
    }

    fn preamble_sheet(first_row: usize) -> Sheet {
        let raw_rows = vec![
            vec!["Report Title".to_owned(), String::new(), String::new()],
            vec![
                "Generated".to_owned(),
                "2026-12-17".to_owned(),
                String::new(),
            ],
            vec!["ID".to_owned(), "Name".to_owned(), "Phone".to_owned()],
            vec!["P001".to_owned(), "Alice".to_owned(), "555".to_owned()],
        ];
        let mut sheet = Sheet::from_raw_rows("Report".to_owned(), raw_rows, first_row);
        assert!(sheet.set_header_row(2));
        sheet
    }

    #[test]
    fn resolves_export_targets() {
        let (path, format) =
            resolve_export_target(Path::new("/tmp/output.CSV"), FileFormat::Xlsx).unwrap();
        assert_eq!(path, PathBuf::from("/tmp/output.CSV"));
        assert_eq!(format, FileFormat::Csv);

        let (path, format) =
            resolve_export_target(Path::new("/tmp/output"), FileFormat::Xlsx).unwrap();
        assert_eq!(path, PathBuf::from("/tmp/output.xlsx"));
        assert_eq!(format, FileFormat::Xlsx);

        let error =
            resolve_export_target(Path::new("/tmp/output.txt"), FileFormat::Csv).unwrap_err();
        assert!(error.contains("Unsupported save format"));

        assert_eq!(
            resolve_export_target(Path::new("/tmp/output"), FileFormat::Xml).unwrap(),
            (PathBuf::from("/tmp/output.xml"), FileFormat::Xml)
        );
        let error =
            resolve_export_target(Path::new("/tmp/output.xlsx"), FileFormat::Xml).unwrap_err();
        assert!(error.contains("Please save XML files as .xml"));
    }

    #[test]
    fn default_name_uses_original_stem_and_format() {
        let file = sample_loaded_file();
        assert_eq!(default_save_file_name(&file), "source_anonymized.xlsx");
    }

    #[test]
    fn csv_export_rejects_empty_sheet() {
        let file = sample_loaded_file();
        let path = temp_path("empty.csv");

        let error = save_copy(&path, FileFormat::Csv, &file, 2).unwrap_err();

        assert!(error.contains("current sheet is empty"));
        assert!(!path.exists());
    }

    #[test]
    fn csv_export_round_trips_current_sheet() {
        let file = sample_loaded_file();
        let path = temp_path("roundtrip.csv");

        save_copy(&path, FileFormat::Csv, &file, 0).unwrap();
        let loaded = import::load_file(&path).unwrap();
        fs::remove_file(&path).ok();

        assert_eq!(loaded.sheets.len(), 1);
        assert_eq!(loaded.sheets[0].table, file.sheets[0].table);
    }

    #[test]
    fn csv_export_preserves_quotes_and_newlines() {
        let file = sample_loaded_file();
        let path = temp_path("quotes.csv");

        save_copy(&path, FileFormat::Csv, &file, 1).unwrap();
        let loaded = import::load_file(&path).unwrap();
        fs::remove_file(&path).ok();

        assert_eq!(loaded.sheets[0].table, file.sheets[1].table);
    }

    #[test]
    fn xlsx_export_round_trips_all_sheets() {
        let file = sample_loaded_file();
        let path = temp_path("roundtrip.xlsx");

        save_copy(&path, FileFormat::Xlsx, &file, 0).unwrap();
        let loaded = import::load_file(&path).unwrap();
        fs::remove_file(&path).ok();

        assert_eq!(loaded.sheets.len(), file.sheets.len());
        for (actual, expected) in loaded.sheets.iter().zip(&file.sheets) {
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.table, expected.table);
        }
    }

    #[test]
    fn csv_export_includes_rows_above_header() {
        let sheet = preamble_sheet(1);
        let file = LoadedFile {
            path: PathBuf::from("/tmp/report.csv"),
            file_name: "report.csv".to_owned(),
            format: FileFormat::Csv,
            sheets: vec![sheet],
        };
        let path = temp_path("preamble.csv");

        save_copy(&path, FileFormat::Csv, &file, 0).unwrap();
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).ok();
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap();

        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(bytes);
        let records: Vec<Vec<String>> = reader
            .records()
            .map(|record| {
                record
                    .unwrap()
                    .iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect();

        assert_eq!(
            records,
            [
                ["Report Title", "", ""],
                ["Generated", "2026-12-17", ""],
                ["ID", "Name", "Phone"],
                ["P001", "Alice", "555"],
            ]
        );
    }

    #[test]
    fn xlsx_export_includes_preamble_and_preserves_row_positions() {
        let sheet = preamble_sheet(3);
        let expected_raw_rows = sheet.raw_rows.clone();
        let file = LoadedFile {
            path: PathBuf::from("/tmp/report.xlsx"),
            file_name: "report.xlsx".to_owned(),
            format: FileFormat::Xlsx,
            sheets: vec![sheet],
        };
        let path = temp_path("preamble.xlsx");

        save_copy(&path, FileFormat::Xlsx, &file, 0).unwrap();
        let loaded = import::load_file(&path).unwrap();
        fs::remove_file(&path).ok();

        assert_eq!(loaded.sheets.len(), 1);
        assert_eq!(loaded.sheets[0].first_row, 3);
        assert_eq!(loaded.sheets[0].raw_rows, expected_raw_rows);
    }
}
