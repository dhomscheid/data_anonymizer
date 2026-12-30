use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;

use data_anonymizer::pdf::{self, PdfDocument};
use data_anonymizer::settings;
use data_anonymizer::word::{self, DocumentPart, HighlightKind, Suggestion, WordDocument};
use data_anonymizer::xml::{self, XmlDocument};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(47, 109, 224);
const ACCEPTED_HIGHLIGHT: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(46, 160, 67, 90);
const REJECTED_HIGHLIGHT: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(220, 53, 69, 90);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TextSelection {
    part_index: usize,
    block_index: usize,
    start: usize,
    end: usize,
}

pub enum SessionDocument {
    Word(WordDocument),
    Pdf(PdfDocument),
    Xml(XmlDocument),
}

impl SessionDocument {
    fn path(&self) -> &Path {
        match self {
            Self::Word(document) => &document.path,
            Self::Pdf(document) => &document.path,
            Self::Xml(document) => &document.path,
        }
    }

    fn file_name(&self) -> &str {
        match self {
            Self::Word(document) => &document.file_name,
            Self::Pdf(document) => &document.file_name,
            Self::Xml(document) => &document.file_name,
        }
    }

    fn parts(&self) -> &[DocumentPart] {
        match self {
            Self::Word(document) => &document.parts,
            Self::Pdf(document) => &document.parts,
            Self::Xml(document) => &document.parts,
        }
    }

    fn export_extension(&self) -> &'static str {
        match self {
            Self::Word(_) => "docx",
            Self::Pdf(_) => "pdf",
            Self::Xml(_) => "xml",
        }
    }

    fn export_filter_name(&self) -> &'static str {
        match self {
            Self::Word(_) => "Word document (.docx)",
            Self::Pdf(_) => "PDF document (.pdf)",
            Self::Xml(_) => "XML file (.xml)",
        }
    }

    fn export_dialog_title(&self) -> &'static str {
        match self {
            Self::Word(_) => "Save anonymized Word document",
            Self::Pdf(_) => "Save anonymized PDF document",
            Self::Xml(_) => "Save anonymized XML file",
        }
    }

    fn export_button_label(&self) -> &'static str {
        match self {
            Self::Word(_) => "Export anonymized .docx…",
            Self::Pdf(_) => "Export anonymized .pdf…",
            Self::Xml(_) => "Export anonymized .xml…",
        }
    }

    fn export_hover_text(&self) -> &'static str {
        match self {
            Self::Word(_) => {
                "Write a copy of the original .docx with all accepted suggestions applied."
            }
            Self::Pdf(_) => {
                "Write a copy of the original .pdf with all accepted suggestions applied."
            }
            Self::Xml(_) => {
                "Write a copy of the original .xml with all accepted suggestions applied."
            }
        }
    }

    fn block_noun(&self, count: usize) -> &'static str {
        match self {
            Self::Word(_) if count == 1 => "paragraph",
            Self::Word(_) => "paragraphs",
            Self::Pdf(_) | Self::Xml(_) if count == 1 => "block",
            Self::Pdf(_) | Self::Xml(_) => "blocks",
        }
    }

    fn default_export_file_name(&self) -> String {
        match self {
            Self::Word(document) => word::default_export_file_name(document),
            Self::Pdf(document) => pdf::default_export_file_name(document),
            Self::Xml(document) => xml::default_export_file_name(document),
        }
    }

    fn export(
        &self,
        suggestions: &[Suggestion],
        replacement: &str,
        output_path: &Path,
    ) -> Result<(), String> {
        match self {
            Self::Word(document) => {
                word::export_docx(document, suggestions, replacement, output_path)
            }
            Self::Pdf(document) => pdf::export_pdf(document, suggestions, replacement, output_path),
            Self::Xml(document) => {
                xml::export_document(document, suggestions, replacement, output_path)
            }
        }
    }

    fn comments_part_index(&self) -> Option<usize> {
        match self {
            Self::Word(_) | Self::Pdf(_) => None,
            Self::Xml(document) => document.comments_part_index(),
        }
    }

    fn is_xml(&self) -> bool {
        matches!(self, Self::Xml(_))
    }
}

pub struct DocumentSession {
    document: SessionDocument,
    suggestions: Vec<Suggestion>,
    terms_input: String,
    replacement_input: String,
    selected: Option<TextSelection>,
    include_comments: bool,
    error: Option<String>,
    notice: Option<String>,
    last_dir: Option<PathBuf>,
}

impl DocumentSession {
    pub fn new_word(
        document: WordDocument,
        terms_input: String,
        replacement_input: String,
    ) -> Self {
        Self::new(
            SessionDocument::Word(document),
            terms_input,
            replacement_input,
        )
    }

    pub fn new_pdf(document: PdfDocument, terms_input: String, replacement_input: String) -> Self {
        Self::new(
            SessionDocument::Pdf(document),
            terms_input,
            replacement_input,
        )
    }

    pub fn new_xml(document: XmlDocument, terms_input: String, replacement_input: String) -> Self {
        Self::new(
            SessionDocument::Xml(document),
            terms_input,
            replacement_input,
        )
    }

    fn new(document: SessionDocument, terms_input: String, replacement_input: String) -> Self {
        let last_dir = document
            .path()
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf);
        Self {
            document,
            suggestions: Vec::new(),
            terms_input,
            replacement_input,
            selected: None,
            include_comments: true,
            error: None,
            notice: None,
            last_dir,
        }
    }

    pub fn save_settings(&self) {
        let _ = settings::save_word_terms(&self.terms_input);
        let _ = settings::save_word_replacement(&self.replacement_input);
    }

    fn accepted_count(&self) -> usize {
        self.suggestions
            .iter()
            .filter(|suggestion| suggestion.accepted)
            .count()
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let accepted_count = self.accepted_count();
        let suggestion_count = self.suggestions.len();
        let comments_part_index = self.document.comments_part_index();
        let include_comments = self.include_comments;
        let paragraph_count: usize = self
            .document
            .parts()
            .iter()
            .enumerate()
            .filter(|(part_index, _)| include_comments || Some(*part_index) != comments_part_index)
            .map(|(_, part)| part.blocks.len())
            .sum();
        let block_noun = self.document.block_noun(paragraph_count);
        let file_name = self.document.file_name().to_owned();
        let file_path = self.document.path().display().to_string();
        let has_selection = self.selected.is_some();

        let mut scan_clicked = false;
        let mut mark_clicked = false;
        let mut export_clicked = false;
        let mut clear_clicked = false;
        let mut include_comments_toggle = self.include_comments;
        let mut include_comments_changed = false;

        ui.horizontal_wrapped(|ui| {
            let file_label = ui.add(
                egui::Label::new(
                    egui::RichText::new(&file_name).strong().size(16.0),
                )
                .truncate(),
            );
            file_label.on_hover_text(file_path);
            ui.separator();
            ui.label(format!("{paragraph_count} {block_noun}"));
            ui.separator();
            if suggestion_count == 0 {
                ui.label(egui::RichText::new("No suggestions yet").weak());
            } else {
                let rejected = suggestion_count - accepted_count;
                ui.label(
                    egui::RichText::new(format!(
                        "{suggestion_count} suggestions · {accepted_count} accepted · {rejected} rejected"
                    ))
                    .strong(),
                );
            }
        });

        ui.add_space(6.0);

        let frame = egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(10, 8));

        {
            let terms_input = &mut self.terms_input;
            let replacement_input = &mut self.replacement_input;
            let notice = self.notice.as_deref();
            let error = self.error.as_deref();

            let export_button_label = self.document.export_button_label();
            let export_hover_text = self.document.export_hover_text();

            frame.show(ui, |ui| {
                ui.label(egui::RichText::new("Document search terms (tags and words)").strong());
                egui::ScrollArea::vertical()
                    .id_salt("word_terms_scroll")
                    .max_height(110.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let _ = ui.add(
                            egui::TextEdit::multiline(terms_input)
                                .desired_rows(4)
                                .desired_width(f32::INFINITY)
                                .hint_text("One term per line, e.g. [NAME] or John Doe"),
                        );
                    });
                ui.label(
                    egui::RichText::new(
                        "One term per line. Plain words match whole words/phrases case-insensitively; tags like [NAME], {{name}}, or <name> match anywhere. Optional per-term replacement: Term => Replacement",
                    )
                    .small()
                    .weak(),
                );
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Replacement value").strong());
                    ui.add(
                        egui::TextEdit::singleline(replacement_input)
                            .desired_width(220.0)
                            .hint_text(word::DEFAULT_WORD_REPLACEMENT),
                    );
                    ui.label(
                        egui::RichText::new(
                            "Used for terms without an override and for manually marked text.",
                        )
                        .small()
                        .weak(),
                    );
                });
                if comments_part_index.is_some() {
                    ui.add_space(4.0);
                    if ui
                        .checkbox(&mut include_comments_toggle, "Include XML comments")
                        .changed()
                    {
                        include_comments_changed = true;
                    }
                    ui.label(
                        egui::RichText::new(
                            "When unchecked, XML comments are hidden from the preview, not scanned, and left unchanged in the exported file.",
                        )
                        .small()
                        .weak(),
                    );
                }
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    if ui.button("Scan document").clicked() {
                        scan_clicked = true;
                    }

                    let mark_button =
                        ui.add_enabled(has_selection, egui::Button::new("Mark selected text"));
                    let mark_button = if has_selection {
                        mark_button.on_hover_text(
                            "Add the selected text as an accepted anonymization suggestion.",
                        )
                    } else {
                        mark_button.on_disabled_hover_text(
                            "Select text in the document below first.",
                        )
                    };
                    if mark_button.clicked() {
                        mark_clicked = true;
                    }

                    let export_enabled = accepted_count > 0;
                    let export_button =
                        ui.add_enabled(export_enabled, primary_button(export_button_label));
                    let export_button = if export_enabled {
                        export_button.on_hover_text(export_hover_text)
                    } else {
                        export_button.on_disabled_hover_text("No accepted suggestions to apply.")
                    };
                    if export_button.clicked() {
                        export_clicked = true;
                    }

                    let clear_button = ui.add_enabled(
                        suggestion_count > 0,
                        egui::Button::new("Clear suggestions"),
                    );
                    if clear_button.clicked() {
                        clear_clicked = true;
                    }
                });

                if let Some(notice) = notice {
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(egui::RichText::new(notice).small()).wrap());
                }
                if let Some(error) = error {
                    ui.add_space(2.0);
                    let error_color = ui.visuals().error_fg_color;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Error:").color(error_color).strong());
                        ui.label(egui::RichText::new(error).color(error_color));
                    });
                }
            });
        }

        if include_comments_changed {
            self.include_comments = include_comments_toggle;
            if !self.include_comments
                && let Some(part_index) = comments_part_index
            {
                self.suggestions
                    .retain(|suggestion| suggestion.part_index != part_index);
                if self
                    .selected
                    .is_some_and(|selection| selection.part_index == part_index)
                {
                    self.selected = None;
                }
            }
            self.error = None;
            self.notice = Some(if self.include_comments {
                "XML comments are included in scanning and export.".to_owned()
            } else {
                "XML comments are excluded from scanning and export.".to_owned()
            });
        }

        if scan_clicked {
            self.scan();
        }
        if mark_clicked {
            self.mark_selection();
        }
        if clear_clicked {
            self.suggestions.clear();
            self.selected = None;
            self.error = None;
            self.notice = Some("Cleared all suggestions.".to_owned());
        }
        if export_clicked {
            self.export();
        }

        ui.add_space(6.0);

        egui::Panel::right("word_suggestions_panel")
            .resizable(true)
            .default_size(340.0)
            .min_size(220.0)
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().faint_bg_color)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| {
                self.show_suggestions_panel(ui);
            });

        self.show_document_preview(ui);
    }

    fn show_suggestions_panel(&mut self, ui: &mut egui::Ui) {
        let mut accept_all = false;
        let mut reject_all = false;

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Suggestions").strong());
            let has_suggestions = !self.suggestions.is_empty();
            if ui
                .add_enabled(has_suggestions, egui::Button::new("Accept all"))
                .clicked()
            {
                accept_all = true;
            }
            if ui
                .add_enabled(has_suggestions, egui::Button::new("Reject all"))
                .clicked()
            {
                reject_all = true;
            }
        });
        ui.separator();

        if accept_all {
            for suggestion in &mut self.suggestions {
                suggestion.accepted = true;
            }
        }
        if reject_all {
            for suggestion in &mut self.suggestions {
                suggestion.accepted = false;
            }
        }

        if self.suggestions.is_empty() {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "Click \"Scan document\" to find terms, or select text in the document and click \"Mark selected text\".",
                    )
                    .small()
                    .weak(),
                )
                .wrap(),
            );
            return;
        }

        let global_replacement = self.replacement_input.clone();
        let document = &self.document;
        let suggestions = &mut self.suggestions;

        egui::ScrollArea::vertical()
            .id_salt("word_suggestions_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for suggestion in suggestions.iter_mut() {
                    let location = document
                        .parts()
                        .get(suggestion.part_index)
                        .and_then(|part| part.blocks.get(suggestion.block_index))
                        .map_or("Unknown location", |block| block.location.as_str());
                    let replacement = suggestion.replacement(&global_replacement);
                    let original_preview = truncate_display(&suggestion.original, 80);
                    let replacement_preview = truncate_display(&replacement, 80);

                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new(location).small().weak());
                                if suggestion.manual {
                                    ui.label(
                                        egui::RichText::new("manual")
                                            .small()
                                            .strong()
                                            .color(ACCENT),
                                    );
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                let response = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(original_preview).monospace(),
                                    )
                                    .wrap(),
                                );
                                if suggestion.original.chars().count() > 80 {
                                    response.on_hover_text(suggestion.original.as_str());
                                }
                                ui.label(egui::RichText::new("->").weak());
                                let color = if suggestion.accepted {
                                    ACCENT
                                } else {
                                    ui.visuals().weak_text_color()
                                };
                                let response = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(replacement_preview)
                                            .monospace()
                                            .color(color),
                                    )
                                    .wrap(),
                                );
                                if replacement.chars().count() > 80 {
                                    response.on_hover_text(replacement.as_str());
                                }
                            });
                            ui.horizontal(|ui| {
                                let _ = ui.checkbox(&mut suggestion.accepted, "Apply");
                                if !suggestion.accepted {
                                    ui.label(
                                        egui::RichText::new("Rejected")
                                            .small()
                                            .color(ui.visuals().error_fg_color),
                                    );
                                }
                            });
                        });
                    ui.separator();
                }
            });
    }

    fn show_document_preview(&mut self, ui: &mut egui::Ui) {
        let global_replacement = self.replacement_input.clone();
        let document = &self.document;
        let suggestions = &self.suggestions;
        let include_comments = self.include_comments;
        let comments_part_index = document.comments_part_index();
        let is_xml = document.is_xml();

        let mut grouped: HashMap<(usize, usize), Vec<&Suggestion>> = HashMap::new();
        for suggestion in suggestions {
            grouped
                .entry((suggestion.part_index, suggestion.block_index))
                .or_default()
                .push(suggestion);
        }

        let mut selection_update: Option<Option<TextSelection>> = None;
        let text_color = ui.visuals().text_color();

        egui::ScrollArea::vertical()
            .id_salt("word_document_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (part_index, part) in document.parts().iter().enumerate() {
                    if !include_comments && Some(part_index) == comments_part_index {
                        continue;
                    }
                    if part.blocks.is_empty() {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&part.label).strong().size(15.0));
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {}",
                                part.blocks.len(),
                                document.block_noun(part.blocks.len())
                            ))
                            .small()
                            .weak(),
                        );
                    });
                    ui.separator();

                    for (block_index, block) in part.blocks.iter().enumerate() {
                        if block.text.is_empty() {
                            ui.add_space(10.0);
                            continue;
                        }
                        if is_xml {
                            ui.label(
                                egui::RichText::new(&block.location)
                                    .small()
                                    .weak()
                                    .monospace(),
                            );
                        }
                        let block_suggestions = grouped
                            .get(&(part_index, block_index))
                            .map_or(&[][..], Vec::as_slice);
                        let preview = word::build_preview_block(
                            &block.text,
                            block_suggestions,
                            &global_replacement,
                        );
                        let byte_offsets = preview.byte_offsets();
                        let highlights = preview.highlights.clone();
                        let mut display = preview.text.clone();
                        let widget_id =
                            ui.make_persistent_id(("word_block", part_index, block_index));

                        let mut layouter =
                            |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                                let text = buf.as_str();
                                let mut job = egui::text::LayoutJob::default();
                                job.wrap.max_width = wrap_width;
                                let base_format = egui::TextFormat {
                                    font_id: egui::TextStyle::Body.resolve(ui.style()),
                                    color: text_color,
                                    ..Default::default()
                                };

                                let mut cursor = 0usize;
                                for highlight in &highlights {
                                    let last_char = byte_offsets.len().saturating_sub(1);
                                    let start_char = highlight.start.min(last_char);
                                    let end_char = highlight.end.min(last_char);
                                    let start_byte =
                                        byte_offsets.get(start_char).copied().unwrap_or(text.len());
                                    let end_byte =
                                        byte_offsets.get(end_char).copied().unwrap_or(text.len());
                                    if start_byte > cursor {
                                        job.append(
                                            &text[cursor..start_byte.min(text.len())],
                                            0.0,
                                            base_format.clone(),
                                        );
                                    }
                                    if end_byte > start_byte && end_byte <= text.len() {
                                        let mut format = base_format.clone();
                                        format.background = match highlight.kind {
                                            HighlightKind::Accepted => ACCEPTED_HIGHLIGHT,
                                            HighlightKind::Rejected => REJECTED_HIGHLIGHT,
                                        };
                                        job.append(&text[start_byte..end_byte], 0.0, format);
                                        cursor = end_byte.max(cursor);
                                    }
                                }
                                if cursor < text.len() {
                                    job.append(&text[cursor..], 0.0, base_format);
                                }
                                ui.fonts_mut(|fonts| fonts.layout_job(job))
                            };

                        let output = egui::TextEdit::multiline(&mut display)
                            .id(widget_id)
                            .frame(egui::Frame::NONE)
                            .desired_rows(1)
                            .desired_width(f32::INFINITY)
                            .layouter(&mut layouter)
                            .show(ui);

                        if output.response.has_focus()
                            && let Some(range) = output.cursor_range
                        {
                            let start = range.primary.index.0.min(range.secondary.index.0);
                            let end = range.primary.index.0.max(range.secondary.index.0);
                            let mapped = if start < end {
                                preview.map_selection_to_original(start, end).map(
                                    |(original_start, original_end)| TextSelection {
                                        part_index,
                                        block_index,
                                        start: original_start,
                                        end: original_end,
                                    },
                                )
                            } else {
                                None
                            };
                            selection_update = Some(mapped);
                        }

                        ui.add_space(6.0);
                    }
                }
            });

        if let Some(selection) = selection_update {
            self.selected = selection;
        }
    }

    fn scan(&mut self) {
        self.error = None;

        let terms = word::parse_word_terms(&self.terms_input);
        if terms.is_empty() {
            self.notice = None;
            self.error = Some("Enter at least one search term.".to_owned());
            return;
        }

        let mut save_error = None;
        if let Err(error) = settings::save_word_terms(&self.terms_input) {
            save_error = Some(error);
        }
        if let Err(error) = settings::save_word_replacement(&self.replacement_input) {
            save_error = Some(error);
        }

        let excluded_part = if self.include_comments {
            None
        } else {
            self.document.comments_part_index()
        };
        let manual: Vec<Suggestion> = self
            .suggestions
            .iter()
            .filter(|suggestion| suggestion.manual && Some(suggestion.part_index) != excluded_part)
            .cloned()
            .collect();
        let all: Vec<Suggestion> = word::scan_parts(self.document.parts(), &terms, &manual)
            .into_iter()
            .filter(|suggestion| Some(suggestion.part_index) != excluded_part)
            .collect();
        let automatic_count = all.iter().filter(|suggestion| !suggestion.manual).count();
        self.suggestions = all;

        self.error = save_error;
        self.notice = Some(if automatic_count == 0 && manual.is_empty() {
            "No matches found for the current terms.".to_owned()
        } else {
            format!(
                "Found {} automatic {}; {} manual {} kept.",
                automatic_count,
                if automatic_count == 1 {
                    "suggestion"
                } else {
                    "suggestions"
                },
                manual.len(),
                if manual.len() == 1 { "mark" } else { "marks" }
            )
        });
    }

    fn mark_selection(&mut self) {
        let Some(selection) = self.selected.take() else {
            self.notice = Some("Select text in the document first.".to_owned());
            return;
        };

        let Some(block) = self
            .document
            .parts()
            .get(selection.part_index)
            .and_then(|part| part.blocks.get(selection.block_index))
        else {
            return;
        };

        let chars: Vec<char> = block.text.chars().collect();
        if selection.start >= selection.end || selection.end > chars.len() {
            self.notice = Some("Select text in the document first.".to_owned());
            return;
        }
        let original: String = chars[selection.start..selection.end].iter().collect();
        if original.trim().is_empty() {
            self.notice = Some("Select non-whitespace text to mark.".to_owned());
            return;
        }

        self.suggestions.retain(|existing| {
            !(existing.part_index == selection.part_index
                && existing.block_index == selection.block_index
                && existing.start < selection.end
                && selection.start < existing.end)
        });
        self.suggestions.push(Suggestion {
            part_index: selection.part_index,
            block_index: selection.block_index,
            start: selection.start,
            end: selection.end,
            original,
            replacement_override: None,
            accepted: true,
            manual: true,
        });
        self.suggestions.sort_by_key(|suggestion| {
            (
                suggestion.part_index,
                suggestion.block_index,
                suggestion.start,
                suggestion.end,
            )
        });

        self.error = None;
        self.notice =
            Some("Added manual anonymization suggestion for the selected text.".to_owned());
    }

    fn export(&mut self) {
        self.error = None;

        if self.accepted_count() == 0 {
            self.notice = Some("No accepted suggestions to apply.".to_owned());
            return;
        }

        let extension = self.document.export_extension();
        let mut dialog = rfd::FileDialog::new()
            .set_title(self.document.export_dialog_title())
            .add_filter(self.document.export_filter_name(), &[extension])
            .set_file_name(self.document.default_export_file_name());
        let directory = self.last_dir.clone().or_else(|| {
            self.document
                .path()
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf)
        });
        if let Some(directory) = directory {
            dialog = dialog.set_directory(directory);
        }
        let Some(chosen) = dialog.save_file() else {
            return;
        };

        let path = match resolve_output_path(&chosen, extension) {
            Ok(path) => path,
            Err(error) => {
                self.error = Some(error);
                self.notice = None;
                return;
            }
        };

        let excluded_part = if self.include_comments {
            None
        } else {
            self.document.comments_part_index()
        };
        let suggestions: Vec<Suggestion> = self
            .suggestions
            .iter()
            .filter(|suggestion| Some(suggestion.part_index) != excluded_part)
            .cloned()
            .collect();
        if !suggestions.iter().any(|suggestion| suggestion.accepted) {
            self.notice = Some("No accepted suggestions to apply.".to_owned());
            return;
        }

        match self
            .document
            .export(&suggestions, &self.replacement_input, &path)
        {
            Ok(()) => {
                let _ = settings::save_word_replacement(&self.replacement_input);
                self.last_dir = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(Path::to_path_buf);
                self.notice = Some(format!("Saved anonymized copy to \"{}\".", path.display()));
            }
            Err(error) => {
                self.error = Some(error);
                self.notice = None;
            }
        }
    }
}

fn resolve_output_path(path: &Path, expected_extension: &str) -> Result<PathBuf, String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| !extension.is_empty());
    match extension.as_deref() {
        Some(extension) if extension == expected_extension => Ok(path.to_path_buf()),
        Some(other) => Err(format!(
            "Unsupported save format \".{other}\". Please save as a .{expected_extension} file."
        )),
        None => {
            let mut path = path.to_path_buf();
            path.set_extension(expected_extension);
            Ok(path)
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

fn truncate_display(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut result: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    result.push('…');
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_output_extensions() {
        assert_eq!(
            resolve_output_path(Path::new("/tmp/report.docx"), "docx").unwrap(),
            PathBuf::from("/tmp/report.docx")
        );
        assert_eq!(
            resolve_output_path(Path::new("/tmp/report"), "docx").unwrap(),
            PathBuf::from("/tmp/report.docx")
        );
        assert_eq!(
            resolve_output_path(Path::new("/tmp/report.DOCX"), "docx").unwrap(),
            PathBuf::from("/tmp/report.DOCX")
        );
        assert_eq!(
            resolve_output_path(Path::new("/tmp/report.pdf"), "pdf").unwrap(),
            PathBuf::from("/tmp/report.pdf")
        );
        assert_eq!(
            resolve_output_path(Path::new("/tmp/report"), "pdf").unwrap(),
            PathBuf::from("/tmp/report.pdf")
        );
        assert_eq!(
            resolve_output_path(Path::new("/tmp/report"), "xml").unwrap(),
            PathBuf::from("/tmp/report.xml")
        );
        let error = resolve_output_path(Path::new("/tmp/report.pdf"), "docx").unwrap_err();
        assert!(error.contains("Unsupported save format"));
        assert!(error.contains(".docx"));
    }

    #[test]
    fn truncates_long_display_text() {
        assert_eq!(truncate_display("short", 10), "short");
        assert_eq!(truncate_display("abcdefghijkl", 5), "abcd…");
    }
}
