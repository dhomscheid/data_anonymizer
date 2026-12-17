# Data Anonymizer

A small Rust desktop application that imports Excel workbooks (`.xlsx`) and CSV files (`.csv`), displays their column names and rows in a scrollable table, and can anonymize selected columns.

## Features

- Open files with the **Open file…** button, by drag and drop, or by passing a path on the command line.
- Excel workbooks: every sheet is loaded and can be selected from a sheet picker.
- CSV files: comma, semicolon, and tab delimiters are detected automatically. UTF-8 is preferred, with a Windows-1252 fallback for legacy files.
- Each sheet derives its table from a selectable header row (default: the first non-blank row). Rows above the header stay visible above the table and are included in exports, but are never anonymized. Blank header cells become `Column N`, short rows are padded, and extra cells add new columns.
- Table row numbers show the original spreadsheet/CSV row numbers.
- Excel numeric, boolean, error, date, and time values are formatted for display.
- Large files load on a background thread; the table is virtualized and supports vertical and horizontal scrolling with resizable columns.
- Long or multi-line cell values show their full text in a tooltip.
- Invalid or unsupported files display an inline error message.

## Anonymization

The anonymization controls are shown whenever a file is loaded. Header-row selection applies to the current sheet; marking and anonymization work across the whole workbook.

1. Select the **Header row** for the active sheet (per sheet). The control uses original row numbers and shows a live preview of the selected row's cells. Click **Apply header row** to rebuild the sheet from the original data using that row as the column names.
   - The default is the first non-blank row.
   - Rows above the selected header stay visible above the table and are included in exports, but are never anonymized.
   - Changing the header row rebuilds only that sheet from the original data and clears that sheet's marks and anonymized status.
   - Changing a sheet's header row after anonymizing restores that sheet's original values.
2. Select the **Primary key** for the active sheet (per sheet). The control lists the sheet's columns with checkboxes and defaults to **Column 1**.
   - Multiple columns can be selected to form a composite primary key.
   - At least one primary key column is required.
   - Primary key columns are marked with a **PK** badge in the table header, can never be anonymized, and are excluded from matching and manual marking. Selecting a column as a primary key removes any existing anonymization mark from it.
   - If a sheet's header row is changed, its primary key is reset to Column 1.
   - Changing a sheet's primary key after that sheet was anonymized restores the sheet from the original data and clears its marks and anonymized status.
3. Edit the **Search terms** field (comma-separated). The default terms are:
   `name, address, phone, email, mobile, birth, passport, iban, credit card, ssn`.
   Terms are matched case-insensitively as substrings of column headers. The configured list is persisted between restarts.
4. Click **Mark matching columns**. Every sheet is checked using its own selected header row and primary key; existing marks on all sheets are cleared first. Matching columns get a checked header checkbox and their header is highlighted. You can manually check or uncheck non-primary-key columns on the current sheet afterwards.
5. Click **Anonymize marked columns**. All sheets with marked columns are anonymized in one step.

Anonymization rules:

- Primary key columns are never anonymized and cannot be marked. Their values supply the prefix for anonymized cells in the same row.
- For a single primary key (default: Column 1), a cell becomes `{Primary key value}_{Column header}` — for example, with Column 1 = `C001` and header `Phone`, the cell becomes `C001_Phone`.
- For a composite primary key, the primary key values are joined with `_` in table column order. With `Sales Invoice No.` = `INV-1001`, `Line No.` = `2`, and header `Customer Name`, the cell becomes `INV-1001_2_Customer Name`.
- Empty cells stay empty.
- Empty primary key parts are skipped; if all primary key parts are empty for a row, the replacement is the column header alone (for example, `Phone`).
- If Column 1 is not selected as a primary key, it can be marked and anonymized like any other non-primary-key column.
- Rows above the selected header row are never changed.
- Header names and primary key values are left unchanged, so running anonymization again produces the same result.

Additional controls:

- **Reset** restores the originally loaded data for all sheets and clears all marks and anonymized status, while keeping the selected header rows and primary keys.
- **Save as…** exports an anonymized copy after at least one sheet has been anonymized. XLSX export keeps all sheets, including rows above the selected header row at their original row positions; CSV export writes the current sheet, including rows above its header. Exported files contain displayed values only (formulas, styles, and formatting are not preserved).
- Each sheet remembers its own marks, header row, and primary keys while switching between sheets. Loading a new file resets header-row selections, marks, and primary keys to Column 1.
- On Linux the terms are stored in `~/.config/data_anonymizer/terms.txt` (or `$XDG_CONFIG_HOME/data_anonymizer/terms.txt`), on Windows in `%APPDATA%\data_anonymizer\terms.txt`, and on macOS in `~/Library/Application Support/data_anonymizer/terms.txt`.

## Run

All Rust commands run inside the `rust-dev` Distrobox container:

```bash
distrobox enter rust-dev -- cargo run
```

Open a file directly on startup:

```bash
distrobox enter rust-dev -- cargo run -- /path/to/file.xlsx
distrobox enter rust-dev -- cargo run -- /path/to/file.csv
```

## Test

```bash
distrobox enter rust-dev -- cargo test
```

## Linux runtime notes

The application uses the Wayland or X11 backend of `eframe` and the desktop's file chooser through `xdg-desktop-portal` (via `rfd`).

- Wayland works with the standard `rust-dev` container.
- For X11/XWayland, the container needs the X11 client libraries used by `winit`: `libxcursor`, `libxi`, `libxrandr`, `libxcomposite`, `libxdamage`, `libxfixes`, `libxrender`, and `libxkbcommon-x11`.
