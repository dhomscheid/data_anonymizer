use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::document_ui::DocumentSession;
use data_anonymizer::anonymize;
use data_anonymizer::document::{self, LoadedContent};
use data_anonymizer::export;
use data_anonymizer::import::{DataTable, FileFormat, LoadedFile, Sheet};
use data_anonymizer::settings;
use data_anonymizer::xml::{self, XmlDocument};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(47, 109, 224);
const ROW_HEIGHT: f32 = 24.0;
const SAMPLE_ROWS_FOR_WIDTH: usize = 80;
const MIN_COLUMN_WIDTH: f32 = 84.0;
const MAX_COLUMN_WIDTH: f32 = 360.0;
const MAX_COLUMN_UNITS: usize = 60;
const CHECKBOX_EXTRA_WIDTH: f32 = 26.0;
const PK_BADGE_EXTRA_WIDTH: f32 = 28.0;

enum LoadState {
    Idle,
    Loading {
        file_name: String,
        receiver: Receiver<Result<LoadedContent, String>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnonymizeAction {
    MarkMatching,
    AnonymizeMarked,
    SaveAs,
    Reset,
    ApplyHeaderRow(usize),
}

struct AnonymizationPanel<'a> {
    terms_input: &'a mut String,
    header_row_draft: &'a mut Option<usize>,
    sheet: &'a Sheet,
    marked_columns: &'a mut [bool],
    primary_key_columns: &'a mut [bool],
    total_marked_columns: usize,
    marked_sheet_count: usize,
    sheet_anonymized: bool,
    anonymized_sheet_count: usize,
    notice: Option<&'a str>,
    can_reset: bool,
    can_save: bool,
    has_any_columns: bool,
    can_anonymize: bool,
    is_xml: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmlMode {
    Table,
    Document,
}

pub struct DataViewerApp {
    loaded: Option<LoadedFile>,
    document_session: Option<DocumentSession>,
    xml_choice: Option<XmlDocument>,
    xml_table: Option<XmlDocument>,
    selected_sheet: usize,
    marked_columns: Vec<Vec<bool>>,
    primary_key_columns: Vec<Vec<bool>>,
    anonymized_sheets: Vec<bool>,
    terms_input: String,
    header_row_draft: Option<usize>,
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
            document_session: None,
            xml_choice: None,
            xml_table: None,
            selected_sheet: 0,
            marked_columns: Vec::new(),
            primary_key_columns: Vec::new(),
            anonymized_sheets: Vec::new(),
            terms_input: settings::load_terms(),
            header_row_draft: None,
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
            let result = document::load_content(&path);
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
            Ok(LoadedContent::Spreadsheet(file)) => {
                self.show_table_file(file, None);
            }
            Ok(LoadedContent::Word(word_document)) => {
                self.show_document_session(DocumentSession::new_word(
                    word_document,
                    settings::load_word_terms(),
                    settings::load_word_replacement(),
                ));
            }
            Ok(LoadedContent::Pdf(pdf_document)) => {
                self.show_document_session(DocumentSession::new_pdf(
                    pdf_document,
                    settings::load_word_terms(),
                    settings::load_word_replacement(),
                ));
            }
            Ok(LoadedContent::Xml(document)) => {
                self.show_xml_mode_choice(document);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn show_table_file(&mut self, file: LoadedFile, xml_table: Option<XmlDocument>) {
        self.marked_columns = file
            .sheets
            .iter()
            .map(|sheet| vec![false; sheet.table.columns.len()])
            .collect();
        self.primary_key_columns = file
            .sheets
            .iter()
            .map(|sheet| default_primary_key(sheet.table.columns.len()))
            .collect();
        self.anonymized_sheets = vec![false; file.sheets.len()];
        self.document_session = None;
        self.xml_choice = None;
        self.xml_table = xml_table;
        self.loaded = Some(file);
        self.selected_sheet = 0;
        self.header_row_draft = None;
        self.error = None;
        self.notice = None;
        self.table_id = self.table_id.wrapping_add(1);
    }

    fn show_xml_mode_choice(&mut self, document: XmlDocument) {
        self.loaded = None;
        self.document_session = None;
        self.xml_table = None;
        self.marked_columns.clear();
        self.primary_key_columns.clear();
        self.anonymized_sheets.clear();
        self.selected_sheet = 0;
        self.header_row_draft = None;
        self.xml_choice = Some(document);
        self.error = None;
        self.notice = None;
        self.table_id = self.table_id.wrapping_add(1);
    }

    fn choose_xml_mode(&mut self, mode: XmlMode) {
        let Some(document) = self.xml_choice.take() else {
            return;
        };
        match mode {
            XmlMode::Table => {
                let file = document.to_loaded_file();
                self.show_table_file(file, Some(document));
            }
            XmlMode::Document => {
                self.show_document_session(DocumentSession::new_xml(
                    document,
                    settings::load_word_terms(),
                    settings::load_word_replacement(),
                ));
            }
        }
    }

    fn show_document_session(&mut self, session: DocumentSession) {
        self.loaded = None;
        self.xml_choice = None;
        self.xml_table = None;
        self.marked_columns.clear();
        self.primary_key_columns.clear();
        self.anonymized_sheets.clear();
        self.selected_sheet = 0;
        self.header_row_draft = None;
        self.document_session = Some(session);
        self.error = None;
        self.notice = None;
        self.table_id = self.table_id.wrapping_add(1);
    }

    fn choose_file(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open file")
            .add_filter(
                "Supported files (.xlsx, .csv, .docx, .pdf, .xml)",
                &["xlsx", "csv", "docx", "pdf", "xml"],
            )
            .add_filter("Excel workbook (.xlsx)", &["xlsx"])
            .add_filter("CSV file (.csv)", &["csv"])
            .add_filter("Word document (.docx)", &["docx"])
            .add_filter("PDF document (.pdf)", &["pdf"])
            .add_filter("XML file (.xml)", &["xml"]);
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
                        egui::RichText::new(
                            "Supports Excel (.xlsx), CSV (.csv), Word (.docx), PDF (.pdf), and XML (.xml)",
                        )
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

        if self.xml_choice.is_some() {
            if let Some(choice) = self.show_xml_mode_chooser(ui) {
                self.choose_xml_mode(choice);
            }
        } else if let Some(session) = &mut self.document_session {
            session.show(ui);
        } else if self.loaded.is_none() {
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
                    ui.label(egui::RichText::new("Import a file").heading());
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "Open an Excel workbook (.xlsx), CSV file (.csv), Word document (.docx), PDF file (.pdf), or XML file (.xml) to inspect and anonymize its data.",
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

    fn show_xml_mode_chooser(&self, ui: &mut egui::Ui) -> Option<XmlMode> {
        let Some(document) = &self.xml_choice else {
            return None;
        };
        let mut choice = None;
        let offset = (ui.available_height() * 0.10).max(16.0);
        ui.add_space(offset);
        ui.vertical_centered(|ui| {
            ui.set_max_width(680.0);
            ui.label(egui::RichText::new("Choose XML mode").heading());
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(&document.file_name)
                    .strong()
                    .size(16.0),
            );
            ui.label(
                egui::RichText::new(document.path.display().to_string())
                    .small()
                    .weak(),
            );
            ui.add_space(12.0);

            let group_count = document.groups.len();
            let block_count = document.document_block_count();
            ui.label(format!(
                "Detected {} · {}",
                if group_count == 1 {
                    "1 repeated record group".to_owned()
                } else {
                    format!("{group_count} repeated record groups")
                },
                if block_count == 1 {
                    "1 text, attribute, or comment block".to_owned()
                } else {
                    format!("{block_count} text, attribute, and comment blocks")
                }
            ));
            if group_count > 0 {
                let paths = document
                    .table_group_paths()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if group_count > 4 { ", …" } else { "" };
                ui.label(
                    egui::RichText::new(format!("Record groups: {paths}{suffix}"))
                        .small()
                        .weak(),
                );
            }
            ui.add_space(14.0);

            let frame = egui::Frame::new()
                .fill(ui.visuals().faint_bg_color)
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(18, 14));
            frame.show(ui, |ui| {
                ui.set_width(600.0);
                let table_enabled = document.has_table_groups();
                let table_button = if table_enabled {
                    ui.add(
                        primary_button("Table mode — Excel-style anonymization")
                            .min_size(egui::vec2(360.0, 36.0)),
                    )
                    .on_hover_text(
                        "Treat repeated XML elements as rows and their child elements/attributes as columns. Reuses the spreadsheet terms, matching, and primary-key rules.",
                    )
                } else {
                    ui.add_enabled(
                        false,
                        primary_button("Table mode — Excel-style anonymization")
                            .min_size(egui::vec2(360.0, 36.0)),
                    )
                    .on_disabled_hover_text(
                        "No repeated sibling elements were detected, so no table rows can be built. Use Document mode instead.",
                    )
                };
                if table_button.clicked() {
                    choice = Some(XmlMode::Table);
                }
                ui.label(
                    egui::RichText::new(
                        "Repeated record elements become selectable sheet-like views; direct child elements and attributes become columns, and the existing spreadsheet terms and primary-key rules apply.",
                    )
                    .small()
                    .weak(),
                );
                ui.add_space(12.0);

                if ui
                    .add(
                        primary_button("Document mode — tags & keywords")
                            .min_size(egui::vec2(360.0, 36.0)),
                    )
                    .on_hover_text(
                        "Scan element text, attribute values, and optional comments with the shared Word/PDF document search terms, suggestions, manual marking, and replacement value.",
                    )
                    .clicked()
                {
                    choice = Some(XmlMode::Document);
                }
                ui.label(
                    egui::RichText::new(
                        "Scan element text, attribute values, and XML comments with the shared Word/PDF document search terms, review suggestions, mark text manually, and export a copy with only accepted changes.",
                    )
                    .small()
                    .weak(),
                );
            });
        });
        choice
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

                if matches!(file.format, FileFormat::Xlsx | FileFormat::Xml) {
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
                        let label = if file.format == FileFormat::Xml {
                            format!("Record group: {}", sheet.name)
                        } else {
                            format!("Sheet: {}", sheet.name)
                        };
                        ui.label(egui::RichText::new(label).weak());
                    }
                }

                if let Some(sheet) = file.sheets.get(selected_sheet) {
                    ui.separator();
                    if sheet.table.is_empty() {
                        let empty_label = if file.format == FileFormat::Xml {
                            "Empty record group"
                        } else {
                            "Empty sheet"
                        };
                        ui.label(egui::RichText::new(empty_label).weak());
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
            self.header_row_draft = None;
            self.table_id = self.table_id.wrapping_add(1);
        }

        ui.add_space(6.0);

        let can_save = self.anonymized_sheets.iter().any(|&value| value);
        let marked_sheet_count = self
            .marked_columns
            .iter()
            .filter(|marks| marks.iter().any(|&mark| mark))
            .count();
        let total_marked_columns = self
            .marked_columns
            .iter()
            .map(|marks| marks.iter().filter(|&&mark| mark).count())
            .sum::<usize>();
        let anonymized_sheet_count = self
            .anonymized_sheets
            .iter()
            .filter(|&&value| value)
            .count();
        let can_reset = can_save || total_marked_columns > 0;
        let sheet_anonymized = self
            .anonymized_sheets
            .get(self.selected_sheet)
            .copied()
            .unwrap_or(false);
        let has_any_columns = self.loaded.as_ref().is_some_and(|file| {
            file.sheets
                .iter()
                .any(|sheet| !sheet.table.columns.is_empty())
        });
        let can_anonymize = self.loaded.as_ref().is_some_and(|file| {
            file.sheets.iter().enumerate().any(|(sheet_index, sheet)| {
                !sheet.table.rows.is_empty()
                    && self
                        .marked_columns
                        .get(sheet_index)
                        .is_some_and(|marks| marks.iter().any(|&mark| mark))
            })
        });

        let (action, terms_changed, header_draft_changed, pk_changed) = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            let Some(sheet) = file.sheets.get(self.selected_sheet) else {
                return;
            };
            let Some(marked) = self.marked_columns.get_mut(self.selected_sheet) else {
                return;
            };
            let Some(primary_key_columns) = self.primary_key_columns.get_mut(self.selected_sheet)
            else {
                return;
            };
            show_anonymization_controls(
                ui,
                AnonymizationPanel {
                    terms_input: &mut self.terms_input,
                    header_row_draft: &mut self.header_row_draft,
                    sheet,
                    marked_columns: marked,
                    primary_key_columns,
                    total_marked_columns,
                    marked_sheet_count,
                    sheet_anonymized,
                    anonymized_sheet_count,
                    notice: self.notice.as_deref(),
                    can_reset,
                    can_save,
                    has_any_columns,
                    can_anonymize,
                    is_xml: file.format == FileFormat::Xml,
                },
            )
        };

        if terms_changed || header_draft_changed {
            self.notice = None;
        }

        if pk_changed {
            self.handle_primary_key_changed(self.selected_sheet);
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
            let is_xml = file.format == FileFormat::Xml;

            if !is_xml {
                show_preamble_rows(ui, sheet, self.table_id);
            }

            if sheet.table.is_empty() {
                let offset = (ui.available_height() * 0.2).max(24.0);
                ui.add_space(offset);
                ui.vertical_centered(|ui| {
                    let empty_message = if is_xml {
                        format!("Record group \"{}\" is empty.", sheet.name)
                    } else {
                        format!("Sheet \"{}\" is empty.", sheet.name)
                    };
                    ui.label(egui::RichText::new(empty_message).strong());
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("There are no columns or rows to display.").weak(),
                    );
                });
                false
            } else {
                let Some(primary_key_columns) = self
                    .primary_key_columns
                    .get(self.selected_sheet)
                    .map(Vec::as_slice)
                else {
                    return;
                };
                let Some(marked) = self.marked_columns.get_mut(self.selected_sheet) else {
                    return;
                };
                let first_row_number = if is_xml {
                    1
                } else {
                    sheet.first_data_row_number()
                };
                show_data_table(
                    ui,
                    &sheet.table,
                    marked,
                    primary_key_columns,
                    self.table_id,
                    first_row_number,
                )
            }
        };

        if marks_changed {
            self.notice = None;
        }
    }

    fn apply_action(&mut self, action: AnonymizeAction, selected_sheet: usize) {
        match action {
            AnonymizeAction::MarkMatching => self.mark_matching_columns(),
            AnonymizeAction::AnonymizeMarked => self.anonymize_marked_columns(),
            AnonymizeAction::SaveAs => self.save_copy_as(selected_sheet),
            AnonymizeAction::Reset => self.reset_loaded_data(),
            AnonymizeAction::ApplyHeaderRow(raw_index) => {
                self.apply_header_row(selected_sheet, raw_index)
            }
        }
    }

    fn mark_matching_columns(&mut self) {
        self.error = None;

        let terms = anonymize::parse_terms(&self.terms_input);
        if terms.is_empty() {
            self.notice = Some("Enter at least one search term to mark columns.".to_owned());
            return;
        }

        if let Err(error) = settings::save_terms(&self.terms_input) {
            self.error = Some(error);
        }

        let (marks_per_sheet, is_xml) = {
            let Some(file) = self.loaded.as_ref() else {
                return;
            };
            let columns_per_sheet: Vec<&[String]> = file
                .sheets
                .iter()
                .map(|sheet| sheet.table.columns.as_slice())
                .collect();
            (
                anonymize::matching_marks(&columns_per_sheet, &self.primary_key_columns, &terms),
                file.format == FileFormat::Xml,
            )
        };

        if marks_per_sheet.len() == self.marked_columns.len() {
            self.marked_columns = marks_per_sheet;
        } else {
            return;
        }

        let total_matches = self
            .marked_columns
            .iter()
            .map(|marks| marks.iter().filter(|&&mark| mark).count())
            .sum::<usize>();
        let matched_sheets = self
            .marked_columns
            .iter()
            .filter(|marks| marks.iter().any(|&mark| mark))
            .count();

        self.notice = Some(if total_matches == 0 {
            "No matching columns found for the current terms.".to_owned()
        } else {
            format!(
                "Marked {} across {}.",
                column_count_label(total_matches),
                file_scope_count_label(is_xml, matched_sheets)
            )
        });
    }

    fn anonymize_marked_columns(&mut self) {
        self.error = None;

        let marked_per_sheet: Vec<Vec<usize>> = self
            .marked_columns
            .iter()
            .map(|marks| {
                marks
                    .iter()
                    .enumerate()
                    .filter_map(|(index, &mark)| mark.then_some(index))
                    .collect()
            })
            .collect();
        if marked_per_sheet.iter().all(Vec::is_empty) {
            self.notice = Some("Mark at least one column before anonymizing.".to_owned());
            return;
        }

        let primary_keys_per_sheet: Vec<Vec<usize>> = self
            .primary_key_columns
            .iter()
            .map(|flags| {
                flags
                    .iter()
                    .enumerate()
                    .filter_map(|(index, &flag)| flag.then_some(index))
                    .collect()
            })
            .collect();

        let is_xml = self
            .loaded
            .as_ref()
            .is_some_and(|file| file.format == FileFormat::Xml);
        let Some(file) = self.loaded.as_mut() else {
            return;
        };

        let mut total_columns = 0;
        let mut total_cells = 0;
        let mut changed_sheets = Vec::new();
        for (sheet_index, marked) in marked_per_sheet.iter().enumerate() {
            if marked.is_empty() {
                continue;
            }
            let Some(sheet) = file.sheets.get_mut(sheet_index) else {
                continue;
            };
            let primary_keys = primary_keys_per_sheet
                .get(sheet_index)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let outcome = anonymize::anonymize_table(&mut sheet.table, marked, primary_keys);
            total_columns += outcome.columns;
            total_cells += outcome.cells;
            if outcome.cells > 0 {
                changed_sheets.push(sheet_index);
            }
        }

        if total_cells == 0 {
            self.notice = Some("The marked columns contain no non-empty cells.".to_owned());
            return;
        }

        for sheet_index in changed_sheets.iter().copied() {
            if let Some(flag) = self.anonymized_sheets.get_mut(sheet_index) {
                *flag = true;
            }
        }
        self.table_id = self.table_id.wrapping_add(1);
        self.notice = Some(format!(
            "Anonymized {}: {} ({} non-empty).",
            file_scope_count_label(is_xml, changed_sheets.len()),
            column_count_label(total_columns),
            cell_count_label(total_cells)
        ));
    }

    fn apply_header_row(&mut self, sheet_index: usize, raw_index: usize) {
        self.error = None;

        let (header_row_number, column_count) = {
            let Some(file) = self.loaded.as_mut() else {
                return;
            };
            let Some(sheet) = file.sheets.get_mut(sheet_index) else {
                return;
            };
            if !sheet.set_header_row(raw_index) {
                return;
            }
            (sheet.header_row_number(), sheet.table.columns.len())
        };

        if let Some(marks) = self.marked_columns.get_mut(sheet_index) {
            *marks = vec![false; column_count];
        }
        if let Some(primary_keys) = self.primary_key_columns.get_mut(sheet_index) {
            *primary_keys = default_primary_key(column_count);
        }
        if let Some(flag) = self.anonymized_sheets.get_mut(sheet_index) {
            *flag = false;
        }
        self.header_row_draft = None;
        self.table_id = self.table_id.wrapping_add(1);
        self.notice = Some(format!(
            "Header row set to row {header_row_number}. This sheet was rebuilt from the original data; its marks were cleared and its primary key was reset to Column 1."
        ));
    }

    fn handle_primary_key_changed(&mut self, sheet_index: usize) {
        self.error = None;
        let was_anonymized = self
            .anonymized_sheets
            .get(sheet_index)
            .copied()
            .unwrap_or(false);
        if !was_anonymized {
            self.notice = Some("Primary key updated.".to_owned());
            return;
        }

        let Some(sheet) = self
            .loaded
            .as_mut()
            .and_then(|file| file.sheets.get_mut(sheet_index))
        else {
            return;
        };
        sheet.rebuild_table();
        let column_count = sheet.table.columns.len();
        if let Some(marks) = self.marked_columns.get_mut(sheet_index) {
            *marks = vec![false; column_count];
        }
        if let Some(flag) = self.anonymized_sheets.get_mut(sheet_index) {
            *flag = false;
        }
        self.table_id = self.table_id.wrapping_add(1);
        self.notice = Some(
            "Primary key changed. This sheet was restored from the original data and its marks were cleared."
                .to_owned(),
        );
    }

    fn reset_loaded_data(&mut self) {
        self.error = None;

        if let Some(file) = self.loaded.as_mut() {
            for sheet in &mut file.sheets {
                sheet.rebuild_table();
            }
        }

        for marks in &mut self.marked_columns {
            marks.fill(false);
        }
        self.anonymized_sheets.fill(false);
        self.header_row_draft = None;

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
                FileFormat::Xml => dialog.add_filter("XML file (.xml)", &["xml"]),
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

        let result = if format == FileFormat::Xml {
            match (self.xml_table.as_ref(), self.loaded.as_ref()) {
                (Some(document), Some(file)) => xml::export_table(document, file, &path),
                _ => Err("The loaded XML source is no longer available for export.".to_owned()),
            }
        } else {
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
            "Drop to open file",
            egui::FontId::proportional(26.0),
            egui::Color32::WHITE,
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 22.0),
            egui::Align2::CENTER_CENTER,
            "Excel (.xlsx), CSV (.csv), Word (.docx), PDF (.pdf), and XML (.xml)",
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
        if let Some(session) = &self.document_session {
            session.save_settings();
        }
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
) -> (Option<AnonymizeAction>, bool, bool, bool) {
    let AnonymizationPanel {
        terms_input,
        header_row_draft,
        sheet,
        marked_columns,
        primary_key_columns,
        total_marked_columns,
        marked_sheet_count,
        sheet_anonymized,
        anonymized_sheet_count,
        notice,
        can_reset,
        can_save,
        has_any_columns,
        can_anonymize,
        is_xml,
    } = panel;
    let scope_singular = if is_xml { "record group" } else { "sheet" };
    let scope_plural = if is_xml { "record groups" } else { "sheets" };
    let mut action = None;
    let mut terms_changed = false;
    let mut header_draft_changed = false;
    let mut pk_changed = false;

    let current_marked_count = marked_columns.iter().filter(|&&mark| mark).count();
    let has_raw_rows = !sheet.raw_rows.is_empty();

    let frame = egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8));

    frame.show(ui, |ui| {
        if !is_xml {
            ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Header row").strong());
            if has_raw_rows {
                let min_row = sheet.first_row;
                let max_row = sheet.last_row_number();
                let current_header_number = sheet.header_row_number();
                let mut draft_number = header_row_draft
                    .unwrap_or(current_header_number)
                    .clamp(min_row, max_row);
                let response = ui
                    .add(
                        egui::DragValue::new(&mut draft_number)
                            .range(min_row..=max_row)
                            .speed(1)
                            .prefix("Row "),
                    )
                    .on_hover_text(format!(
                        "Original row number ({min_row}–{max_row}). Use the arrows or type a row number."
                    ));
                if response.changed() {
                    *header_row_draft = Some(draft_number);
                    header_draft_changed = true;
                }
                let raw_index = draft_number.saturating_sub(sheet.first_row);
                let header_changed = raw_index != sheet.header_row;
                let apply_button =
                    ui.add_enabled(header_changed, egui::Button::new("Apply header row"));
                let apply_button = if header_changed {
                    apply_button.on_hover_text(
                        "Rebuild this sheet from the original data using the selected header row. Marks on this sheet will be cleared.",
                    )
                } else {
                    apply_button.on_disabled_hover_text("This is already the header row.")
                };
                if apply_button.clicked() {
                    action = Some(AnonymizeAction::ApplyHeaderRow(raw_index));
                }
                ui.label(
                    egui::RichText::new(format!(
                        "(rows {min_row}–{max_row}, current header: row {current_header_number})"
                    ))
                    .small()
                    .weak(),
                );
            } else {
                ui.label(egui::RichText::new("No rows available").weak());
            }
        });

        if has_raw_rows {
            let draft_number = header_row_draft
                .unwrap_or(sheet.header_row_number())
                .clamp(sheet.first_row, sheet.last_row_number());
            let raw_index = draft_number.saturating_sub(sheet.first_row);
            let preview = sheet
                .raw_rows
                .get(raw_index)
                .map(|row| format_row_preview(row))
                .unwrap_or_else(|| "(empty row)".to_owned());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!("Preview row {draft_number}:"))
                        .small()
                        .weak(),
                );
                let response = ui.add(
                    egui::Label::new(egui::RichText::new(preview.clone()).small()).truncate(),
                );
                response.on_hover_text(preview);
            });
            ui.label(
                egui::RichText::new(
                    "Rows above the selected header stay visible above the table and are included in exports, but are never anonymized.",
                )
                .small()
                .weak(),
            );
            ui.add_space(6.0);
        }
        }

        if sheet.table.columns.is_empty() {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Primary key").strong());
                ui.label(egui::RichText::new("No columns available").weak());
            });
        } else {
            let selected_names: Vec<&str> = sheet
                .table
                .columns
                .iter()
                .enumerate()
                .filter(|(index, _)| primary_key_columns.get(*index).copied().unwrap_or(false))
                .map(|(_, name)| name.as_str())
                .collect();
            let selected_count = selected_names.len();
            let summary = if selected_names.is_empty() {
                "None".to_owned()
            } else {
                selected_names.join(", ")
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Primary key").strong());
                egui::ComboBox::from_id_salt("primary_key_selector")
                    .selected_text(summary)
                    .width(360.0)
                    .height(240.0)
                    .truncate()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| {
                        for (index, column_name) in sheet.table.columns.iter().enumerate() {
                            let is_primary_key =
                                primary_key_columns.get(index).copied().unwrap_or(false);
                            let can_uncheck = !(is_primary_key && selected_count <= 1);
                            let mut checked = is_primary_key;
                            let response = ui.add_enabled(
                                can_uncheck,
                                egui::Checkbox::new(&mut checked, column_name.as_str()),
                            );
                            let response = if can_uncheck {
                                response
                            } else {
                                response.on_disabled_hover_text(
                                    "At least one primary key column is required. Select another column first.",
                                )
                            };
                            if response.changed() {
                                if let Some(flag) = primary_key_columns.get_mut(index) {
                                    *flag = checked;
                                }
                                if checked
                                    && let Some(mark) = marked_columns.get_mut(index)
                                {
                                    *mark = false;
                                }
                                pk_changed = true;
                            }
                        }
                    });
                ui.label(
                    egui::RichText::new(format!("{selected_count} selected"))
                        .small()
                        .weak(),
                );
            });
            ui.label(
                egui::RichText::new(
                    "Primary key columns are never anonymized. Composite key values are joined with “_” in column order and used as the anonymization prefix.",
                )
                .small()
                .weak(),
            );
        }
        ui.add_space(6.0);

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
            egui::RichText::new(format!(
                "Comma-separated terms. Matching is case-insensitive against column headers across all {scope_plural}; primary key columns are never anonymized."
            ))
            .small()
            .weak(),
        );
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            let mark_button =
                ui.add_enabled(has_any_columns, egui::Button::new("Mark matching columns"));
            let mark_button = if has_any_columns {
                mark_button.on_hover_text(format!(
                    "Check every {scope_singular} and mark columns matching the search terms (replaces all existing marks)."
                ))
            } else {
                mark_button
                    .on_disabled_hover_text(format!("No {scope_singular} has columns to mark."))
            };
            if mark_button.clicked() {
                action = Some(AnonymizeAction::MarkMatching);
            }

            let anonymize_button =
                ui.add_enabled(can_anonymize, primary_button("Anonymize marked columns"));
            let anonymize_button = if can_anonymize {
                anonymize_button.on_hover_text(format!(
                    "Replace the cells in all marked columns on every {scope_singular}."
                ))
            } else if total_marked_columns == 0 {
                anonymize_button.on_disabled_hover_text("Mark at least one column first.")
            } else {
                anonymize_button.on_disabled_hover_text("The marked columns have no data rows.")
            };
            if anonymize_button.clicked() {
                action = Some(AnonymizeAction::AnonymizeMarked);
            }

            let save_button = ui.add_enabled(can_save, egui::Button::new("Save as…"));
            let save_button = if can_save {
                save_button.on_hover_text(if is_xml {
                    "Save an anonymized copy as .xml."
                } else {
                    "Save an anonymized copy as .xlsx or .csv."
                })
            } else {
                save_button.on_disabled_hover_text(format!(
                    "Anonymize at least one {scope_singular} before saving."
                ))
            };
            if save_button.clicked() {
                action = Some(AnonymizeAction::SaveAs);
            }

            let reset_button = ui.add_enabled(can_reset, egui::Button::new("Reset"));
            let reset_button = if can_reset {
                reset_button.on_hover_text(if is_xml {
                    "Restore the originally loaded XML data and clear all marks. Selected primary keys are kept."
                } else {
                    "Restore the originally loaded data and clear all marks. Selected header rows and primary keys are kept."
                })
            } else {
                reset_button.on_disabled_hover_text("Nothing to reset.")
            };
            if reset_button.clicked() {
                action = Some(AnonymizeAction::Reset);
            }

            ui.separator();
            if total_marked_columns == 0 {
                ui.label(egui::RichText::new("No columns marked").weak());
            } else if current_marked_count == 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "{} marked across {}",
                        column_count_label(total_marked_columns),
                        file_scope_count_label(is_xml, marked_sheet_count)
                    ))
                    .strong(),
                );
            } else if marked_sheet_count > 1 {
                ui.label(
                    egui::RichText::new(format!(
                        "{} marked here · {} across {}",
                        column_count_label(current_marked_count),
                        column_count_label(total_marked_columns),
                        file_scope_count_label(is_xml, marked_sheet_count)
                    ))
                    .strong(),
                );
            } else {
                ui.label(
                    egui::RichText::new(format!(
                        "{} marked",
                        column_count_label(current_marked_count)
                    ))
                    .strong(),
                );
            }
            if sheet_anonymized {
                ui.separator();
                ui.label(egui::RichText::new("Anonymized").color(ACCENT).strong());
            } else if anonymized_sheet_count > 0 {
                ui.separator();
                ui.label(
                    egui::RichText::new(format!(
                        "{} anonymized",
                        file_scope_count_label(is_xml, anonymized_sheet_count)
                    ))
                    .weak(),
                );
            }
        });

        if let Some(notice) = notice {
            ui.add_space(2.0);
            ui.add(egui::Label::new(egui::RichText::new(notice).small()).wrap());
        }
    });

    (action, terms_changed, header_draft_changed, pk_changed)
}

fn show_preamble_rows(ui: &mut egui::Ui, sheet: &Sheet, table_id: u64) {
    let preamble = sheet.preamble_rows();
    if preamble.is_empty() {
        return;
    }

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Rows above header").strong().small());
        ui.label(
            egui::RichText::new(format!(
                "({}; not anonymized, included in exports)",
                row_count_label(preamble.len())
            ))
            .small()
            .weak(),
        );
    });

    let frame = egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(8, 4));
    frame.show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("preamble_rows", table_id))
            .max_height(120.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (raw_index, row) in preamble.iter().enumerate() {
                    let row_number = sheet.row_number(raw_index);
                    let preview = format_row_preview(row);
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [80.0, 18.0],
                            egui::Label::new(
                                egui::RichText::new(format!("Row {row_number}"))
                                    .small()
                                    .weak(),
                            )
                            .truncate(),
                        );
                        let response = ui.add(
                            egui::Label::new(egui::RichText::new(preview.clone()).small())
                                .truncate(),
                        );
                        response.on_hover_text(preview);
                    });
                }
            });
    });
    ui.add_space(4.0);
}

fn show_data_table(
    ui: &mut egui::Ui,
    table: &DataTable,
    marked_columns: &mut [bool],
    primary_key_columns: &[bool],
    table_id: u64,
    first_data_row_number: usize,
) -> bool {
    let last_row_number = first_data_row_number.saturating_add(table.rows.len().saturating_sub(1));
    let row_number_width = row_number_column_width(last_row_number);
    let column_widths: Vec<f32> = table
        .columns
        .iter()
        .enumerate()
        .map(|(column_index, header)| {
            let width = estimate_column_width(header, &table.rows, column_index);
            if primary_key_columns
                .get(column_index)
                .copied()
                .unwrap_or(false)
            {
                (width + PK_BADGE_EXTRA_WIDTH).min(MAX_COLUMN_WIDTH + PK_BADGE_EXTRA_WIDTH)
            } else {
                width
            }
        })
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
                            let is_primary_key = primary_key_columns
                                .get(column_index)
                                .copied()
                                .unwrap_or(false);

                            if is_primary_key {
                                let mut locked = false;
                                ui.add_enabled(false, egui::Checkbox::without_text(&mut locked))
                                    .on_disabled_hover_text(
                                        "Primary key columns are used as the anonymization prefix and cannot be anonymized.",
                                    );
                                ui.label(
                                    egui::RichText::new("PK")
                                        .small()
                                        .strong()
                                        .color(ACCENT),
                                )
                                .on_hover_text("Primary key column");
                                let response = ui.add(
                                    egui::Label::new(egui::RichText::new(column_name).strong())
                                        .truncate(),
                                );
                                response.on_hover_text(format!(
                                    "{column_name}\nPrimary key column (not anonymized)"
                                ));
                                return;
                            }

                            let (is_marked, toggled) =
                                if let Some(mark) = marked_columns.get_mut(column_index) {
                                    let response = ui.add(egui::Checkbox::without_text(mark));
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
                            let response = ui.add(egui::Label::new(label).truncate());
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
                            ui.label(
                                egui::RichText::new(
                                    (first_data_row_number.saturating_add(row_index)).to_string(),
                                )
                                .weak(),
                            );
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

fn default_primary_key(column_count: usize) -> Vec<bool> {
    let mut primary_keys = vec![false; column_count];
    if let Some(first) = primary_keys.first_mut() {
        *first = true;
    }
    primary_keys
}

fn row_count_label(count: usize) -> String {
    format!("{count} {}", if count == 1 { "row" } else { "rows" })
}

fn column_count_label(count: usize) -> String {
    format!("{count} {}", if count == 1 { "column" } else { "columns" })
}

fn sheet_count_label(count: usize) -> String {
    format!("{count} {}", if count == 1 { "sheet" } else { "sheets" })
}

fn file_scope_count_label(is_xml: bool, count: usize) -> String {
    if is_xml {
        format!(
            "{count} {}",
            if count == 1 {
                "record group"
            } else {
                "record groups"
            }
        )
    } else {
        sheet_count_label(count)
    }
}

fn cell_count_label(count: usize) -> String {
    format!("{count} {}", if count == 1 { "cell" } else { "cells" })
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

fn format_row_preview(row: &[String]) -> String {
    let Some(end) = row
        .iter()
        .rposition(|cell| !cell.trim().is_empty())
        .map(|index| index + 1)
    else {
        return "(empty row)".to_owned();
    };

    row[..end]
        .iter()
        .map(|cell| single_line_cell(cell).trim().to_owned())
        .collect::<Vec<_>>()
        .join("  |  ")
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
