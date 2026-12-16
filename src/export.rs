use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use rust_xlsxwriter::Workbook;

use crate::import::{DataTable, FileFormat, LoadedFile};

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
            if sheet.table.is_empty() {
                return Err(
                    "The current sheet is empty. Switch to a non-empty sheet or save as XLSX."
                        .to_owned(),
                );
            }
            write_csv(path, &sheet.table)
        }
        FileFormat::Xlsx => write_xlsx(path, file),
    }
}

fn write_csv(path: &Path, table: &DataTable) -> Result<(), String> {
    let file = File::create(path)
        .map_err(|error| format!("Could not create \"{}\": {error}", path.display()))?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))?;

    let mut csv_writer = csv::WriterBuilder::new().from_writer(writer);
    csv_writer
        .write_record(table.columns.iter().map(String::as_str))
        .map_err(|error| format!("Could not write \"{}\": {error}", path.display()))?;
    for row in &table.rows {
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

        for (column_index, header) in sheet.table.columns.iter().enumerate() {
            let column = u16::try_from(column_index)
                .map_err(|_| "Too many columns to export to XLSX.".to_owned())?;
            worksheet
                .write_string(0, column, header.as_str())
                .map_err(|error| format!("Could not write sheet \"{}\": {error}", sheet.name))?;
        }

        for (row_index, row) in sheet.table.rows.iter().enumerate() {
            let row_number = u32::try_from(row_index + 1)
                .map_err(|_| "Too many rows to export to XLSX.".to_owned())?;
            for (column_index, cell) in row.iter().enumerate() {
                if cell.is_empty() {
                    continue;
                }
                let column = u16::try_from(column_index)
                    .map_err(|_| "Too many columns to export to XLSX.".to_owned())?;
                worksheet
                    .write_string(row_number, column, cell.as_str())
                    .map_err(|error| {
                        format!("Could not write sheet \"{}\": {error}", sheet.name)
                    })?;
            }
        }
    }

    workbook
        .save(path)
        .map_err(|error| format!("Could not save \"{}\": {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import;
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
        LoadedFile {
            path: PathBuf::from("/tmp/source.xlsx"),
            file_name: "source.xlsx".to_owned(),
            format: FileFormat::Xlsx,
            sheets: vec![
                import::Sheet {
                    name: "Sales".to_owned(),
                    table: DataTable {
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
                    },
                },
                import::Sheet {
                    name: "Notes".to_owned(),
                    table: DataTable {
                        columns: vec!["Text".to_owned()],
                        rows: vec![vec!["Hello, \"world\"\nnext line".to_owned()]],
                    },
                },
                import::Sheet {
                    name: "Empty".to_owned(),
                    table: DataTable::default(),
                },
            ],
        }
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
}
