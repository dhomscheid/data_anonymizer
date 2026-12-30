# Data Anonymizer

A small Rust desktop application that imports Excel workbooks (`.xlsx`), CSV files (`.csv`), Word documents (`.docx`), PDF files (`.pdf`), and XML files (`.xml`), displays their data, and anonymizes selected spreadsheet columns or document content. The package also builds a companion terminal executable, `data_anonymizer_cli`, for headless anonymization and keyword/replacement management.

## Features

- Open files with the **Open file…** button, by drag and drop, or by passing a path on the command line.
- A separate console-only executable `data_anonymizer_cli` anonymizes files without starting the GUI and manages the saved keyword lists and replacement value from Linux and Windows terminals.
- Excel workbooks and CSV files are shown as scrollable tables; Word documents (`.docx`), PDF files (`.pdf`), and XML files (`.xml`, Document mode) are shown as a structured document preview with a suggestions panel. XML files can also be opened in a table-like mode.
- XML files let you choose between **Table mode** (repeated XML records mapped to rows and columns, using the spreadsheet workflow) and **Document mode** (element text, attribute values, and optional comments scanned with the shared tag/keyword workflow).
- Legacy Word documents (`.doc`) are rejected with a message asking you to save the file as `.docx` first.
- Scanned or image-only PDFs are rejected with a clear message; **OCR is not supported currently** and is planned for a later patch.
- Excel workbooks: every sheet is loaded and can be selected from a sheet picker.
- CSV files: comma, semicolon, and tab delimiters are detected automatically. UTF-8 is preferred, with a Windows-1252 fallback for legacy files.
- Each sheet derives its table from a selectable header row (default: the first non-blank row). Rows above the header stay visible above the table and are included in exports, but are never anonymized. Blank header cells become `Column N`, short rows are padded, and extra cells add new columns.
- Table row numbers show the original spreadsheet/CSV row numbers.
- Excel numeric, boolean, error, date, and time values are formatted for display.
- Large files load on a background thread; the table is virtualized and supports vertical and horizontal scrolling with resizable columns.
- Long or multi-line cell values show their full text in a tooltip.
- Invalid or unsupported files display an inline error message.

## Anonymization

![Animated demo: open example_small.csv, mark columns matching the search terms, anonymize the marked columns using the primary key prefix, and save an anonymized copy](assets/gifs/anonymization.gif)

*Demo: mark matching columns, anonymize them, and save an anonymized copy.*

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

## Word documents (.docx)

![Animated demo: open a Word document, scan for terms, reject and re-accept suggestions, and export an anonymized .docx copy](assets/gifs/word-documents.gif)

*Demo: scan a Word document, review its suggestions, and export the anonymized copy.*

Word documents use their own search-term list and replacement setting, separate from the spreadsheet terms. The same document search-term list and replacement value are shared with PDF files. The document body, tables, headers, footers, footnotes, endnotes, and comments are all scanned and editable.

1. Open a `.docx` file. The preview lists each document part in reading order, with tables and comments shown in place.
2. Edit the **Document search terms** list (one term per line):
   - Plain words and phrases match whole words case-insensitively, for example `John Doe`.
   - Tags match literally anywhere they occur, case-insensitively; supported tag shapes are `[NAME]`, `{{name}}`, and `<name>`.
   - Lines starting with `#` are ignored. Duplicate terms are ignored.
   - An optional per-term replacement can be given with `term => replacement`, for example `Example GmbH => [ORGANIZATION]`.
3. Edit the global **Replacement value** (default `[REDACTED]`). It is used for terms without an override and for manually marked text.
4. Click **Scan document** to search the document. Suggestions are listed in the right-hand panel and applied inline in the preview:
   - Every suggestion is accepted by default. Uncheck **Apply** (or use **Reject all**) to reject a suggestion; rejected matches remain unchanged in the document and are highlighted differently in the preview.
   - **Accept all** re-enables every suggestion.
   - **Clear suggestions** removes all automatic and manual suggestions.
5. To mark text manually, select it in the document preview and click **Mark selected text**. Manual marks are added as accepted suggestions and are kept when the document is scanned again; automatic matches that overlap a manual mark are skipped.
6. Click **Export anonymized .docx…** to write a copy with all accepted suggestions applied. The original file is never overwritten.
   - Only text runs affected by accepted suggestions are rewritten; original formatting, styles, images, headers, footers, footnotes, comments, and other package contents are preserved.
   - Replacements that cross Word's internal text runs are applied correctly, and accepted/rejected suggestions can be mixed in the same paragraph.
   - The default file name is `<original name>_anonymized.docx`.

Word settings are stored alongside the spreadsheet terms as `word_terms.txt` and `word_replacement.txt` in the same configuration folder (`~/.config/data_anonymizer/` on Linux, `%APPDATA%\data_anonymizer\` on Windows, `~/Library/Application Support/data_anonymizer/` on macOS). The same files are used for PDF files.

## PDF documents (.pdf)

![Animated demo: open a PDF document, scan text and metadata, review suggestions, and export an anonymized .pdf copy](assets/gifs/pdf-documents.gif)

*Demo: scan a PDF, accept the suggestions, and export the anonymized copy.*

PDF files use the same document workflow, **Document search terms**, replacement value, suggestions panel, manual marking, and inline preview as Word documents. The search terms and replacement value are shared with Word documents.

The following PDF content is scanned and editable:

- Text on every page, including text in tables, headers, and footers as extracted from the page content.
- Comments and annotations (`/Contents` text, for example sticky notes and markup annotations).
- Document metadata: PDF Info dictionary entries (author, title, subject, keywords, creator, producer, and dates) and XMP metadata text fields.
- AcroForm text and choice field values, including their default values. When a field value is changed, its old appearance stream is removed and `NeedAppearances` is set so the viewer rebuilds it.

Steps:

1. Open a `.pdf` file. The preview lists each page as `Page N` blocks, followed by **Comments & annotations**, **Document metadata**, and **Form fields** parts when present.
2. Edit the shared **Document search terms** list and **Replacement value** as for Word documents, click **Scan document**, accept or reject suggestions, and optionally select text in the preview and click **Mark selected text**.
3. Click **Export anonymized .pdf…** to write a copy with all accepted suggestions applied. The original file is never overwritten; the default file name is `<original name>_anonymized.pdf`.

Export behavior and limitations:

- Matched original text is removed from the page content streams, so it cannot be copied or extracted from the exported PDF. Accepted replacements are drawn at the original position using the standard Helvetica font (WinAnsi characters) and are fitted horizontally into the original span when needed.
- Page layout, images, vector graphics, and unaffected text remain intact. Because PDF is fixed-layout, text is not reflowed: replacement text can have a different font or width from the original, and spacing around a replacement can differ.
- Changes to annotations, metadata, and form fields are written directly into the exported PDF. For modified form fields and FreeText annotations, old appearance streams are removed so the original content is not retained.
- **Scanned/image-only PDFs are not supported yet: OCR is not supported currently and is planned for a later patch.** PDFs containing invisible text (for example an OCR text layer) are rejected as well.
- Encrypted/password-protected PDFs, PDFs with XFA forms, PDFs with text inside embedded Form XObjects, and PDFs whose fonts cannot be decoded reliably are rejected with an explanatory error rather than risk leaving sensitive text unanonymized.

## XML files (.xml)

When an XML file is opened, the app asks you to choose one of two modes:

### Table mode (Excel-style)

![Animated demo: choose XML Table mode, mark matching columns, anonymize the repeated records, and export an anonymized .xml copy](assets/gifs/xml-table-mode.gif)

*Demo: choose Table mode, mark matching columns, anonymize the records, and save the anonymized XML copy.*

- The app detects elements that repeat as siblings (for example `InvoiceHeader` and `InvoiceLine` elements) and shows each repeated record path as a selectable sheet-like **record group**. If no repeated sibling elements are found, Table mode is disabled and Document mode remains available.
- Direct attributes and leaf child elements of each record become columns. Namespace declarations (`xmlns`, `xmlns:*`) are excluded. Nested leaf fields are shown with their path, for example `Address/Street`, and repeated child elements get numbered columns such as `Phone (2)`. Attribute columns are prefixed with `@`.
- Table mode shares the spreadsheet **Search terms** (`terms.txt`) and uses the same **Mark matching columns**, primary key (including composite keys), **Anonymize marked columns**, **Reset**, and **Save as…** workflow. The first column is the default primary key, so choose a different primary key if the first column should itself be anonymized.
- `Mark matching columns` checks every detected record group; matching is case-insensitive against the column headers.
- Export writes `<name>_anonymized.xml` and only rewrites cell values that changed. The XML declaration, namespaces and prefixes, element structure, whitespace/formatting, comments, processing instructions, and untouched values are preserved. Replacement text is escaped for XML text or attribute context as appropriate.

### Document mode (tags and keywords)

![Animated demo: choose XML Document mode, add a search term, scan element text, attributes, and XML comments, and export an anonymized .xml copy](assets/gifs/xml-document-mode.gif)

*Demo: choose Document mode, add a search term, scan the XML content and comments, and export the anonymized copy.*

- Document mode uses the shared Word/PDF **Document search terms** (`word_terms.txt`) and **Replacement value** (`word_replacement.txt`). It scans element text content (including CDATA), non-namespace attribute values, and XML comments.
- XML comments are shown in a separate **Comments** section. The **Include XML comments** checkbox is enabled by default; when unchecked, comments are hidden from the preview, excluded from scanning, and left unchanged in the exported file.
- The preview shows each block with an XPath-like location such as `/Invoices/Invoice[2]/CustomerName` or `/Invoices/Invoice[1]/@email`. Suggestions, **Accept all** / **Reject all**, **Mark selected text**, and the global replacement value work the same way as for Word and PDF files.
- Export writes `<name>_anonymized.xml` and only rewrites targeted text nodes, attribute values, or comments. XML declarations, namespaces/prefixes, formatting/whitespace, comments, processing instructions, and CDATA sections are preserved except for the changed values. Replacements are XML-escaped, edited CDATA values remain CDATA, and comment replacements are made safe for XML comment syntax.
- Element and attribute names are never renamed, because renaming tags would change the XML schema for consumers of the file.

### XML encoding and limitations

- UTF-8 (with or without a BOM), UTF-16 with a BOM, and other encodings recognized by the XML declaration (for example `windows-1252`) are supported. The original encoding and BOM are preserved on export.
- Malformed XML, DTD declarations (`<!DOCTYPE ...>`), unknown entity references, and files whose declared encoding cannot be decoded are rejected with an explanatory error. DTD-defined or external entities are not resolved.
- XML files with only empty elements may have no table groups or document blocks to anonymize.
- The original XML file is never overwritten.
- For large tabular XML files, prefer Table mode; Document mode shows every text, attribute, and comment block in the preview and suggestions UI.
- Example XML files are included in `src/example/example_xml_customers.xml` and `src/example/example_xml_sales_invoices.xml`.

## Terminal CLI (`data_anonymizer_cli`)

The package builds two executables from the same anonymization core:

- `data_anonymizer` (`.exe` on Windows): the desktop GUI.
- `data_anonymizer_cli` (`.exe` on Windows): the console-only terminal interface. It does not initialize `eframe` or open a window, so it can be used headlessly on Linux and from PowerShell/Command Prompt on Windows.

Build both binaries:

```bash
# Linux inside the rust-dev container
distrobox enter rust-dev -- cargo build --release --bins

# Windows (PowerShell or Command Prompt with Rust installed)
cargo build --release --bins
```

The executables are written to `target/release/` on Linux and `target\release\` on Windows (`data_anonymizer_cli.exe`). The examples below use `data_anonymizer_cli`; on Windows use `.\data_anonymizer_cli.exe` in PowerShell (or `data_anonymizer_cli.exe` in Command Prompt).

### Anonymizing a file

The anonymization invocation uses flags:

```text
data_anonymizer_cli --input <FILE> [--output <FILE>] [options]
```

Linux examples:

```bash
data_anonymizer_cli --input customers.xlsx --output customers_safe.xlsx
data_anonymizer_cli --input invoices.csv --terms "name, phone, email" --output invoices_safe.csv
data_anonymizer_cli --input invoices.xml --xml-mode table --terms "name, phone" --output invoices_safe.xml
data_anonymizer_cli --input customers.xml --xml-mode document --exclude-comments --output customers_safe.xml
data_anonymizer_cli --input letter.docx --terms "[NAME]" --terms "John Doe => [PERSON]" --replacement "[REDACTED]" --dry-run
data_anonymizer_cli --input report.xlsx --header-row 3 --primary-key "Invoice No." --primary-key "Line No." --output report_safe.xlsx
```

Windows PowerShell examples:

```powershell
.\data_anonymizer_cli.exe --input customers.xlsx --output customers_safe.xlsx
.\data_anonymizer_cli.exe --input invoices.xml --xml-mode table --terms "name, phone" --output invoices_safe.xml
.\data_anonymizer_cli.exe --input customers.xml --xml-mode document --exclude-comments --output customers_safe.xml
.\data_anonymizer_cli.exe --input letter.docx --dry-run
```

Options and behavior:

- **`-i`, `--input <FILE>`:** required input file (`.xlsx`, `.csv`, `.docx`, `.pdf`, or `.xml`).
- **`-o`, `--output <FILE>`:** output path. If omitted, the output is written next to the input as `<input>_anonymized.<ext>`. If an extension is omitted for document/XML inputs, the matching extension is appended; table inputs support `.xlsx` and `.csv` (XML Table mode supports `.xml` only).
- **`--force`:** overwrite an existing output file. The input file is never overwritten; an output path referring to the input file is rejected even with `--force`.
- **`--dry-run`:** load the file, apply the configured mapping in memory, print what would be anonymized and the would-be output path, and write nothing.
- **`--terms <TEXT>`:** one-off search terms for this run; repeat the flag to provide more. For tables, terms are comma/newline-separated. For document modes, each occurrence is one term or one `Term => Replacement` line. One-off terms replace the saved list for this run without modifying the saved settings.
- **`--terms-file <FILE>`:** read one-off search terms from a file for this run. Works with both table and document term syntax and does not modify saved settings.
- **`--replacement <TEXT>`:** one-off document replacement value for `.docx`, `.pdf`, and XML Document mode. Defaults to the saved document replacement value.
- **`--primary-key <COLUMN>`:** primary-key column header for table inputs; repeat the flag for a composite key. Defaults to the first column. The override applies to every sheet/record group and fails with an error if the column is missing or ambiguous in a sheet.
- **`--header-row <ROW>`:** 1-based original spreadsheet/CSV header row number, applied to every non-empty sheet. Defaults to the first non-blank row. Not valid for XML or document inputs.
- **`--xml-mode table|document`:** required for `.xml` input. Table mode reuses the spreadsheet workflow; Document mode reuses the shared tag/keyword workflow.
- **`--exclude-comments`:** XML Document mode only. Leaves XML comments unchanged and excludes them from scanning. XML comments are included by default; XML Table mode leaves comments untouched.

Mode behavior and exit codes:

- **Table modes** (`.xlsx`, `.csv`, XML Table): matching columns across all sheets/record groups are anonymized using the same `{primary key}_{column header}` rule as the GUI. There is no interactive column selection, rejection, or manual marking. CSV output is only supported for single-sheet workbooks; use `.xlsx` output for multi-sheet workbooks.
- **Document modes** (`.docx`, `.pdf`, XML Document): every automatically matched suggestion is applied, matching the GUI default where all suggestions are accepted. There is no interactive accept/reject or manual marking in the CLI. If no matches are found, no output is written and the command exits with an error.
- `--dry-run` still reports `0` matches as a dry-run summary and exits successfully.
- Normal summaries and messages go to standard output; errors go to standard error with exit code `1`. Invalid command-line syntax is reported by the argument parser with exit code `2`.

### Managing keyword lists and replacement value

These helper commands modify the same configuration files used by the GUI:

```text
data_anonymizer_cli terms list [--list spreadsheet|document]
data_anonymizer_cli terms add --list <spreadsheet|document> <TERM>...
data_anonymizer_cli terms add --list <spreadsheet|document> --file <FILE>
data_anonymizer_cli terms set --list <spreadsheet|document> <TERM>...
data_anonymizer_cli terms set --list <spreadsheet|document> --file <FILE>
data_anonymizer_cli terms remove --list <spreadsheet|document> <TERM>...
data_anonymizer_cli terms reset --list <spreadsheet|document>

data_anonymizer_cli replacement get
data_anonymizer_cli replacement set "<VALUE>"
data_anonymizer_cli replacement reset
```

Examples:

```bash
data_anonymizer_cli terms add --list spreadsheet "customer id, phone"
data_anonymizer_cli terms add --list document "Jane Roe => [PERSON]"
data_anonymizer_cli terms set --list document --file my_terms.txt
data_anonymizer_cli terms remove --list spreadsheet "phone"
data_anonymizer_cli terms reset --list spreadsheet
data_anonymizer_cli replacement set "[REDACTED]"
```

- `--list spreadsheet` manages the list shared by Excel, CSV, and XML Table mode (`terms.txt`).
- `--list document` manages the list shared by Word, PDF, and XML Document mode (`word_terms.txt`). Document terms support the existing `Term => Replacement` per-term override syntax and `#` comment lines.
- `terms add` appends terms, skipping duplicates case-insensitively; `terms set` replaces the list; `terms remove` deletes matching terms; `terms reset` restores the built-in defaults.
- `terms list` without `--list` prints both lists; with `--list` it prints only the requested list.
- The settings are stored in the same user configuration folder as the GUI: `~/.config/data_anonymizer/` on Linux, `%APPDATA%\data_anonymizer\` on Windows, and `~/Library/Application Support/data_anonymizer/` on macOS.
- **Close the GUI before changing terms or the replacement value from the CLI.** The GUI saves its in-memory settings when it exits and could otherwise overwrite CLI changes made while it was open.

## Run

All Rust commands run inside the `rust-dev` Distrobox container:

```bash
distrobox enter rust-dev -- cargo run
```

`cargo run` uses the GUI as the default binary (`default-run = "data_anonymizer"`). Open a file directly on startup:

```bash
distrobox enter rust-dev -- cargo run -- /path/to/file.xlsx
distrobox enter rust-dev -- cargo run -- /path/to/file.csv
distrobox enter rust-dev -- cargo run -- /path/to/document.docx
distrobox enter rust-dev -- cargo run -- /path/to/document.pdf
distrobox enter rust-dev -- cargo run -- /path/to/data.xml
```

Run the CLI binary inside the container:

```bash
distrobox enter rust-dev -- cargo run --bin data_anonymizer_cli -- --help
distrobox enter rust-dev -- cargo run --bin data_anonymizer_cli -- --input /path/to/file.csv --output /path/to/file_safe.csv
```

## Test

```bash
distrobox enter rust-dev -- cargo test
```

## Linux runtime notes

The application uses the Wayland or X11 backend of `eframe` and the desktop's file chooser through `xdg-desktop-portal` (via `rfd`).

- Wayland works with the standard `rust-dev` container.
- For X11/XWayland, the container needs the X11 client libraries used by `winit`: `libxcursor`, `libxi`, `libxrandr`, `libxcomposite`, `libxdamage`, `libxfixes`, `libxrender`, and `libxkbcommon-x11`.
