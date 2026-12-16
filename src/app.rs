use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::anonymize;
use crate::export;
use crate::import::{self, DataTable, FileFormat, LoadedFile};
use crate::settings;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(47, 109, 224);
const ROW_HEIGHT: f32 = 24.0;
const SAMPLE_ROWS_FOR_WIDTH: usize = 80;
const MIN_COLUMN_WIDTH: f32 = 84.0;
const MAX_COLUMN_WIDTH: f32 = 360.0;
const MAX_COLUMN_UNITS: usize = 60;
const CHECKBOX_EXTRA_WIDTH: f32 = 26.0;

enum LoadState {
    Idle,
    Loading {
        file_name: String,
        receiver: Receiver<Result<LoadedFile, String>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnonymizeAction {
    MarkMatching,
    AnonymizeMarked,
    SaveAs,
    Reset,
}

struct AnonymizationPanel<'a> {
    terms_input: &'a mut String,
    table: &'a DataTable,
    marked_columns: &'a [bool],
    sheet_anonymized: bool,
    notice: Option<&'a str>,
    can_reset: bool,
    can_save: bool,
}

pub struct DataViewerApp {
    loaded: Option<LoadedFile>,
    original_tables: Vec<DataTable>,
    selected_sheet: usize,
    marked_columns: Vec<Vec<bool>>,
    anonymized_sheets: Vec<bool>,
    terms_input: String,
    load_state: LoadState,
    error: Option<String>,
    notice: Option<String>,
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
            original_tables: Vec::new(),
            selected_sheet: 0,
            marked_columns: Vec::new(),
            anonymized_sheets: Vec::new(),
            terms_input: settings::load_terms(),
            load_state: LoadState::Idle,
            error: None,
            notice: None,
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
        let last_dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf);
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
                self.original_tables = file
                    .sheets
                    .iter()
                    .map(|sheet| sheet.table.clone())
                    .collect();
                self.marked_columns = file
                    .sheets
                    .iter()
                    .map(|sheet| vec![false; sheet.table.columns.len()])
                    .collect();
                self.anonymized_sheets = vec![false; file.sheets.len()];
                self.loaded = Some(file);
                self.selected_sheet = 0;
                self.error = None;
                self.notice = None;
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
        if self
            .loaded
            .as_ref()
            .is_none_or(|file| file.sheets.is_empty())
        {
            return;
        }

        let mut selected_sheet = self.selected_sheet;
        {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            if selected_sheet >= file.sheets.len() {
                selected_sheet = 0;
            }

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
        }

        if selected_sheet != self.selected_sheet {
            self.selected_sheet = selected_sheet;
            self.notice = None;
            self.table_id = self.table_id.wrapping_add(1);
        }

        ui.add_space(6.0);

        let can_save = self.anonymized_sheets.iter().any(|&value| value);
        let can_reset = can_save
            || self
                .marked_columns
                .iter()
                .any(|marks| marks.iter().any(|&mark| mark));
        let sheet_anonymized = self
            .anonymized_sheets
            .get(self.selected_sheet)
            .copied()
            .unwrap_or(false);

        let (action, terms_changed) = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            let Some(sheet) = file.sheets.get(self.selected_sheet) else {
                return;
            };
            let marked = self
                .marked_columns
                .get(self.selected_sheet)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            show_anonymization_controls(
                ui,
                AnonymizationPanel {
                    terms_input: &mut self.terms_input,
                    table: &sheet.table,
                    marked_columns: marked,
                    sheet_anonymized,
                    notice: self.notice.as_deref(),
                    can_reset,
                    can_save,
                },
            )
        };

        if terms_changed {
            self.notice = None;
        }

        if let Some(action) = action {
            self.apply_action(action, self.selected_sheet);
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

        let marks_changed = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            let Some(sheet) = file.sheets.get(self.selected_sheet) else {
                return;
            };

            if sheet.table.is_empty() {
                let offset = (ui.available_height() * 0.2).max(24.0);
                ui.add_space(offset);
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(format!("Sheet \"{}\" is empty.", sheet.name)).strong(),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("There are no columns or rows to display.").weak(),
                    );
                });
                false
            } else {
                let Some(marked) = self.marked_columns.get_mut(self.selected_sheet) else {
                    return;
                };
                show_data_table(ui, &sheet.table, marked, self.table_id)
            }
        };

        if marks_changed {
            self.notice = None;
        }
    }

    fn apply_action(&mut self, action: AnonymizeAction, selected_sheet: usize) {
        match action {
            AnonymizeAction::MarkMatching => self.mark_matching_columns(selected_sheet),
            AnonymizeAction::AnonymizeMarked => self.anonymize_marked_columns(selected_sheet),
            AnonymizeAction::SaveAs => self.save_copy_as(selected_sheet),
            AnonymizeAction::Reset => self.reset_loaded_data(),
        }
    }

    fn mark_matching_columns(&mut self, selected_sheet: usize) {
        self.error = None;

        let terms = anonymize::parse_terms(&self.terms_input);
        if terms.is_empty() {
            self.notice = Some("Enter at least one search term to mark columns.".to_owned());
            return;
        }

        if let Err(error) = settings::save_terms(&self.terms_input) {
            self.error = Some(error);
        }

        let matches = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            file.sheets
                .get(selected_sheet)
                .map(|sheet| anonymize::matching_columns(&sheet.table.columns, &terms))
                .unwrap_or_default()
        };

        if let Some(marks) = self.marked_columns.get_mut(selected_sheet) {
            marks.fill(false);
            for index in &matches {
                if let Some(mark) = marks.get_mut(*index) {
                    *mark = true;
                }
            }
        }

        self.notice = Some(match matches.len() {
            0 => "No matching columns found for the current terms.".to_owned(),
            1 => "Marked 1 matching column.".to_owned(),
            count => format!("Marked {count} matching columns."),
        });
    }

    fn anonymize_marked_columns(&mut self, selected_sheet: usize) {
        self.error = None;

        let marked: Vec<usize> = self
            .marked_columns
            .get(selected_sheet)
            .map(|marks| {
                marks
                    .iter()
                    .enumerate()
                    .filter_map(|(index, &mark)| mark.then_some(index))
                    .collect()
            })
            .unwrap_or_default();
        if marked.is_empty() {
            self.notice = Some("Mark at least one column before anonymizing.".to_owned());
            return;
        }

        let outcome = {
            let Some(file) = self.loaded.as_mut() else {
                return;
            };
            let Some(sheet) = file.sheets.get_mut(selected_sheet) else {
                return;
            };
            anonymize::anonymize_table(&mut sheet.table, &marked)
        };

        if outcome.cells == 0 {
            self.notice = Some("The marked columns contain no non-empty cells.".to_owned());
            return;
        }

        if let Some(flag) = self.anonymized_sheets.get_mut(selected_sheet) {
            *flag = true;
        }
        self.table_id = self.table_id.wrapping_add(1);
        self.notice = Some(format!(
            "Anonymized {} {} ({} non-empty {}).",
            outcome.columns,
            if outcome.columns == 1 {
                "column"
            } else {
                "columns"
            },
            outcome.cells,
            if outcome.cells == 1 { "cell" } else { "cells" }
        ));
    }

    fn reset_loaded_data(&mut self) {
        self.error = None;

        {
            let original_tables = &self.original_tables;
            if let Some(file) = self.loaded.as_mut()
                && file.sheets.len() == original_tables.len()
            {
                for (sheet, original) in file.sheets.iter_mut().zip(original_tables) {
                    sheet.table = original.clone();
                }
            }
        }

        for marks in &mut self.marked_columns {
            marks.fill(false);
        }
        self.anonymized_sheets.fill(false);

        self.notice = Some("Restored originally loaded data and cleared all marks.".to_owned());
        self.table_id = self.table_id.wrapping_add(1);
    }

    fn save_copy_as(&mut self, selected_sheet: usize) {
        self.error = None;

        let (chosen_path, fallback_format) = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            let dialog = rfd::FileDialog::new()
                .set_title("Save anonymized copy")
                .set_file_name(export::default_save_file_name(file));
            let mut dialog = match file.format {
                FileFormat::Csv => dialog
                    .add_filter("CSV file (.csv)", &["csv"])
                    .add_filter("Excel workbook (.xlsx)", &["xlsx"]),
                FileFormat::Xlsx => dialog
                    .add_filter("Excel workbook (.xlsx)", &["xlsx"])
                    .add_filter("CSV file (.csv)", &["csv"]),
            };
            if let Some(directory) = file
                .path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                dialog = dialog.set_directory(directory);
            }
            let Some(path) = dialog.save_file() else {
                return;
            };
            (path, file.format)
        };

        let (path, format) = match export::resolve_export_target(&chosen_path, fallback_format) {
            Ok(target) => target,
            Err(error) => {
                self.error = Some(error);
                self.notice = None;
                return;
            }
        };

        let result = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            export::save_copy(&path, format, file, selected_sheet)
        };

        match result {
            Ok(()) => {
                self.notice = Some(format!("Saved anonymized copy to \"{}\".", path.display()));
            }
            Err(error) => {
                self.error = Some(error);
                self.notice = None;
            }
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

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = settings::save_terms(&self.terms_input);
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

fn show_anonymization_controls(
    ui: &mut egui::Ui,
    panel: AnonymizationPanel<'_>,
) -> (Option<AnonymizeAction>, bool) {
    let AnonymizationPanel {
        terms_input,
        table,
        marked_columns,
        sheet_anonymized,
        notice,
        can_reset,
        can_save,
    } = panel;
    let mut action = None;
    let mut terms_changed = false;

    let marked_count = marked_columns.iter().filter(|&&mark| mark).count();
    let has_columns = !table.columns.is_empty();
    let has_rows = !table.rows.is_empty();

    let frame = egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8));

    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Search terms").strong());
            let response = ui.add(
                egui::TextEdit::singleline(terms_input)
                    .hint_text("name, address, phone, ...")
                    .desired_width(ui.available_width()),
            );
            terms_changed = response.changed();
        });
        ui.label(
            egui::RichText::new(
                "Comma-separated terms. Matching is case-insensitive against column headers; Column 1 is never anonymized.",
            )
            .small()
            .weak(),
        );
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            let mark_button = ui.add_enabled(has_columns, egui::Button::new("Mark matching columns"));
            let mark_button = if has_columns {
                mark_button.on_hover_text(
                    "Select matching columns for the current sheet (replaces existing marks).",
                )
            } else {
                mark_button.on_disabled_hover_text("This sheet has no columns.")
            };
            if mark_button.clicked() {
                action = Some(AnonymizeAction::MarkMatching);
            }

            let anonymize_enabled = marked_count > 0 && has_rows;
            let anonymize_button =
                ui.add_enabled(anonymize_enabled, primary_button("Anonymize marked columns"));
            let anonymize_button = if anonymize_enabled {
                anonymize_button.on_hover_text("Replace the cells in marked columns.")
            } else if marked_count == 0 {
                anonymize_button.on_disabled_hover_text("Mark at least one column first.")
            } else {
                anonymize_button.on_disabled_hover_text("This sheet has no data rows.")
            };
            if anonymize_button.clicked() {
                action = Some(AnonymizeAction::AnonymizeMarked);
            }

            let save_button = ui.add_enabled(can_save, egui::Button::new("Save as…"));
            let save_button = if can_save {
                save_button.on_hover_text("Save an anonymized copy as .xlsx or .csv.")
            } else {
                save_button.on_disabled_hover_text("Anonymize at least one sheet before saving.")
            };
            if save_button.clicked() {
                action = Some(AnonymizeAction::SaveAs);
            }

            let reset_button = ui.add_enabled(can_reset, egui::Button::new("Reset"));
            let reset_button = if can_reset {
                reset_button.on_hover_text("Restore the originally loaded data and clear all marks.")
            } else {
                reset_button.on_disabled_hover_text("Nothing to reset.")
            };
            if reset_button.clicked() {
                action = Some(AnonymizeAction::Reset);
            }

            ui.separator();
            if marked_count == 0 {
                ui.label(egui::RichText::new("No columns marked").weak());
            } else {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {} marked",
                        marked_count,
                        if marked_count == 1 {
                            "column"
                        } else {
                            "columns"
                        }
                    ))
                    .strong(),
                );
            }
            if sheet_anonymized {
                ui.separator();
                ui.label(egui::RichText::new("Anonymized").color(ACCENT).strong());
            }
        });

        if let Some(notice) = notice {
            ui.add_space(2.0);
            ui.add(egui::Label::new(egui::RichText::new(notice).small()).wrap());
        }
    });

    (action, terms_changed)
}

fn show_data_table(
    ui: &mut egui::Ui,
    table: &DataTable,
    marked_columns: &mut [bool],
    table_id: u64,
) -> bool {
    let row_number_width = row_number_column_width(table.rows.len());
    let column_widths: Vec<f32> = table
        .columns
        .iter()
        .enumerate()
        .map(|(column_index, header)| estimate_column_width(header, &table.rows, column_index))
        .collect();
    let mut marks_changed = false;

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
                    for (column_index, column_name) in table.columns.iter().enumerate() {
                        header.col(|ui| {
                            if column_index == 0 {
                                let mut locked = false;
                                ui.add_enabled(false, egui::Checkbox::without_text(&mut locked))
                                    .on_disabled_hover_text(
                                        "Column 1 is used as the anonymization prefix and cannot be anonymized.",
                                    );
                                let response = ui.add(
                                    egui::Label::new(egui::RichText::new(column_name).strong())
                                        .truncate(),
                                );
                                response.on_hover_text(column_name.as_str());
                                return;
                            }

                            let (is_marked, toggled) =
                                if let Some(mark) = marked_columns.get_mut(column_index) {
                                    let response =
                                        ui.add(egui::Checkbox::without_text(mark));
                                    (*mark, response.changed())
                                } else {
                                    (false, false)
                                };
                            if toggled {
                                marks_changed = true;
                            }

                            let label = if is_marked {
                                egui::RichText::new(column_name).strong().color(ACCENT)
                            } else {
                                egui::RichText::new(column_name).strong()
                            };
                            let response =
                                ui.add(egui::Label::new(label).truncate());
                            let tooltip = if is_marked {
                                format!("{column_name}\nMarked for anonymization")
                            } else {
                                column_name.clone()
                            };
                            response.on_hover_text(tooltip);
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

    marks_changed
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
    let mut width = estimated_text_width(header) + CHECKBOX_EXTRA_WIDTH;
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
