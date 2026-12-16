use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::import::{self, DataTable, FileFormat, LoadedFile};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(47, 109, 224);
const ROW_HEIGHT: f32 = 24.0;
const SAMPLE_ROWS_FOR_WIDTH: usize = 80;
const MIN_COLUMN_WIDTH: f32 = 84.0;
const MAX_COLUMN_WIDTH: f32 = 360.0;
const MAX_COLUMN_UNITS: usize = 60;

enum LoadState {
    Idle,
    Loading {
        file_name: String,
        receiver: Receiver<Result<LoadedFile, String>>,
    },
}

pub struct DataViewerApp {
    loaded: Option<LoadedFile>,
    selected_sheet: usize,
    load_state: LoadState,
    error: Option<String>,
    table_id: u64,
    last_dir: Option<PathBuf>,
}

impl DataViewerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(12.0, 6.0);
        });

        Self {
            loaded: None,
            selected_sheet: 0,
            load_state: LoadState::Idle,
            error: None,
            table_id: 0,
            last_dir: None,
        }
    }

    pub fn open_path(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.start_load(path, ctx);
    }

    fn start_load(&mut self, path: PathBuf, ctx: &egui::Context) {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map_or_else(|| path.display().to_string(), str::to_owned);
        let last_dir = path.parent().map(Path::to_path_buf);
        let (sender, receiver) = mpsc::channel();
        let repaint_ctx = ctx.clone();

        std::thread::spawn(move || {
            let result = import::load_file(&path);
            let _ = sender.send(result);
            repaint_ctx.request_repaint();
        });

        self.last_dir = last_dir;
        self.error = None;
        self.load_state = LoadState::Loading {
            file_name,
            receiver,
        };
    }

    fn poll_loading(&mut self) {
        let received = match &self.load_state {
            LoadState::Idle => return,
            LoadState::Loading { receiver, .. } => match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err("Loading the file failed unexpectedly.".to_owned()))
                }
            },
        };

        let Some(result) = received else {
            return;
        };
        self.load_state = LoadState::Idle;

        match result {
            Ok(file) => {
                self.loaded = Some(file);
                self.selected_sheet = 0;
                self.error = None;
                self.table_id = self.table_id.wrapping_add(1);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn choose_file(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open spreadsheet")
            .add_filter("Spreadsheets (.xlsx, .csv)", &["xlsx", "csv"])
            .add_filter("Excel workbook (.xlsx)", &["xlsx"])
            .add_filter("CSV file (.csv)", &["csv"]);
        if let Some(directory) = &self.last_dir {
            dialog = dialog.set_directory(directory);
        }

        if let Some(path) = dialog.pick_file() {
            self.start_load(path, ctx);
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .first()
                .map(|file| file.path().to_path_buf())
        });
        if let Some(path) = dropped {
            self.start_load(path, ctx);
        }
    }

    fn show_top_panel(&mut self, ui: &mut egui::Ui) {
        let mut open_requested = false;
        let mut dismiss_error = false;
        let loading_file = match &self.load_state {
            LoadState::Loading { file_name, .. } => Some(file_name.clone()),
            LoadState::Idle => None,
        };
        let error = self.error.clone();

        let frame =
            egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 8));
        egui::Panel::top("top_panel").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add(primary_button("Open file…").min_size(egui::vec2(112.0, 32.0)))
                    .clicked()
                {
                    open_requested = true;
                }
                ui.separator();
                ui.label(egui::RichText::new("Data Anonymizer").strong().size(17.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new("Supports Excel (.xlsx) and CSV (.csv)")
                            .small()
                            .weak(),
                    );
                });
            });

            if let Some(file_name) = loading_file {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Loading \"{file_name}\"…"));
                });
            }

            if let Some(error) = error {
                ui.add_space(4.0);
                let error_color = ui.visuals().error_fg_color;
                let error_frame = egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(egui::Stroke::new(1.0, error_color))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(10, 6));
                error_frame.show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Error:").color(error_color).strong());
                        ui.label(egui::RichText::new(error).color(error_color));
                        if ui.small_button("Dismiss").clicked() {
                            dismiss_error = true;
                        }
                    });
                });
            }
        });

        if dismiss_error {
            self.error = None;
        }
        if open_requested {
            let ctx = ui.ctx().clone();
            self.choose_file(&ctx);
        }
    }

    fn show_central_panel(&mut self, ui: &mut egui::Ui) {
        let mut open_requested = false;

        if self.loaded.is_none() {
            if let LoadState::Loading { file_name, .. } = &self.load_state {
                let offset = (ui.available_height() * 0.3).max(24.0);
                ui.add_space(offset);
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(format!("Loading \"{file_name}\"…")).strong());
                });
            } else {
                let offset = (ui.available_height() * 0.22).max(24.0);
                ui.add_space(offset);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("Import a spreadsheet").heading());
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "Open an Excel workbook (.xlsx) or CSV file (.csv) to inspect its columns and rows.",
                        )
                        .weak(),
                    );
                    ui.add_space(16.0);
                    if ui
                        .add(primary_button("Open file…").min_size(egui::vec2(132.0, 34.0)))
                        .clicked()
                    {
                        open_requested = true;
                    }
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("…or drag and drop a file into this window.")
                            .small()
                            .weak(),
                    );
                });
            }
        } else {
            self.show_loaded_file(ui);
        }

        if open_requested {
            let ctx = ui.ctx().clone();
            self.choose_file(&ctx);
        }
    }

    fn show_loaded_file(&mut self, ui: &mut egui::Ui) {
        let Some(file) = self.loaded.as_ref() else {
            return;
        };
        let sheet_count = file.sheets.len();
        if sheet_count == 0 {
            return;
        }
        if self.selected_sheet >= sheet_count {
            self.selected_sheet = 0;
        }

        let mut selected_sheet = self.selected_sheet;
        ui.horizontal_wrapped(|ui| {
            let file_label = ui.add(
                egui::Label::new(egui::RichText::new(&file.file_name).strong().size(16.0))
                    .truncate(),
            );
            file_label.on_hover_text(file.path.display().to_string());

            if file.format == FileFormat::Xlsx {
                ui.separator();
                if file.sheets.len() > 1 {
                    let selected_name = file
                        .sheets
                        .get(selected_sheet)
                        .map_or("", |sheet| sheet.name.as_str());
                    egui::ComboBox::from_id_salt("sheet_selector")
                        .selected_text(selected_name)
                        .show_ui(ui, |ui| {
                            for (index, sheet) in file.sheets.iter().enumerate() {
                                ui.selectable_value(&mut selected_sheet, index, &sheet.name);
                            }
                        });
                } else if let Some(sheet) = file.sheets.first() {
                    ui.label(egui::RichText::new(format!("Sheet: {}", sheet.name)).weak());
                }
            }

            if let Some(sheet) = file.sheets.get(selected_sheet) {
                ui.separator();
                if sheet.table.is_empty() {
                    ui.label(egui::RichText::new("Empty sheet").weak());
                } else {
                    ui.label(format!(
                        "{} × {}",
                        row_count_label(sheet.table.rows.len()),
                        column_count_label(sheet.table.columns.len())
                    ));
                }
            }
        });

        if selected_sheet != self.selected_sheet {
            self.selected_sheet = selected_sheet;
            self.table_id = self.table_id.wrapping_add(1);
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        let sheet = &file.sheets[selected_sheet];
        if sheet.table.is_empty() {
            let offset = (ui.available_height() * 0.2).max(24.0);
            ui.add_space(offset);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(format!("Sheet \"{}\" is empty.", sheet.name)).strong(),
                );
                ui.add_space(4.0);
                ui.label(egui::RichText::new("There are no columns or rows to display.").weak());
            });
        } else {
            show_data_table(ui, &sheet.table, self.table_id);
        }
    }

    fn show_drop_overlay(&self, ctx: &egui::Context) {
        let hovering = ctx.input(|input| !input.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }

        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("file_drop_overlay"),
        ));
        painter.rect_filled(rect, 0.0, egui::Color32::from_black_alpha(160));
        painter.rect_stroke(
            rect.shrink(14.0),
            14.0,
            egui::Stroke::new(2.0, ACCENT),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center() - egui::vec2(0.0, 12.0),
            egui::Align2::CENTER_CENTER,
            "Drop to open spreadsheet",
            egui::FontId::proportional(26.0),
            egui::Color32::WHITE,
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 22.0),
            egui::Align2::CENTER_CENTER,
            "Excel (.xlsx) and CSV (.csv)",
            egui::FontId::proportional(15.0),
            egui::Color32::from_gray(210),
        );
    }
}

impl eframe::App for DataViewerApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_loading();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_dropped_files(&ctx);
        self.show_top_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            self.show_central_panel(ui);
        });
        self.show_drop_overlay(&ctx);
    }
}

fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(text.to_owned())
            .strong()
            .color(egui::Color32::WHITE),
    )
    .fill(ACCENT)
    .corner_radius(6.0)
}

fn show_data_table(ui: &mut egui::Ui, table: &DataTable, table_id: u64) {
    let row_number_width = row_number_column_width(table.rows.len());
    let column_widths: Vec<f32> = table
        .columns
        .iter()
        .enumerate()
        .map(|(column_index, header)| estimate_column_width(header, &table.rows, column_index))
        .collect();

    egui::ScrollArea::horizontal()
        .id_salt(("data_table_hscroll", table_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut builder = TableBuilder::new(ui)
                .id_salt(("data_table", table_id))
                .striped(true)
                .resizable(true)
                .auto_shrink([true, false])
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(row_number_width).resizable(false));

            for &width in &column_widths {
                builder = builder.column(
                    Column::initial(width)
                        .at_least(64.0)
                        .clip(true)
                        .resizable(true),
                );
            }

            builder
                .header(30.0, |mut header| {
                    header.col(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new("#").strong()).truncate());
                    });
                    for column_name in &table.columns {
                        header.col(|ui| {
                            let response = ui.add(
                                egui::Label::new(egui::RichText::new(column_name).strong())
                                    .truncate(),
                            );
                            response.on_hover_text(column_name.as_str());
                        });
                    }
                })
                .body(|body| {
                    body.rows(ROW_HEIGHT, table.rows.len(), |mut row| {
                        let row_index = row.index();
                        row.col(|ui| {
                            ui.label(egui::RichText::new((row_index + 1).to_string()).weak());
                        });
                        for (column_index, cell) in table.rows[row_index].iter().enumerate() {
                            let column_width = column_widths
                                .get(column_index)
                                .copied()
                                .unwrap_or(MAX_COLUMN_WIDTH);
                            row.col(|ui| {
                                let needs_tooltip = cell.contains(['\n', '\r'])
                                    || estimated_text_width(cell) > (column_width - 12.0).max(0.0);
                                let display = single_line_cell(cell);
                                let response = ui.add(egui::Label::new(display).truncate());
                                if needs_tooltip {
                                    response.on_hover_text(cell.as_str());
                                }
                            });
                        }
                    });
                });
        });
}

fn row_count_label(count: usize) -> String {
    format!("{count} {}", if count == 1 { "row" } else { "rows" })
}

fn column_count_label(count: usize) -> String {
    format!("{count} {}", if count == 1 { "column" } else { "columns" })
}

fn row_number_column_width(row_count: usize) -> f32 {
    let digits = row_count.max(1).to_string().len();
    (digits as f32 * 8.0 + 24.0).clamp(48.0, 88.0)
}

fn estimate_column_width(header: &str, rows: &[Vec<String>], column_index: usize) -> f32 {
    let mut width = estimated_text_width(header);
    for row in rows.iter().take(SAMPLE_ROWS_FOR_WIDTH) {
        if let Some(cell) = row.get(column_index) {
            width = width.max(estimated_text_width(cell));
        }
    }
    width.clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH)
}

fn estimated_text_width(text: &str) -> f32 {
    display_units(text) as f32 * 7.6 + 26.0
}

fn display_units(text: &str) -> usize {
    let mut units = 0;
    for character in text.chars() {
        units += if character.is_ascii() { 1 } else { 2 };
        if units >= MAX_COLUMN_UNITS {
            break;
        }
    }
    units
}

fn single_line_cell(cell: &str) -> String {
    if !cell.contains(['\n', '\r']) {
        return cell.to_owned();
    }

    let mut display = String::with_capacity(cell.len());
    let mut chars = cell.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                display.push(' ');
            }
            '\n' => display.push(' '),
            _ => display.push(character),
        }
    }
    display
}
