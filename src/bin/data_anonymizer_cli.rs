use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use data_anonymizer::anonymize;
use data_anonymizer::document::{self, LoadedContent};
use data_anonymizer::export;
use data_anonymizer::import::{FileFormat, LoadedFile};
use data_anonymizer::pdf::{self, PdfDocument};
use data_anonymizer::settings;
use data_anonymizer::word::{self, Suggestion, WordDocument};
use data_anonymizer::xml::{self, XmlDocument};

#[derive(Debug, Parser)]
#[command(
    name = "data_anonymizer_cli",
    version,
    about = "Anonymize Excel, CSV, Word, PDF, and XML files from the terminal",
    long_about = "Run Data Anonymizer without a GUI. Use --input/--output to anonymize a file, or use the `terms` and `replacement` helper commands to manage the saved settings shared with the GUI.",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Input file (.xlsx, .csv, .docx, .pdf, or .xml)
    #[arg(short, long, value_name = "FILE")]
    input: Option<PathBuf>,

    /// Output file. Defaults to <input>_anonymized.<ext> next to the input
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,

    /// Overwrite an existing output file (the input file is never overwritten)
    #[arg(long)]
    force: bool,

    /// Report what would be anonymized without writing a file
    #[arg(long)]
    dry_run: bool,

    /// One-off search terms for this run; repeat the flag to provide more. For tables, comma/newline separated; for documents, one term per line (Term => Replacement supported). Overrides the saved list
    #[arg(long = "terms", value_name = "TEXT")]
    terms: Vec<String>,

    /// Read one-off search terms from a file for this run (does not modify saved settings)
    #[arg(long = "terms-file", value_name = "FILE")]
    terms_file: Option<PathBuf>,

    /// One-off document replacement value for this run (defaults to the saved replacement value)
    #[arg(long, value_name = "TEXT")]
    replacement: Option<String>,

    /// Primary key column header for table inputs; repeat the flag for a composite key. Defaults to the first column
    #[arg(long = "primary-key", value_name = "COLUMN")]
    primary_keys: Vec<String>,

    /// 1-based original header row number for .xlsx/.csv inputs
    #[arg(long, value_name = "ROW")]
    header_row: Option<usize>,

    /// Required for .xml input: use Table or Document mode
    #[arg(long, value_enum, value_name = "MODE")]
    xml_mode: Option<XmlModeArg>,

    /// In XML Document mode, leave XML comments unchanged and exclude them from scanning
    #[arg(long)]
    exclude_comments: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum XmlModeArg {
    Table,
    Document,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TermList {
    Spreadsheet,
    Document,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// View or modify the saved keyword/term lists shared with the GUI
    Terms {
        #[command(subcommand)]
        command: TermsCommand,
    },
    /// View or modify the saved document replacement value
    Replacement {
        #[command(subcommand)]
        command: ReplacementCommand,
    },
}

#[derive(Debug, Subcommand)]
enum TermsCommand {
    /// Print the saved term list(s)
    List {
        /// Which list to print; if omitted, both lists are printed
        #[arg(long, value_enum, value_name = "LIST")]
        list: Option<TermList>,
    },
    /// Append one or more terms to a saved list
    Add {
        /// Which list to modify
        #[arg(long, value_enum, value_name = "LIST")]
        list: TermList,
        /// Term(s) to add; for document terms, line syntax Term => Replacement is supported
        #[arg(
            value_name = "TERM",
            num_args = 1..,
            required_unless_present = "file",
            conflicts_with = "file"
        )]
        terms: Vec<String>,
        /// Read terms to append from a file
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Replace a saved list with the supplied terms
    Set {
        /// Which list to replace
        #[arg(long, value_enum, value_name = "LIST")]
        list: TermList,
        /// Replacement term(s) for the entire list
        #[arg(
            value_name = "TERM",
            num_args = 1..,
            required_unless_present = "file",
            conflicts_with = "file"
        )]
        terms: Vec<String>,
        /// Read the replacement list from a file
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Remove one or more terms from a saved list
    Remove {
        /// Which list to modify
        #[arg(long, value_enum, value_name = "LIST")]
        list: TermList,
        /// Term name(s) to remove
        #[arg(value_name = "TERM", num_args = 1.., required = true)]
        terms: Vec<String>,
    },
    /// Reset a saved list to its built-in default terms
    Reset {
        /// Which list to reset
        #[arg(long, value_enum, value_name = "LIST")]
        list: TermList,
    },
}

#[derive(Debug, Subcommand)]
enum ReplacementCommand {
    /// Print the saved document replacement value
    Get,
    /// Set the document replacement value
    Set {
        #[arg(value_name = "VALUE")]
        value: String,
    },
    /// Reset the document replacement value to its default
    Reset,
}

fn main() -> ExitCode {
    let mut cli = Cli::parse();
    if let Some(command) = cli.command.take() {
        let result = match command {
            Command::Terms { command } => run_terms(command),
            Command::Replacement { command } => run_replacement(command),
        };
        return finish(result);
    }
    if cli.input.is_none() {
        let mut command = Cli::command();
        let _ = command.print_help();
        return finish(Err(
            "--input <FILE> is required (or use a helper command such as `terms`).".to_owned(),
        ));
    }
    finish(run_anonymize(cli))
}

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(1)
        }
    }
}

// ---------------------------------------------------------------------------
// Anonymization
// ---------------------------------------------------------------------------

fn run_anonymize(cli: Cli) -> Result<(), String> {
    let input = cli
        .input
        .clone()
        .ok_or_else(|| "--input <FILE> is required.".to_owned())?;
    let one_off_terms = collect_one_off_terms(&cli)?;
    let loaded = document::load_content(&input)?;

    match loaded {
        LoadedContent::Spreadsheet(file) => {
            if cli.xml_mode.is_some() {
                return Err("--xml-mode is only valid for .xml input.".to_owned());
            }
            reject_document_only_flags(&cli)?;
            run_spreadsheet(file, &input, &cli, one_off_terms.as_deref())
        }
        LoadedContent::Word(document) => {
            reject_word_pdf_flags(&cli)?;
            run_word(document, &input, &cli, one_off_terms.as_deref())
        }
        LoadedContent::Pdf(document) => {
            reject_word_pdf_flags(&cli)?;
            run_pdf(document, &input, &cli, one_off_terms.as_deref())
        }
        LoadedContent::Xml(document) => {
            let mode = cli.xml_mode.ok_or_else(|| {
                "XML input requires --xml-mode table or --xml-mode document.".to_owned()
            })?;
            match mode {
                XmlModeArg::Table => {
                    reject_document_only_flags(&cli)?;
                    if cli.header_row.is_some() {
                        return Err(
                            "--header-row is not supported for XML input. Use Document mode or omit it."
                                .to_owned(),
                        );
                    }
                    run_xml_table(document, &input, &cli, one_off_terms.as_deref())
                }
                XmlModeArg::Document => {
                    reject_xml_document_flags(&cli)?;
                    run_xml_document(document, &input, &cli, one_off_terms.as_deref())
                }
            }
        }
    }
}

fn reject_document_only_flags(cli: &Cli) -> Result<(), String> {
    if cli.replacement.is_some() {
        return Err(
            "--replacement is only supported for .docx, .pdf, and XML Document mode inputs."
                .to_owned(),
        );
    }
    if cli.exclude_comments {
        return Err("--exclude-comments is only supported for XML Document mode.".to_owned());
    }
    Ok(())
}

fn reject_word_pdf_flags(cli: &Cli) -> Result<(), String> {
    if cli.xml_mode.is_some() {
        return Err("--xml-mode is only valid for .xml input.".to_owned());
    }
    reject_table_document_flags(cli)?;
    if cli.exclude_comments {
        return Err("--exclude-comments is only supported for XML Document mode.".to_owned());
    }
    Ok(())
}

fn reject_xml_document_flags(cli: &Cli) -> Result<(), String> {
    reject_table_document_flags(cli)
}

fn reject_table_document_flags(cli: &Cli) -> Result<(), String> {
    if !cli.primary_keys.is_empty() {
        return Err(
            "--primary-key is only valid for table inputs (.xlsx, .csv, or XML Table mode)."
                .to_owned(),
        );
    }
    if cli.header_row.is_some() {
        return Err("--header-row is only valid for .xlsx and .csv inputs.".to_owned());
    }
    Ok(())
}

fn collect_one_off_terms(cli: &Cli) -> Result<Option<String>, String> {
    let mut parts = Vec::new();
    if let Some(path) = &cli.terms_file {
        parts.push(read_text_file(path)?);
    }
    parts.extend(cli.terms.iter().cloned());
    if parts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parts.join("\n")))
    }
}

fn read_text_file(path: &Path) -> Result<String, String> {
    let content = fs::read_to_string(path)
        .map_err(|error| format!("Could not read \"{}\": {error}", path.display()))?;
    Ok(content
        .strip_prefix('\u{feff}')
        .unwrap_or(&content)
        .to_owned())
}

struct TableSummary {
    groups: usize,
    matched_columns: usize,
    cells: usize,
}

fn run_spreadsheet(
    mut file: LoadedFile,
    input: &Path,
    cli: &Cli,
    one_off_terms: Option<&str>,
) -> Result<(), String> {
    let summary =
        anonymize_table_file(&mut file, one_off_terms, &cli.primary_keys, cli.header_row)?;
    let default_name = export::default_save_file_name(&file);
    let (output_path, chosen_format) =
        resolve_table_output(cli.output.as_deref(), input, &default_name, file.format)?;
    validate_output_path(input, &output_path, cli.force, cli.dry_run)?;

    if cli.dry_run {
        print_table_summary(
            input,
            &output_path,
            &summary,
            file.format == FileFormat::Xml,
            true,
        );
        return Ok(());
    }
    ensure_table_changes(&summary)?;
    if chosen_format == FileFormat::Csv && file.sheets.len() != 1 {
        return Err(
            "CSV output is only supported for single-sheet workbooks; use .xlsx output or a single-sheet input."
                .to_owned(),
        );
    }
    export::save_copy(&output_path, chosen_format, &file, 0)?;
    print_table_summary(input, &output_path, &summary, false, false);
    Ok(())
}

fn run_xml_table(
    document: XmlDocument,
    input: &Path,
    cli: &Cli,
    one_off_terms: Option<&str>,
) -> Result<(), String> {
    let mut loaded = document.to_loaded_file();
    if loaded.sheets.is_empty() {
        return Err(
            "No repeated record groups were detected in the XML file. Use --xml-mode document instead."
                .to_owned(),
        );
    }
    let summary = anonymize_table_file(&mut loaded, one_off_terms, &cli.primary_keys, None)?;
    let default_name = export::default_save_file_name(&loaded);
    let (output_path, _) =
        resolve_table_output(cli.output.as_deref(), input, &default_name, loaded.format)?;
    validate_output_path(input, &output_path, cli.force, cli.dry_run)?;

    if cli.dry_run {
        print_table_summary(input, &output_path, &summary, true, true);
        return Ok(());
    }
    ensure_table_changes(&summary)?;
    xml::export_table(&document, &loaded, &output_path)?;
    print_table_summary(input, &output_path, &summary, true, false);
    Ok(())
}

fn anonymize_table_file(
    file: &mut LoadedFile,
    one_off_terms: Option<&str>,
    primary_key_overrides: &[String],
    header_row: Option<usize>,
) -> Result<TableSummary, String> {
    if let Some(row_number) = header_row {
        for sheet in &mut file.sheets {
            if sheet.raw_rows.is_empty() {
                continue;
            }
            if row_number < sheet.first_row || row_number > sheet.last_row_number() {
                return Err(format!(
                    "Header row {row_number} is out of range for sheet \"{}\" (available rows {}–{}).",
                    sheet.name,
                    sheet.first_row,
                    sheet.last_row_number()
                ));
            }
            let raw_index = row_number - sheet.first_row;
            sheet.set_header_row(raw_index);
        }
    }

    let mut primary_keys: Vec<Vec<bool>> = file
        .sheets
        .iter()
        .map(|sheet| default_primary_key(sheet.table.columns.len()))
        .collect();

    if !primary_key_overrides.is_empty() {
        let mut applied = 0usize;
        for (sheet_index, sheet) in file.sheets.iter().enumerate() {
            if sheet.table.columns.is_empty() {
                continue;
            }
            let mut flags = vec![false; sheet.table.columns.len()];
            for name in primary_key_overrides {
                let matches: Vec<usize> = sheet
                    .table
                    .columns
                    .iter()
                    .enumerate()
                    .filter_map(|(index, column)| (column == name).then_some(index))
                    .collect();
                match matches.as_slice() {
                    [] => {
                        return Err(format!(
                            "Primary key column \"{name}\" was not found in sheet \"{}\". Available columns: {}",
                            sheet.name,
                            sheet.table.columns.join(", ")
                        ));
                    }
                    [index] => flags[*index] = true,
                    _ => {
                        return Err(format!(
                            "Primary key column \"{name}\" is ambiguous in sheet \"{}\".",
                            sheet.name
                        ));
                    }
                }
            }
            primary_keys[sheet_index] = flags;
            applied += 1;
        }
        if applied == 0 {
            return Err("--primary-key cannot be applied because no sheet has columns.".to_owned());
        }
    }

    let terms_text = one_off_terms
        .map(str::to_owned)
        .unwrap_or_else(settings::load_terms);
    let terms = anonymize::parse_terms(&terms_text);
    if terms.is_empty() {
        return Err(
            "The spreadsheet search-term list is empty. Add terms or pass --terms/--terms-file."
                .to_owned(),
        );
    }

    let columns_per_sheet: Vec<&[String]> = file
        .sheets
        .iter()
        .map(|sheet| sheet.table.columns.as_slice())
        .collect();
    let marks = anonymize::matching_marks(&columns_per_sheet, &primary_keys, &terms);

    let mut matched_columns = 0usize;
    let mut total_cells = 0usize;
    for (sheet_index, sheet) in file.sheets.iter_mut().enumerate() {
        let marked_indices: Vec<usize> = marks
            .get(sheet_index)
            .map(|flags| {
                flags
                    .iter()
                    .enumerate()
                    .filter_map(|(index, &flag)| flag.then_some(index))
                    .collect()
            })
            .unwrap_or_default();
        if marked_indices.is_empty() {
            continue;
        }
        matched_columns += marked_indices.len();
        let pk_indices: Vec<usize> = primary_keys
            .get(sheet_index)
            .map(|flags| {
                flags
                    .iter()
                    .enumerate()
                    .filter_map(|(index, &flag)| flag.then_some(index))
                    .collect()
            })
            .unwrap_or_default();
        let outcome = anonymize::anonymize_table(&mut sheet.table, &marked_indices, &pk_indices);
        total_cells += outcome.cells;
    }

    Ok(TableSummary {
        groups: file.sheets.len(),
        matched_columns,
        cells: total_cells,
    })
}

fn default_primary_key(column_count: usize) -> Vec<bool> {
    let mut primary_keys = vec![false; column_count];
    if let Some(first) = primary_keys.first_mut() {
        *first = true;
    }
    primary_keys
}

fn resolve_table_output(
    requested: Option<&Path>,
    input: &Path,
    default_name: &str,
    fallback_format: FileFormat,
) -> Result<(PathBuf, FileFormat), String> {
    match requested {
        Some(path) => export::resolve_export_target(path, fallback_format),
        None => Ok((default_output_path(input, default_name), fallback_format)),
    }
}

fn ensure_table_changes(summary: &TableSummary) -> Result<(), String> {
    if summary.cells > 0 {
        return Ok(());
    }
    if summary.matched_columns == 0 {
        Err("No columns matched the configured search terms; no output written.".to_owned())
    } else {
        Err("The matched columns contain no non-empty cells; no output written.".to_owned())
    }
}

fn print_table_summary(
    input: &Path,
    output_path: &Path,
    summary: &TableSummary,
    is_xml: bool,
    dry_run: bool,
) {
    let group_word = if is_xml {
        if summary.groups == 1 {
            "record group"
        } else {
            "record groups"
        }
    } else if summary.groups == 1 {
        "sheet"
    } else {
        "sheets"
    };
    if dry_run {
        println!("Dry run: no file written.");
    }
    println!("Input: {}", input.display());
    println!(
        "{}: {} {}",
        if is_xml { "XML table" } else { "Workbook" },
        summary.groups,
        group_word
    );
    println!("Matched columns: {}", summary.matched_columns);
    if dry_run {
        println!("Cells that would be anonymized: {}", summary.cells);
        if summary.cells > 0 {
            println!("Would write: {}", output_path.display());
        } else {
            println!("No matching cells would be anonymized; no output would be written.");
        }
    } else {
        println!("Anonymized non-empty cells: {}", summary.cells);
        println!("Output: {}", output_path.display());
    }
}

fn run_word(
    document: WordDocument,
    input: &Path,
    cli: &Cli,
    one_off_terms: Option<&str>,
) -> Result<(), String> {
    let (terms, replacement) =
        document_terms_and_replacement(one_off_terms, cli.replacement.as_deref())?;
    let suggestions = word::scan_parts(&document.parts, &terms, &[]);
    let default_name = word::default_export_file_name(&document);
    let output_path = resolve_document_output(cli.output.as_deref(), input, &default_name, "docx")?;
    if !handle_document_run(
        input,
        &output_path,
        suggestions.len(),
        "Word document",
        cli.force,
        cli.dry_run,
    )? {
        return Ok(());
    }
    word::export_docx(&document, &suggestions, &replacement, &output_path)?;
    print_document_summary(input, &output_path, suggestions.len());
    Ok(())
}

fn run_pdf(
    document: PdfDocument,
    input: &Path,
    cli: &Cli,
    one_off_terms: Option<&str>,
) -> Result<(), String> {
    let (terms, replacement) =
        document_terms_and_replacement(one_off_terms, cli.replacement.as_deref())?;
    let suggestions = word::scan_parts(&document.parts, &terms, &[]);
    let default_name = pdf::default_export_file_name(&document);
    let output_path = resolve_document_output(cli.output.as_deref(), input, &default_name, "pdf")?;
    if !handle_document_run(
        input,
        &output_path,
        suggestions.len(),
        "PDF document",
        cli.force,
        cli.dry_run,
    )? {
        return Ok(());
    }
    pdf::export_pdf(&document, &suggestions, &replacement, &output_path)?;
    print_document_summary(input, &output_path, suggestions.len());
    Ok(())
}

fn run_xml_document(
    document: XmlDocument,
    input: &Path,
    cli: &Cli,
    one_off_terms: Option<&str>,
) -> Result<(), String> {
    let (terms, replacement) =
        document_terms_and_replacement(one_off_terms, cli.replacement.as_deref())?;
    let all_suggestions: Vec<Suggestion> = word::scan_parts(&document.parts, &terms, &[]);
    let suggestions: Vec<Suggestion> = if cli.exclude_comments {
        let comments_part = document.comments_part_index();
        all_suggestions
            .into_iter()
            .filter(|suggestion| Some(suggestion.part_index) != comments_part)
            .collect()
    } else {
        all_suggestions
    };
    let default_name = xml::default_export_file_name(&document);
    let output_path = resolve_document_output(cli.output.as_deref(), input, &default_name, "xml")?;
    if !handle_document_run(
        input,
        &output_path,
        suggestions.len(),
        "XML document",
        cli.force,
        cli.dry_run,
    )? {
        return Ok(());
    }
    xml::export_document(&document, &suggestions, &replacement, &output_path)?;
    print_document_summary(input, &output_path, suggestions.len());
    Ok(())
}

fn document_terms_and_replacement(
    one_off_terms: Option<&str>,
    replacement_override: Option<&str>,
) -> Result<(Vec<word::WordTerm>, String), String> {
    let terms_text = one_off_terms
        .map(str::to_owned)
        .unwrap_or_else(settings::load_word_terms);
    let terms = word::parse_word_terms(&terms_text);
    if terms.is_empty() {
        return Err(
            "The document search-term list is empty. Add terms or pass --terms/--terms-file."
                .to_owned(),
        );
    }
    let replacement = replacement_override
        .map(str::to_owned)
        .unwrap_or_else(settings::load_word_replacement);
    Ok((terms, replacement))
}

fn resolve_document_output(
    requested: Option<&Path>,
    input: &Path,
    default_name: &str,
    expected_extension: &str,
) -> Result<PathBuf, String> {
    match requested {
        Some(path) => resolve_output_extension(path, expected_extension),
        None => Ok(default_output_path(input, default_name)),
    }
}

fn resolve_output_extension(path: &Path, expected_extension: &str) -> Result<PathBuf, String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| !extension.is_empty());
    match extension.as_deref() {
        Some(extension) if extension == expected_extension => Ok(path.to_path_buf()),
        Some(other) => Err(format!(
            "Unsupported output format \".{other}\". Please save as a .{expected_extension} file."
        )),
        None => {
            let mut path = path.to_path_buf();
            path.set_extension(expected_extension);
            Ok(path)
        }
    }
}

fn default_output_path(input: &Path, default_name: &str) -> PathBuf {
    input.with_file_name(default_name)
}

fn handle_document_run(
    input: &Path,
    output_path: &Path,
    suggestion_count: usize,
    kind: &str,
    force: bool,
    dry_run: bool,
) -> Result<bool, String> {
    validate_output_path(input, output_path, force, dry_run)?;
    if dry_run {
        println!("Dry run: no file written.");
        println!("Input: {}", input.display());
        println!("{kind} suggestions that would be applied: {suggestion_count}");
        if suggestion_count > 0 {
            println!("Would write: {}", output_path.display());
        } else {
            println!("No matching suggestions; no output would be written.");
        }
        return Ok(false);
    }
    if suggestion_count == 0 {
        return Err(
            "No matches found for the configured search terms; no output written.".to_owned(),
        );
    }
    Ok(true)
}

fn print_document_summary(input: &Path, output_path: &Path, suggestion_count: usize) {
    println!("Input: {}", input.display());
    println!("Applied suggestions: {suggestion_count}");
    println!("Output: {}", output_path.display());
}

fn validate_output_path(
    input: &Path,
    output: &Path,
    force: bool,
    dry_run: bool,
) -> Result<(), String> {
    if same_file(input, output) {
        return Err(
            "The output path must be different from the input file; the original file is never overwritten."
                .to_owned(),
        );
    }
    if output.exists() && output.is_dir() {
        return Err(format!(
            "Output path \"{}\" is a directory.",
            output.display()
        ));
    }
    if !dry_run && output.exists() && !force {
        return Err(format!(
            "Output file \"{}\" already exists. Use --force to overwrite it.",
            output.display()
        ));
    }
    Ok(())
}

fn same_file(first: &Path, second: &Path) -> bool {
    if first == second {
        return true;
    }
    match (fs::canonicalize(first), fs::canonicalize(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Terms and replacement settings
// ---------------------------------------------------------------------------

fn run_terms(command: TermsCommand) -> Result<(), String> {
    match command {
        TermsCommand::List { list } => {
            match list {
                Some(TermList::Spreadsheet) => println!("{}", settings::load_terms()),
                Some(TermList::Document) => println!("{}", settings::load_word_terms()),
                None => {
                    println!("Spreadsheet terms:\n{}", settings::load_terms());
                    println!("\nDocument terms:\n{}", settings::load_word_terms());
                }
            }
            Ok(())
        }
        TermsCommand::Add { list, terms, file } => {
            let input = collect_term_text(&terms, file.as_deref())?;
            match list {
                TermList::Spreadsheet => add_spreadsheet_terms(&input),
                TermList::Document => add_document_terms(&input),
            }
        }
        TermsCommand::Set { list, terms, file } => {
            let input = collect_term_text(&terms, file.as_deref())?;
            match list {
                TermList::Spreadsheet => set_spreadsheet_terms(&input),
                TermList::Document => set_document_terms(&input),
            }
        }
        TermsCommand::Remove { list, terms } => match list {
            TermList::Spreadsheet => remove_spreadsheet_terms(&terms),
            TermList::Document => remove_document_terms(&terms),
        },
        TermsCommand::Reset { list } => match list {
            TermList::Spreadsheet => {
                settings::save_terms(anonymize::DEFAULT_TERMS)?;
                println!("Reset spreadsheet terms to defaults.");
                Ok(())
            }
            TermList::Document => {
                settings::save_word_terms(word::DEFAULT_WORD_TERMS)?;
                println!("Reset document terms to defaults.");
                Ok(())
            }
        },
    }
}

fn collect_term_text(terms: &[String], file: Option<&Path>) -> Result<String, String> {
    let mut parts = Vec::new();
    if let Some(path) = file {
        parts.push(read_text_file(path)?);
    }
    parts.extend(terms.iter().cloned());
    if parts.is_empty() {
        return Err("Enter at least one term.".to_owned());
    }
    Ok(parts.join("\n"))
}

fn parse_spreadsheet_terms(input: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    for part in input.split([',', '\n', '\r']) {
        let term = part.trim();
        if term.is_empty() {
            continue;
        }
        let key = term.to_lowercase();
        if seen.insert(key) {
            terms.push(term.to_owned());
        }
    }
    terms
}

fn add_spreadsheet_terms(input: &str) -> Result<(), String> {
    let existing = settings::load_terms();
    let mut terms = parse_spreadsheet_terms(&existing);
    let mut seen: HashSet<String> = terms.iter().map(|term| term.to_lowercase()).collect();
    let mut added = 0usize;
    for term in parse_spreadsheet_terms(input) {
        let key = term.to_lowercase();
        if seen.insert(key) {
            terms.push(term);
            added += 1;
        }
    }
    if added > 0 {
        settings::save_terms(&terms.join(", "))?;
    }
    println!(
        "Added {added} spreadsheet term{}; {} term{} saved.",
        plural(added),
        terms.len(),
        plural(terms.len())
    );
    Ok(())
}

fn set_spreadsheet_terms(input: &str) -> Result<(), String> {
    let terms = parse_spreadsheet_terms(input);
    if terms.is_empty() {
        return Err("Enter at least one spreadsheet term.".to_owned());
    }
    settings::save_terms(&terms.join(", "))?;
    println!(
        "Saved {} spreadsheet term{}.",
        terms.len(),
        plural(terms.len())
    );
    Ok(())
}

fn remove_spreadsheet_terms(terms: &[String]) -> Result<(), String> {
    let existing = parse_spreadsheet_terms(&settings::load_terms());
    let remove_keys: HashSet<String> = parse_spreadsheet_terms(&terms.join("\n"))
        .into_iter()
        .map(|term| term.to_lowercase())
        .collect();
    let before = existing.len();
    let kept: Vec<String> = existing
        .into_iter()
        .filter(|term| !remove_keys.contains(&term.to_lowercase()))
        .collect();
    let removed = before - kept.len();
    if removed > 0 {
        settings::save_terms(&kept.join(", "))?;
    }
    println!(
        "Removed {removed} spreadsheet term{}; {} term{} saved.",
        plural(removed),
        kept.len(),
        plural(kept.len())
    );
    Ok(())
}

fn document_term_key(line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let term = line.split_once("=>").map_or(line, |(left, _)| left.trim());
    (!term.is_empty()).then_some(term.to_lowercase())
}

fn normalized_document_lines(input: &str, keep_comments: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut seen = HashSet::new();
    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if keep_comments {
                lines.push(line.to_owned());
            }
            continue;
        }
        let Some(key) = document_term_key(line) else {
            continue;
        };
        if seen.insert(key) {
            lines.push(line.to_owned());
        }
    }
    lines
}

fn document_term_count(lines: &[String]) -> usize {
    lines
        .iter()
        .filter_map(|line| document_term_key(line))
        .count()
}

fn add_document_terms(input: &str) -> Result<(), String> {
    let existing = settings::load_word_terms();
    let mut lines: Vec<String> = existing
        .lines()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    let mut seen: HashSet<String> = lines
        .iter()
        .filter_map(|line| document_term_key(line))
        .collect();
    let mut added = 0usize;
    for line in normalized_document_lines(input, false) {
        let Some(key) = document_term_key(&line) else {
            continue;
        };
        if seen.insert(key) {
            lines.push(line);
            added += 1;
        }
    }
    if added > 0 {
        settings::save_word_terms(&lines.join("\n"))?;
    }
    let total = document_term_count(&lines);
    println!(
        "Added {added} document term{}; {total} term{} saved.",
        plural(added),
        plural(total)
    );
    Ok(())
}

fn set_document_terms(input: &str) -> Result<(), String> {
    let lines = normalized_document_lines(input, true);
    let count = document_term_count(&lines);
    if count == 0 {
        return Err("Enter at least one document term.".to_owned());
    }
    settings::save_word_terms(&lines.join("\n"))?;
    println!("Saved {count} document term{}.", plural(count));
    Ok(())
}

fn remove_document_terms(terms: &[String]) -> Result<(), String> {
    let remove_keys: HashSet<String> = terms
        .iter()
        .flat_map(|value| value.lines())
        .filter_map(document_term_key)
        .collect();
    let existing = settings::load_word_terms();
    let mut lines = Vec::new();
    let mut removed = 0usize;
    for raw_line in existing.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(key) = document_term_key(line)
            && remove_keys.contains(&key)
        {
            removed += 1;
            continue;
        }
        lines.push(line.to_owned());
    }
    if removed > 0 {
        settings::save_word_terms(&lines.join("\n"))?;
    }
    let remaining = document_term_count(&lines);
    println!(
        "Removed {removed} document term{}; {remaining} term{} saved.",
        plural(removed),
        plural(remaining)
    );
    Ok(())
}

fn run_replacement(command: ReplacementCommand) -> Result<(), String> {
    match command {
        ReplacementCommand::Get => {
            println!("{}", settings::load_word_replacement());
            Ok(())
        }
        ReplacementCommand::Set { value } => {
            settings::save_word_replacement(&value)?;
            println!("Document replacement value set to \"{value}\".");
            Ok(())
        }
        ReplacementCommand::Reset => {
            settings::save_word_replacement(word::DEFAULT_WORD_REPLACEMENT)?;
            println!(
                "Document replacement value reset to \"{}\".",
                word::DEFAULT_WORD_REPLACEMENT
            );
            Ok(())
        }
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}
