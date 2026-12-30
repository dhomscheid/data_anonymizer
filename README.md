# Data Anonymizer

A small Rust desktop application that imports Excel workbooks (`.xlsx`), CSV files (`.csv`), Word documents (`.docx`), PDF files (`.pdf`), and XML files (`.xml`), displays their data, and anonymizes selected spreadsheet columns or document content.

## Features

- Open files with the **Open file…** button, by drag and drop, or by passing a path on the command line.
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

- The app detects elements that repeat as siblings (for example `InvoiceHeader` and `InvoiceLine` elements) and shows each repeated record path as a selectable sheet-like **record group**. If no repeated sibling elements are found, Table mode is disabled and Document mode remains available.
- Direct attributes and leaf child elements of each record become columns. Namespace declarations (`xmlns`, `xmlns:*`) are excluded. Nested leaf fields are shown with their path, for example `Address/Street`, and repeated child elements get numbered columns such as `Phone (2)`. Attribute columns are prefixed with `@`.
- Table mode shares the spreadsheet **Search terms** (`terms.txt`) and uses the same **Mark matching columns**, primary key (including composite keys), **Anonymize marked columns**, **Reset**, and **Save as…** workflow. The first column is the default primary key, so choose a different primary key if the first column should itself be anonymized.
- `Mark matching columns` checks every detected record group; matching is case-insensitive against the column headers.
- Export writes `<name>_anonymized.xml` and only rewrites cell values that changed. The XML declaration, namespaces and prefixes, element structure, whitespace/formatting, comments, processing instructions, and untouched values are preserved. Replacement text is escaped for XML text or attribute context as appropriate.

### Document mode (tags and keywords)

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

## Run

All Rust commands run inside the `rust-dev` Distrobox container:

```bash
distrobox enter rust-dev -- cargo run
```

Open a file directly on startup:

```bash
distrobox enter rust-dev -- cargo run -- /path/to/file.xlsx
distrobox enter rust-dev -- cargo run -- /path/to/file.csv
distrobox enter rust-dev -- cargo run -- /path/to/document.docx
distrobox enter rust-dev -- cargo run -- /path/to/document.pdf
distrobox enter rust-dev -- cargo run -- /path/to/data.xml
```

## Test

```bash
distrobox enter rust-dev -- cargo test
```

## Linux runtime notes

The application uses the Wayland or X11 backend of `eframe` and the desktop's file chooser through `xdg-desktop-portal` (via `rfd`).

- Wayland works with the standard `rust-dev` container.
- For X11/XWayland, the container needs the X11 client libraries used by `winit`: `libxcursor`, `libxi`, `libxrandr`, `libxcomposite`, `libxdamage`, `libxfixes`, `libxrender`, and `libxkbcommon-x11`.
