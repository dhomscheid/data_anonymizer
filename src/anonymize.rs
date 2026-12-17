use crate::import::DataTable;

pub const DEFAULT_TERMS: &str =
    "name, address, phone, email, mobile, birth, passport, iban, credit card, ssn";

const REPLACEMENT_SEPARATOR: char = '_';

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnonymizeOutcome {
    pub columns: usize,
    pub cells: usize,
}

pub fn parse_terms(input: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for part in input.split([',', '\n', '\r']) {
        let term = part.trim();
        if term.is_empty() {
            continue;
        }
        let normalized = term.to_lowercase();
        if !terms.contains(&normalized) {
            terms.push(normalized);
        }
    }
    terms
}

pub fn matching_columns(columns: &[String], terms: &[String]) -> Vec<usize> {
    columns
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(index, header)| {
            let header = header.to_lowercase();
            let matches = terms
                .iter()
                .any(|term| !term.is_empty() && header.contains(term.as_str()));
            matches.then_some(index)
        })
        .collect()
}

pub fn matching_marks(columns_per_sheet: &[&[String]], terms: &[String]) -> Vec<Vec<bool>> {
    columns_per_sheet
        .iter()
        .map(|columns| {
            let mut marks = vec![false; columns.len()];
            for index in matching_columns(columns, terms) {
                if let Some(mark) = marks.get_mut(index) {
                    *mark = true;
                }
            }
            marks
        })
        .collect()
}

pub fn anonymize_table(table: &mut DataTable, marked_columns: &[usize]) -> AnonymizeOutcome {
    let mut indices: Vec<usize> = marked_columns
        .iter()
        .copied()
        .filter(|&index| index > 0 && index < table.columns.len())
        .collect();
    indices.sort_unstable();
    indices.dedup();

    if indices.is_empty() {
        return AnonymizeOutcome::default();
    }

    let targets: Vec<(usize, String)> = indices
        .into_iter()
        .map(|index| (index, table.columns[index].clone()))
        .collect();

    let mut cells = 0;
    for row in &mut table.rows {
        let prefix = row
            .first()
            .map(|cell| cell.trim().to_owned())
            .unwrap_or_default();
        for (index, header) in &targets {
            let Some(cell) = row.get_mut(*index) else {
                continue;
            };
            if cell.trim().is_empty() {
                continue;
            }
            *cell = if prefix.is_empty() {
                header.clone()
            } else {
                format!("{prefix}{REPLACEMENT_SEPARATOR}{header}")
            };
            cells += 1;
        }
    }

    AnonymizeOutcome {
        columns: targets.len(),
        cells,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(columns: &[&str], rows: &[&[&str]]) -> DataTable {
        DataTable {
            columns: columns.iter().map(|value| (*value).to_owned()).collect(),
            rows: rows
                .iter()
                .map(|row| row.iter().map(|value| (*value).to_owned()).collect())
                .collect(),
        }
    }

    #[test]
    fn parses_terms_and_skips_blanks_and_duplicates() {
        let terms = parse_terms(" Name, address\nname,, Phone , ADDRESS \r\n");
        assert_eq!(terms, ["name", "address", "phone"]);
    }

    #[test]
    fn matches_headers_case_insensitively_and_skips_column_one() {
        let columns = [
            "Name".to_owned(),
            "First Name".to_owned(),
            "Contact Phone".to_owned(),
            "City".to_owned(),
            "Backup E-Mail Address".to_owned(),
        ];
        let terms = parse_terms("name, phone, e-mail, address");

        assert_eq!(matching_columns(&columns, &terms), [1, 2, 4]);
    }

    #[test]
    fn matching_returns_nothing_for_empty_terms_or_no_matches() {
        let columns = ["ID".to_owned(), "Department".to_owned()];
        assert!(matching_columns(&columns, &[]).is_empty());
        assert!(matching_columns(&columns, &parse_terms("phone")).is_empty());
    }

    #[test]
    fn matching_marks_checks_every_sheet_and_resets_existing_marks() {
        let people = ["ID", "Name", "Phone", "City"].map(str::to_owned);
        let companies = ["Code", "Company Name", "Email", "Address"].map(str::to_owned);
        let empty: [String; 0] = [];
        let sheets: [&[String]; 3] = [&people, &companies, &empty];

        let marks = matching_marks(&sheets, &parse_terms("name, phone, email, address"));

        assert_eq!(
            marks,
            [
                vec![false, true, true, false],
                vec![false, true, true, true],
                Vec::<bool>::new(),
            ]
        );
    }

    #[test]
    fn anonymizes_marked_columns_with_column_one_and_header() {
        let mut data = table(
            &["ID", "First Name", "Phone", "Notes"],
            &[
                &["C001", "Alice", "555-0100", "Keep me"],
                &["C002", "Bob", "555-0101", "Keep me too"],
            ],
        );

        let outcome = anonymize_table(&mut data, &[1, 2]);

        assert_eq!(
            outcome,
            AnonymizeOutcome {
                columns: 2,
                cells: 4
            }
        );
        assert_eq!(data.columns, ["ID", "First Name", "Phone", "Notes"]);
        assert_eq!(
            data.rows,
            [
                ["C001", "C001_First Name", "C001_Phone", "Keep me"],
                ["C002", "C002_First Name", "C002_Phone", "Keep me too"]
            ]
        );
    }

    #[test]
    fn leaves_empty_cells_empty_and_uses_header_when_column_one_is_empty() {
        let mut data = table(
            &["ID", "Name", "Phone"],
            &[
                &["C001", "", "555-0100"],
                &["", "Alice", "555-0101"],
                &["   ", "Bob", ""],
            ],
        );

        let outcome = anonymize_table(&mut data, &[1, 2]);

        assert_eq!(
            outcome,
            AnonymizeOutcome {
                columns: 2,
                cells: 4
            }
        );
        assert_eq!(
            data.rows,
            [
                ["C001", "", "C001_Phone"],
                ["", "Name", "Phone"],
                ["   ", "Name", ""]
            ]
        );
    }

    #[test]
    fn ignores_column_one_and_invalid_indices() {
        let mut data = table(&["ID", "Name"], &[&["C001", "Alice"]]);

        let outcome = anonymize_table(&mut data, &[0, 0, 1, 1, 99]);

        assert_eq!(
            outcome,
            AnonymizeOutcome {
                columns: 1,
                cells: 1
            }
        );
        assert_eq!(data.rows, [["C001", "C001_Name"]]);
    }

    #[test]
    fn anonymization_is_idempotent() {
        let mut data = table(&["ID", "Phone"], &[&["C001", "555-0100"]]);

        let first = anonymize_table(&mut data, &[1]);
        let after_first = data.rows.clone();
        let second = anonymize_table(&mut data, &[1]);

        assert_eq!(first.cells, 1);
        assert_eq!(second.cells, 1);
        assert_eq!(data.rows, after_first);
        assert_eq!(data.rows, [["C001", "C001_Phone"]]);
    }

    #[test]
    fn handles_unicode_headers_and_values() {
        let mut data = table(&["Kennung", "Straße"], &[&["München-7", "Hauptstraße 1"]]);
        let terms = parse_terms("straße");
        let matches = matching_columns(&data.columns, &terms);

        assert_eq!(matches, [1]);
        anonymize_table(&mut data, &matches);

        assert_eq!(data.rows, [["München-7", "München-7_Straße"]]);
    }
}
