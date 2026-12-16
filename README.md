# Data Anonymizer

A small Rust desktop application that imports Excel workbooks (`.xlsx`) and CSV files (`.csv`), displays their column names and rows in a scrollable table, and can anonymize selected columns.

## Features

- Open files with the **Open file…** button, by drag and drop, or by passing a path on the command line.
- Excel workbooks: every sheet is loaded and can be selected from a sheet picker.
- CSV files: comma, semicolon, and tab delimiters are detected automatically. UTF-8 is preferred, with a Windows-1252 fallback for legacy files.
- Values are normalized into a uniform table: the first non-blank row provides the column names, blank header cells become `Column N`, short rows are padded, and extra cells add new columns.
- Excel numeric, boolean, error, date, and time values are formatted for display.
- Large files load on a background thread; the table is virtualized and supports vertical and horizontal scrolling with resizable columns.
- Long or multi-line cell values show their full text in a tooltip.
- Invalid or unsupported files display an inline error message.

## Anonymization

The anonymization controls are shown whenever a file is loaded and apply to the current sheet of a multi-sheet workbook.

1. Edit the **Search terms** field (comma-separated). The default terms are:
   `name, address, phone, email, mobile, birth, passport, iban, credit card, ssn`.
   Terms are matched case-insensitively as substrings of column headers. The configured list is persisted between restarts.
2. Click **Mark matching columns**. Matching columns get a checked header checkbox and their header is highlighted. You can manually check or uncheck columns afterwards.
3. Click **Anonymize marked columns**.

Anonymization rules:

- **Column 1** (the first data column, not the `#` row-number column) is never anonymized and cannot be marked. It supplies the prefix for every other column.
- Non-empty cells in marked columns are replaced with:
  `{Column 1 value}_{Column header}` — for example, with Column 1 = `C001` and header `Phone`, the cell becomes `C001_Phone`.
- Empty cells stay empty.
- If Column 1 is empty for a row, the replacement is the column header alone (for example, `Phone`).
- Header names and Column 1 values are left unchanged, so running anonymization again produces the same result.

Additional controls:

- **Reset** restores the originally loaded data for all sheets and clears all marks.
- **Save as…** exports an anonymized copy after at least one sheet has been anonymized. XLSX export keeps all sheets; CSV export writes the current sheet. Exported files contain displayed values only (formulas, styles, and formatting are not preserved).
- Marks are remembered per sheet while switching between sheets. Loading a new file clears marks and anonymization state.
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
