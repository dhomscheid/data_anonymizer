# Data Anonymizer

A small Rust desktop application that imports Excel workbooks (`.xlsx`) and CSV files (`.csv`) and displays their column names and rows in a scrollable table.

## Features

- Open files with the **Open file…** button, by drag and drop, or by passing a path on the command line.
- Excel workbooks: every sheet is loaded and can be selected from a sheet picker.
- CSV files: comma, semicolon, and tab delimiters are detected automatically. UTF-8 is preferred, with a Windows-1252 fallback for legacy files.
- Values are normalized into a uniform table: the first non-blank row provides the column names, blank header cells become `Column N`, short rows are padded, and extra cells add new columns.
- Excel numeric, boolean, error, date, and time values are formatted for display.
- Large files load on a background thread; the table is virtualized and supports vertical and horizontal scrolling with resizable columns.
- Long or multi-line cell values show their full text in a tooltip.
- Invalid or unsupported files display an inline error message.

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
