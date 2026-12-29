use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::{BytesRef, BytesStart, Event};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

pub const DEFAULT_WORD_REPLACEMENT: &str = "[REDACTED]";
pub const DEFAULT_WORD_TERMS: &str = "[NAME]
[ADDRESS]
[PHONE]
[EMAIL]
{{name}}
{{address}}
{{phone}}
{{email}}
John Doe => [PERSON]
Jane Doe => [PERSON]
Main Street 1 => [ADDRESS]
Example GmbH => [ORGANIZATION]";

#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageEntry {
    name: String,
    data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordDocument {
    pub path: PathBuf,
    pub file_name: String,
    pub parts: Vec<DocumentPart>,
    entries: Vec<PackageEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentPart {
    pub entry_name: String,
    pub label: String,
    pub blocks: Vec<DocumentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentBlock {
    pub location: String,
    pub text: String,
}

pub fn load_docx(path: &Path) -> Result<WordDocument, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("Could not open \"{}\": {error}", path.display()))?;
    parse_docx_bytes(path, bytes)
        .map_err(|error| format!("Could not read \"{}\": {error}", path.display()))
}

fn parse_docx_bytes(path: &Path, bytes: Vec<u8>) -> Result<WordDocument, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("Not a valid .docx file: {error}"))?;
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|error| format!("Could not read archive entry: {error}"))?;
        let name = file
            .name()
            .map_err(|error| format!("Could not read archive entry name: {error}"))?
            .into_owned();
        if name.ends_with('/') {
            continue;
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|error| format!("Could not read \"{name}\": {error}"))?;
        entries.push(PackageEntry { name, data });
    }

    if !entries
        .iter()
        .any(|entry| entry.name == "word/document.xml")
    {
        return Err(
            "The selected file is not a valid Word document (missing word/document.xml)."
                .to_owned(),
        );
    }

    let mut part_candidates: Vec<(u8, u32, String, &PackageEntry)> = entries
        .iter()
        .filter_map(|entry| {
            part_kind(&entry.name).map(|(kind, number, label)| (kind, number, label, entry))
        })
        .collect();
    part_candidates.sort_by_key(|(kind, number, _, _)| (*kind, *number));

    let mut parts = Vec::new();
    for (_, _, label, entry) in part_candidates {
        let xml = decode_xml_bytes(&entry.data)?;
        let blocks = extract_blocks(&xml, &label, &entry.name)?;
        if blocks.is_empty() {
            continue;
        }
        parts.push(DocumentPart {
            entry_name: entry.name.clone(),
            label,
            blocks,
        });
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| path.display().to_string(), str::to_owned);
    Ok(WordDocument {
        path: path.to_path_buf(),
        file_name,
        parts,
        entries,
    })
}

fn part_kind(entry_name: &str) -> Option<(u8, u32, String)> {
    if entry_name == "word/document.xml" {
        return Some((0, 0, "Document".to_owned()));
    }
    if let Some(rest) = entry_name
        .strip_prefix("word/header")
        .and_then(|rest| rest.strip_suffix(".xml"))
    {
        let number = rest.parse::<u32>().unwrap_or(0);
        let label = if number > 0 {
            format!("Header {number}")
        } else {
            "Header".to_owned()
        };
        return Some((1, number, label));
    }
    if let Some(rest) = entry_name
        .strip_prefix("word/footer")
        .and_then(|rest| rest.strip_suffix(".xml"))
    {
        let number = rest.parse::<u32>().unwrap_or(0);
        let label = if number > 0 {
            format!("Footer {number}")
        } else {
            "Footer".to_owned()
        };
        return Some((2, number, label));
    }
    match entry_name {
        "word/footnotes.xml" => Some((3, 0, "Footnotes".to_owned())),
        "word/endnotes.xml" => Some((4, 0, "Endnotes".to_owned())),
        "word/comments.xml" => Some((5, 0, "Comments".to_owned())),
        _ => None,
    }
}

fn decode_xml_bytes(bytes: &[u8]) -> Result<String, String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = std::str::from_utf8(bytes)
        .map_err(|error| format!("Document XML is not valid UTF-8: {error}"))?;
    Ok(text.to_owned())
}

// ---------------------------------------------------------------------------
// XML DOM
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct XmlDocument {
    root: XmlElement,
}

#[derive(Debug, Clone)]
struct XmlElement {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<XmlChild>,
    self_closing: bool,
}

#[derive(Debug, Clone)]
enum XmlChild {
    Element(XmlElement),
    Text(String),
}

fn parse_xml(xml: &str) -> Result<XmlDocument, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut root: Option<XmlElement> = None;
    let mut stack: Vec<XmlElement> = Vec::new();

    loop {
        let event = reader
            .read_event()
            .map_err(|error| format!("Malformed XML: {error}"))?;
        match event {
            Event::Start(start) => {
                stack.push(new_element(&start)?);
            }
            Event::Empty(start) => {
                let mut element = new_element(&start)?;
                element.self_closing = true;
                attach_element(&mut stack, &mut root, element);
            }
            Event::End(_) => {
                let element = stack
                    .pop()
                    .ok_or_else(|| "Malformed XML: unexpected closing tag.".to_owned())?;
                attach_element(&mut stack, &mut root, element);
            }
            Event::Text(text) => {
                let content = text.xml10_content();
                if !content.is_empty() {
                    append_text(&mut stack, &content);
                }
            }
            Event::GeneralRef(reference) => {
                let resolved = resolve_reference(&reference);
                append_text(&mut stack, &resolved);
            }
            Event::CData(cdata) => {
                let content = cdata.into_inner();
                if !content.is_empty() {
                    append_text(&mut stack, &content);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    let root = root.ok_or_else(|| "Malformed XML: missing root element.".to_owned())?;
    Ok(XmlDocument { root })
}

fn new_element(start: &BytesStart<'_>) -> Result<XmlElement, String> {
    let name = start.name().0.to_owned();
    let mut attributes = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| format!("Invalid XML attribute: {error}"))?;
        let key = attribute.key.0.to_owned();
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|error| format!("Invalid XML attribute value: {error}"))?
            .into_owned();
        attributes.push((key, value));
    }
    Ok(XmlElement {
        name,
        attributes,
        children: Vec::new(),
        self_closing: false,
    })
}

fn resolve_reference(reference: &BytesRef<'_>) -> String {
    if let Ok(Some(character)) = reference.resolve_char_ref() {
        return character.to_string();
    }
    match reference.as_ref() {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        other => format!("&{other};"),
    }
}

fn attach_element(stack: &mut [XmlElement], root: &mut Option<XmlElement>, element: XmlElement) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(XmlChild::Element(element));
    } else if root.is_none() {
        *root = Some(element);
    }
}

fn append_text(stack: &mut [XmlElement], text: &str) {
    let Some(parent) = stack.last_mut() else {
        return;
    };
    if let Some(XmlChild::Text(existing)) = parent.children.last_mut() {
        existing.push_str(text);
    } else {
        parent.children.push(XmlChild::Text(text.to_owned()));
    }
}

fn serialize_xml(document: &XmlDocument) -> String {
    let mut output = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>");
    serialize_element(&document.root, &mut output);
    output
}

fn serialize_element(element: &XmlElement, output: &mut String) {
    output.push('<');
    output.push_str(&element.name);
    for (key, value) in &element.attributes {
        output.push(' ');
        output.push_str(key);
        output.push_str("=\"");
        push_escaped_attribute(value, output);
        output.push('"');
    }
    if element.children.is_empty() && element.self_closing {
        output.push_str("/>");
        return;
    }
    output.push('>');
    for child in &element.children {
        match child {
            XmlChild::Element(child_element) => serialize_element(child_element, output),
            XmlChild::Text(text) => push_escaped_text(text, output),
        }
    }
    output.push_str("</");
    output.push_str(&element.name);
    output.push('>');
}

fn push_escaped_text(text: &str, output: &mut String) {
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            _ => output.push(character),
        }
    }
}

fn push_escaped_attribute(value: &str, output: &mut String) {
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\n' => output.push_str("&#10;"),
            '\r' => output.push_str("&#13;"),
            '\t' => output.push_str("&#9;"),
            _ => output.push(character),
        }
    }
}

fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn word_prefix(root: &XmlElement) -> String {
    for (key, value) in &root.attributes {
        if let Some(prefix) = key.strip_prefix("xmlns:")
            && value == WORD_NS
        {
            return prefix.to_owned();
        }
    }
    "w".to_owned()
}

fn attribute_by_local<'a>(element: &'a XmlElement, name: &str) -> Option<&'a str> {
    element
        .attributes
        .iter()
        .find(|(key, _)| local_name(key) == name)
        .map(|(_, value)| value.as_str())
}

fn element_text_content(element: &XmlElement) -> String {
    let mut text = String::new();
    for child in &element.children {
        if let XmlChild::Text(content) = child {
            text.push_str(content);
        }
    }
    text
}

fn set_element_text(element: &mut XmlElement, text: &str) {
    element.children.clear();
    if text.is_empty() {
        element.self_closing = true;
    } else {
        element.children.push(XmlChild::Text(text.to_owned()));
        element.self_closing = false;
    }
    let needs_preserve = text.chars().next().is_some_and(char::is_whitespace)
        || text.chars().next_back().is_some_and(char::is_whitespace);
    if needs_preserve
        && !element
            .attributes
            .iter()
            .any(|(key, value)| local_name(key) == "space" && value == "preserve")
    {
        element
            .attributes
            .push(("xml:space".to_owned(), "preserve".to_owned()));
    }
}

// ---------------------------------------------------------------------------
// Paragraph extraction / layout
// ---------------------------------------------------------------------------

struct PieceInfo {
    path: Vec<usize>,
    start: usize,
    end: usize,
    text: String,
}

struct ParagraphLayout {
    text: String,
    pieces: Vec<PieceInfo>,
}

fn layout_paragraph(paragraph: &XmlElement, prefix: &str) -> ParagraphLayout {
    let mut layout = ParagraphLayout {
        text: String::new(),
        pieces: Vec::new(),
    };
    let mut path = Vec::new();
    layout_children(paragraph, prefix, &mut path, &mut layout, false);
    layout
}

fn layout_children(
    element: &XmlElement,
    prefix: &str,
    path: &mut Vec<usize>,
    layout: &mut ParagraphLayout,
    in_run: bool,
) {
    let ppr = format!("{prefix}:pPr");
    let rpr = format!("{prefix}:rPr");
    let run = format!("{prefix}:r");
    let text_tag = format!("{prefix}:t");
    let tab = format!("{prefix}:tab");
    let br = format!("{prefix}:br");
    let cr = format!("{prefix}:cr");

    for (child_index, child) in element.children.iter().enumerate() {
        let XmlChild::Element(child_element) = child else {
            continue;
        };
        if child_element.name == ppr || child_element.name == rpr {
            continue;
        }
        let local = local_name(&child_element.name);
        if matches!(
            local,
            "drawing"
                | "pict"
                | "object"
                | "txbxContent"
                | "instrText"
                | "delText"
                | "delInstrText"
        ) {
            continue;
        }

        if child_element.name == text_tag {
            let text = element_text_content(child_element);
            let start = layout.text.chars().count();
            layout.text.push_str(&text);
            let end = start + text.chars().count();
            path.push(child_index);
            layout.pieces.push(PieceInfo {
                path: path.clone(),
                start,
                end,
                text,
            });
            path.pop();
            continue;
        }
        if in_run && child_element.name == tab {
            layout.text.push('\t');
            continue;
        }
        if in_run && (child_element.name == br || child_element.name == cr) {
            layout.text.push('\n');
            continue;
        }

        path.push(child_index);
        layout_children(
            child_element,
            prefix,
            path,
            layout,
            in_run || child_element.name == run,
        );
        path.pop();
    }
}

fn extract_blocks(
    xml: &str,
    part_label: &str,
    entry_name: &str,
) -> Result<Vec<DocumentBlock>, String> {
    let document = parse_xml(xml)?;
    let prefix = word_prefix(&document.root);
    let paragraph_tag = format!("{prefix}:p");
    let mut paragraph_counter = 0usize;
    let mut blocks = Vec::new();
    collect_blocks(
        &document.root,
        &prefix,
        &paragraph_tag,
        entry_name,
        part_label,
        &mut paragraph_counter,
        &mut blocks,
    );
    Ok(blocks)
}

#[allow(clippy::too_many_arguments)]
fn collect_blocks(
    element: &XmlElement,
    prefix: &str,
    paragraph_tag: &str,
    entry_name: &str,
    label: &str,
    paragraph_counter: &mut usize,
    blocks: &mut Vec<DocumentBlock>,
) {
    if element.name == paragraph_tag {
        *paragraph_counter += 1;
        let text = layout_paragraph(element, prefix).text;
        blocks.push(DocumentBlock {
            location: format!("{label} · paragraph {}", *paragraph_counter),
            text,
        });
        return;
    }

    let context = context_label(element, entry_name);
    let label = context.as_deref().unwrap_or(label);
    for child in &element.children {
        if let XmlChild::Element(child_element) = child {
            collect_blocks(
                child_element,
                prefix,
                paragraph_tag,
                entry_name,
                label,
                paragraph_counter,
                blocks,
            );
        }
    }
}

fn context_label(element: &XmlElement, entry_name: &str) -> Option<String> {
    let local = local_name(&element.name);
    match (entry_name, local) {
        ("word/comments.xml", "comment") => {
            if let Some(author) =
                attribute_by_local(element, "author").filter(|value| !value.is_empty())
            {
                Some(format!("Comment by {author}"))
            } else if let Some(id) = attribute_by_local(element, "id") {
                Some(format!("Comment {id}"))
            } else {
                Some("Comment".to_owned())
            }
        }
        ("word/footnotes.xml", "footnote") => Some(
            attribute_by_local(element, "id")
                .map_or_else(|| "Footnote".to_owned(), |id| format!("Footnote {id}")),
        ),
        ("word/endnotes.xml", "endnote") => Some(
            attribute_by_local(element, "id")
                .map_or_else(|| "Endnote".to_owned(), |id| format!("Endnote {id}")),
        ),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Terms and matching
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordTerm {
    pub text: String,
    pub replacement_override: Option<String>,
    pub is_tag: bool,
}

pub fn parse_word_terms(input: &str) -> Vec<WordTerm> {
    let mut terms: Vec<WordTerm> = Vec::new();
    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (term_text, replacement_override) = match line.split_once("=>") {
            Some((left, right)) => (left.trim(), Some(right.trim().to_owned())),
            None => (line, None),
        };
        if term_text.is_empty() {
            continue;
        }
        let key = term_text.to_lowercase();
        if terms
            .iter()
            .any(|existing| existing.text.to_lowercase() == key)
        {
            continue;
        }
        terms.push(WordTerm {
            text: term_text.to_owned(),
            replacement_override,
            is_tag: is_tag_term(term_text),
        });
    }
    terms
}

pub fn is_tag_term(term: &str) -> bool {
    let bytes = term.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    matches!(
        (bytes[0], bytes[bytes.len() - 1]),
        (b'[', b']') | (b'{', b'}') | (b'<', b'>')
    )
}

fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

pub fn find_term_matches(text: &str, term: &WordTerm) -> Vec<(usize, usize)> {
    let term_chars: Vec<char> = term.text.chars().collect();
    if term_chars.is_empty() {
        return Vec::new();
    }
    let term_lower: Vec<char> = term_chars
        .iter()
        .flat_map(|character| character.to_lowercase())
        .collect();
    if term_lower.is_empty() {
        return Vec::new();
    }

    let chars: Vec<char> = text.chars().collect();
    let mut lower = Vec::new();
    let mut owner = Vec::new();
    for (index, character) in chars.iter().enumerate() {
        for lower_character in character.to_lowercase() {
            lower.push(lower_character);
            owner.push(index);
        }
    }

    let check_start = !term.is_tag && is_word_char(term_chars[0]);
    let check_end = !term.is_tag && is_word_char(term_chars[term_chars.len() - 1]);
    let mut matches = Vec::new();
    if term_lower.len() > lower.len() {
        return matches;
    }

    let mut position = 0usize;
    while position + term_lower.len() <= lower.len() {
        if lower[position..position + term_lower.len()] == term_lower[..] {
            let start = owner[position];
            let end = owner[position + term_lower.len() - 1] + 1;
            let start_ok = !check_start || start == 0 || !is_word_char(chars[start - 1]);
            let end_ok = !check_end || end >= chars.len() || !is_word_char(chars[end]);
            if start_ok && end_ok {
                matches.push((start, end));
                position += term_lower.len();
                continue;
            }
        }
        position += 1;
    }
    matches
}

fn slice_chars(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

// ---------------------------------------------------------------------------
// Suggestions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub part_index: usize,
    pub block_index: usize,
    pub start: usize,
    pub end: usize,
    pub original: String,
    pub replacement_override: Option<String>,
    pub accepted: bool,
    pub manual: bool,
}

impl Suggestion {
    pub fn replacement(&self, global_replacement: &str) -> String {
        self.replacement_override
            .clone()
            .unwrap_or_else(|| global_replacement.to_owned())
    }
}

pub fn scan_parts(
    parts: &[DocumentPart],
    terms: &[WordTerm],
    manual_suggestions: &[Suggestion],
) -> Vec<Suggestion> {
    let mut results: Vec<Suggestion> = manual_suggestions.to_vec();

    for (part_index, part) in parts.iter().enumerate() {
        for (block_index, block) in part.blocks.iter().enumerate() {
            if block.text.is_empty() {
                continue;
            }

            let mut candidates: Vec<(usize, usize, usize)> = Vec::new();
            for (term_index, term) in terms.iter().enumerate() {
                for (start, end) in find_term_matches(&block.text, term) {
                    candidates.push((start, end, term_index));
                }
            }
            candidates.sort_by_key(|&(start, end, term_index)| (start, Reverse(end), term_index));

            let mut last_end = 0usize;
            for (start, end, term_index) in candidates {
                if start < last_end {
                    continue;
                }
                let overlaps_manual = results.iter().any(|existing| {
                    existing.part_index == part_index
                        && existing.block_index == block_index
                        && existing.start < end
                        && start < existing.end
                });
                if overlaps_manual {
                    continue;
                }
                results.push(Suggestion {
                    part_index,
                    block_index,
                    start,
                    end,
                    original: slice_chars(&block.text, start, end),
                    replacement_override: terms[term_index].replacement_override.clone(),
                    accepted: true,
                    manual: false,
                });
                last_end = end;
            }
        }
    }

    results.sort_by_key(|suggestion| {
        (
            suggestion.part_index,
            suggestion.block_index,
            suggestion.start,
            suggestion.end,
        )
    });
    results
}

pub fn resolve_accepted(
    suggestions: &[Suggestion],
    part_index: usize,
    block_index: usize,
) -> Vec<&Suggestion> {
    let mut candidates: Vec<&Suggestion> = suggestions
        .iter()
        .filter(|suggestion| {
            suggestion.accepted
                && suggestion.part_index == part_index
                && suggestion.block_index == block_index
                && suggestion.start < suggestion.end
        })
        .collect();
    candidates.sort_by_key(|suggestion| (suggestion.start, Reverse(suggestion.end)));

    let mut resolved = Vec::new();
    let mut last_end = 0usize;
    for suggestion in candidates {
        if suggestion.start < last_end {
            continue;
        }
        resolved.push(suggestion);
        last_end = suggestion.end;
    }
    resolved
}

// ---------------------------------------------------------------------------
// Preview and selection mapping
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewHighlight {
    pub start: usize,
    pub end: usize,
    pub kind: HighlightKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewSegment {
    pub display_start: usize,
    pub display_end: usize,
    pub original_start: usize,
    pub original_end: usize,
    pub replaced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreviewBlock {
    pub text: String,
    pub highlights: Vec<PreviewHighlight>,
    pub segments: Vec<PreviewSegment>,
}

impl PreviewBlock {
    pub fn byte_offsets(&self) -> Vec<usize> {
        let mut offsets: Vec<usize> = self.text.char_indices().map(|(index, _)| index).collect();
        offsets.push(self.text.len());
        offsets
    }

    pub fn map_selection_to_original(
        &self,
        display_start: usize,
        display_end: usize,
    ) -> Option<(usize, usize)> {
        if display_start >= display_end {
            return None;
        }
        let first = self.segments.iter().find(|segment| {
            segment.display_start <= display_start && display_start < segment.display_end
        })?;
        let last = self.segments.iter().rev().find(|segment| {
            segment.display_start < display_end && display_end <= segment.display_end
        })?;

        let original_start = if first.replaced {
            first.original_start
        } else {
            first.original_start + (display_start - first.display_start)
        };
        let original_end = if last.replaced {
            last.original_end
        } else {
            last.original_start + (display_end - last.display_start)
        };
        (original_start < original_end).then_some((original_start, original_end))
    }
}

pub fn build_preview_block(
    original_text: &str,
    block_suggestions: &[&Suggestion],
    global_replacement: &str,
) -> PreviewBlock {
    let original_chars: Vec<char> = original_text.chars().collect();
    let mut accepted: Vec<&Suggestion> = block_suggestions
        .iter()
        .copied()
        .filter(|suggestion| suggestion.accepted)
        .collect();
    accepted.sort_by_key(|suggestion| (suggestion.start, Reverse(suggestion.end)));

    let mut accepted_ranges: Vec<(usize, usize, String)> = Vec::new();
    let mut last_end = 0usize;
    for suggestion in accepted {
        if suggestion.start >= suggestion.end || suggestion.start < last_end {
            continue;
        }
        let start = suggestion.start.min(original_chars.len());
        let end = suggestion.end.min(original_chars.len());
        if start >= end {
            continue;
        }
        accepted_ranges.push((start, end, suggestion.replacement(global_replacement)));
        last_end = end;
    }

    let mut preview = PreviewBlock::default();
    let mut original_cursor = 0usize;
    let mut display_cursor = 0usize;

    for (start, end, replacement) in &accepted_ranges {
        if *start > original_cursor {
            let segment_text: String = original_chars[original_cursor..*start].iter().collect();
            let length = segment_text.chars().count();
            preview.text.push_str(&segment_text);
            preview.segments.push(PreviewSegment {
                display_start: display_cursor,
                display_end: display_cursor + length,
                original_start: original_cursor,
                original_end: *start,
                replaced: false,
            });
            display_cursor += length;
        }

        let replacement_length = replacement.chars().count();
        preview.text.push_str(replacement);
        if replacement_length > 0 {
            preview.highlights.push(PreviewHighlight {
                start: display_cursor,
                end: display_cursor + replacement_length,
                kind: HighlightKind::Accepted,
            });
            preview.segments.push(PreviewSegment {
                display_start: display_cursor,
                display_end: display_cursor + replacement_length,
                original_start: *start,
                original_end: *end,
                replaced: true,
            });
        }
        display_cursor += replacement_length;
        original_cursor = *end;
    }

    if original_cursor < original_chars.len() {
        let segment_text: String = original_chars[original_cursor..].iter().collect();
        let length = segment_text.chars().count();
        preview.text.push_str(&segment_text);
        preview.segments.push(PreviewSegment {
            display_start: display_cursor,
            display_end: display_cursor + length,
            original_start: original_cursor,
            original_end: original_chars.len(),
            replaced: false,
        });
    }

    let mut rejected: Vec<&Suggestion> = block_suggestions
        .iter()
        .copied()
        .filter(|suggestion| !suggestion.accepted && suggestion.start < suggestion.end)
        .collect();
    rejected.sort_by_key(|suggestion| (suggestion.start, Reverse(suggestion.end)));
    let mut last_rejected_end = 0usize;
    for suggestion in rejected {
        if suggestion.start < last_rejected_end {
            continue;
        }
        let Some((display_start, display_end)) =
            map_original_range_to_display(&preview.segments, suggestion.start, suggestion.end)
        else {
            continue;
        };
        if display_start >= display_end {
            continue;
        }
        if preview
            .highlights
            .iter()
            .any(|highlight| highlight.start < display_end && display_start < highlight.end)
        {
            continue;
        }
        preview.highlights.push(PreviewHighlight {
            start: display_start,
            end: display_end,
            kind: HighlightKind::Rejected,
        });
        last_rejected_end = suggestion.end;
    }

    preview
        .highlights
        .sort_by_key(|highlight| (highlight.start, highlight.end));
    preview
}

fn map_original_range_to_display(
    segments: &[PreviewSegment],
    original_start: usize,
    original_end: usize,
) -> Option<(usize, usize)> {
    if original_start >= original_end {
        return None;
    }
    let first = segments.iter().find(|segment| {
        !segment.replaced
            && segment.original_start <= original_start
            && original_start < segment.original_end
    })?;
    let last = segments.iter().find(|segment| {
        !segment.replaced
            && segment.original_start < original_end
            && original_end <= segment.original_end
    })?;
    let display_start = first.display_start + (original_start - first.original_start);
    let display_end = last.display_start + (original_end - last.original_start);
    (display_start < display_end).then_some((display_start, display_end))
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

struct Edit {
    start: usize,
    end: usize,
    replacement: String,
}

pub fn default_export_file_name(document: &WordDocument) -> String {
    let stem = document
        .path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&document.file_name);
    format!("{stem}_anonymized.docx")
}

pub fn export_docx(
    document: &WordDocument,
    suggestions: &[Suggestion],
    global_replacement: &str,
    output_path: &Path,
) -> Result<(), String> {
    if output_path == document.path {
        return Err(
            "Choose a different file name so the original document is not overwritten.".to_owned(),
        );
    }

    let mut modified_parts: HashMap<String, Vec<u8>> = HashMap::new();
    for (part_index, part) in document.parts.iter().enumerate() {
        let mut edits_by_block: HashMap<usize, Vec<Edit>> = HashMap::new();
        for block_index in 0..part.blocks.len() {
            let accepted = resolve_accepted(suggestions, part_index, block_index);
            if accepted.is_empty() {
                continue;
            }
            let edits = accepted
                .into_iter()
                .map(|suggestion| Edit {
                    start: suggestion.start,
                    end: suggestion.end,
                    replacement: suggestion.replacement(global_replacement),
                })
                .collect();
            edits_by_block.insert(block_index, edits);
        }
        if edits_by_block.is_empty() {
            continue;
        }

        let entry = document
            .entries
            .iter()
            .find(|entry| entry.name == part.entry_name)
            .ok_or_else(|| format!("Missing document part \"{}\".", part.entry_name))?;
        let xml = decode_xml_bytes(&entry.data)?;
        let mut xml_document = parse_xml(&xml)?;
        let prefix = word_prefix(&xml_document.root);
        let paragraph_tag = format!("{prefix}:p");
        let mut paragraph_counter = 0usize;
        apply_edits_to_element(
            &mut xml_document.root,
            &prefix,
            &paragraph_tag,
            &edits_by_block,
            &mut paragraph_counter,
        );
        let serialized = serialize_xml(&xml_document);
        modified_parts.insert(part.entry_name.clone(), serialized.into_bytes());
    }

    let file = fs::File::create(output_path)
        .map_err(|error| format!("Could not create \"{}\": {error}", output_path.display()))?;
    let mut writer = ZipWriter::new(BufWriter::new(file));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for entry in &document.entries {
        let data = modified_parts
            .get(&entry.name)
            .map_or(entry.data.as_slice(), Vec::as_slice);
        writer
            .start_file(entry.name.as_str(), options)
            .map_err(|error| format!("Could not write \"{}\": {error}", output_path.display()))?;
        writer
            .write_all(data)
            .map_err(|error| format!("Could not write \"{}\": {error}", output_path.display()))?;
    }
    writer
        .finish()
        .map_err(|error| format!("Could not finish \"{}\": {error}", output_path.display()))?;
    Ok(())
}

fn apply_edits_to_element(
    element: &mut XmlElement,
    prefix: &str,
    paragraph_tag: &str,
    edits: &HashMap<usize, Vec<Edit>>,
    paragraph_counter: &mut usize,
) {
    if element.name == paragraph_tag {
        let block_index = *paragraph_counter;
        *paragraph_counter += 1;
        if let Some(block_edits) = edits.get(&block_index) {
            apply_edits_to_paragraph(element, prefix, block_edits);
        }
        return;
    }
    for child in &mut element.children {
        if let XmlChild::Element(child_element) = child {
            apply_edits_to_element(
                child_element,
                prefix,
                paragraph_tag,
                edits,
                paragraph_counter,
            );
        }
    }
}

fn apply_edits_to_paragraph(paragraph: &mut XmlElement, prefix: &str, edits: &[Edit]) {
    let layout = layout_paragraph(paragraph, prefix);
    if layout.pieces.is_empty() {
        return;
    }

    let original_texts: Vec<String> = layout
        .pieces
        .iter()
        .map(|piece| piece.text.clone())
        .collect();
    let mut current_texts = original_texts.clone();

    let mut sorted_edits: Vec<&Edit> = edits.iter().filter(|edit| edit.start < edit.end).collect();
    sorted_edits.sort_by_key(|edit| Reverse(edit.start));

    for edit in sorted_edits {
        let mut first = true;
        for (piece_index, piece) in layout.pieces.iter().enumerate() {
            if piece.end <= edit.start || piece.start >= edit.end {
                continue;
            }
            let local_start = edit
                .start
                .saturating_sub(piece.start)
                .min(piece.end - piece.start);
            let local_end = edit
                .end
                .saturating_sub(piece.start)
                .min(piece.end - piece.start);
            let replacement = if first { edit.replacement.as_str() } else { "" };
            replace_char_range(
                &mut current_texts[piece_index],
                local_start,
                local_end,
                replacement,
            );
            first = false;
        }
        if first
            && let Some(piece_index) = layout
                .pieces
                .iter()
                .position(|piece| piece.start == edit.start && piece.start == piece.end)
        {
            replace_char_range(&mut current_texts[piece_index], 0, 0, &edit.replacement);
        }
    }

    for (piece_index, piece) in layout.pieces.iter().enumerate() {
        if current_texts[piece_index] == original_texts[piece_index] {
            continue;
        }
        if let Some(target) = element_at_path_mut(paragraph, &piece.path) {
            set_element_text(target, &current_texts[piece_index]);
        }
    }
}

fn element_at_path_mut<'a>(
    mut element: &'a mut XmlElement,
    path: &[usize],
) -> Option<&'a mut XmlElement> {
    for &child_index in path {
        match element.children.get_mut(child_index)? {
            XmlChild::Element(child) => element = child,
            XmlChild::Text(_) => return None,
        }
    }
    Some(element)
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte_index, _)| byte_index)
}

fn replace_char_range(text: &mut String, start: usize, end: usize, replacement: &str) {
    let char_count = text.chars().count();
    let start = start.min(char_count);
    let end = end.min(char_count).max(start);
    let start_byte = char_to_byte(text, start);
    let end_byte = char_to_byte(text, end);
    text.replace_range(start_byte..end_byte, replacement);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "data_anonymizer_word_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut writer = ZipWriter::new(BufWriter::new(file));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn document_xml(body: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WORD_NS}"><w:body>{body}</w:body></w:document>"#
        )
        .into_bytes()
    }

    fn paragraph(runs: &str) -> String {
        format!("<w:p>{runs}</w:p>")
    }

    fn run(text: &str) -> String {
        format!("<w:r><w:t>{text}</w:t></w:r>")
    }

    fn suggestion(start: usize, end: usize, replacement: Option<&str>) -> Suggestion {
        Suggestion {
            part_index: 0,
            block_index: 0,
            start,
            end,
            original: String::new(),
            replacement_override: replacement.map(str::to_owned),
            accepted: true,
            manual: false,
        }
    }

    #[test]
    fn parses_terms_with_tags_overrides_and_deduplication() {
        let terms = parse_word_terms(
            "# comment\n\n[NAME]\nJohn Doe => [PERSON]\n  john doe  \n{{name}}\n<email>\nAlice =>\n",
        );

        assert_eq!(terms.len(), 5);
        assert_eq!(terms[0].text, "[NAME]");
        assert!(terms[0].is_tag);
        assert_eq!(terms[0].replacement_override, None);

        assert_eq!(terms[1].text, "John Doe");
        assert!(!terms[1].is_tag);
        assert_eq!(terms[1].replacement_override.as_deref(), Some("[PERSON]"));

        assert_eq!(terms[2].text, "{{name}}");
        assert!(terms[2].is_tag);
        assert_eq!(terms[3].text, "<email>");
        assert!(terms[3].is_tag);
        assert_eq!(terms[4].text, "Alice");
        assert_eq!(terms[4].replacement_override.as_deref(), Some(""));
    }

    #[test]
    fn matches_whole_words_tags_and_unicode_case_insensitively() {
        let plain = WordTerm {
            text: "name".to_owned(),
            replacement_override: None,
            is_tag: false,
        };
        assert_eq!(
            find_term_matches("name rename names NAME", &plain),
            vec![(0, 4), (18, 22)]
        );

        let phrase = WordTerm {
            text: "John Doe".to_owned(),
            replacement_override: None,
            is_tag: false,
        };
        assert_eq!(
            find_term_matches("John Doe and john doe, Johnny Doe", &phrase),
            vec![(0, 8), (13, 21)]
        );

        let tag = WordTerm {
            text: "[NAME]".to_owned(),
            replacement_override: None,
            is_tag: true,
        };
        assert_eq!(
            find_term_matches("x [name] [NAME]x", &tag),
            vec![(2, 8), (9, 15)]
        );

        let unicode = WordTerm {
            text: "müller".to_owned(),
            replacement_override: None,
            is_tag: false,
        };
        assert_eq!(
            find_term_matches("Herr Müller und MÜLLER", &unicode),
            vec![(5, 11), (16, 22)]
        );
    }

    #[test]
    fn scan_prefers_longer_matches_and_keeps_non_overlapping_manual_marks() {
        let document = WordDocument {
            path: PathBuf::from("memory.docx"),
            file_name: "memory.docx".to_owned(),
            parts: vec![DocumentPart {
                entry_name: "word/document.xml".to_owned(),
                label: "Document".to_owned(),
                blocks: vec![DocumentBlock {
                    location: "Document · paragraph 1".to_owned(),
                    text: "John Doe met Jane and [PHONE].".to_owned(),
                }],
            }],
            entries: Vec::new(),
        };
        let terms = parse_word_terms("John\nJohn Doe => [PERSON]\nJane\n[PHONE]");
        let manual = Suggestion {
            part_index: 0,
            block_index: 0,
            start: 13,
            end: 17,
            original: "Jane".to_owned(),
            replacement_override: Some("[MANUAL]".to_owned()),
            accepted: false,
            manual: true,
        };

        let suggestions = scan_parts(&document.parts, &terms, std::slice::from_ref(&manual));

        let originals: Vec<&str> = suggestions
            .iter()
            .map(|item| item.original.as_str())
            .collect();
        assert_eq!(originals, vec!["John Doe", "Jane", "[PHONE]"]);
        assert!(suggestions[0].replacement_override.as_deref() == Some("[PERSON]"));
        assert_eq!(suggestions[1], manual);
        assert_eq!(
            suggestions
                .iter()
                .map(|item| item.manual)
                .collect::<Vec<_>>(),
            vec![false, true, false]
        );
        assert!(suggestions.iter().all(|item| item.accepted || item.manual));
    }

    #[test]
    fn scans_suggestions_across_document_all_parts() {
        let document = WordDocument {
            path: PathBuf::from("memory.docx"),
            file_name: "memory.docx".to_owned(),
            parts: vec![
                DocumentPart {
                    entry_name: "word/document.xml".to_owned(),
                    label: "Document".to_owned(),
                    blocks: vec![DocumentBlock {
                        location: "Document · paragraph 1".to_owned(),
                        text: "Body".to_owned(),
                    }],
                },
                DocumentPart {
                    entry_name: "word/header1.xml".to_owned(),
                    label: "Header 1".to_owned(),
                    blocks: vec![DocumentBlock {
                        location: "Header 1 · paragraph 1".to_owned(),
                        text: "Header".to_owned(),
                    }],
                },
                DocumentPart {
                    entry_name: "word/comments.xml".to_owned(),
                    label: "Comments".to_owned(),
                    blocks: vec![DocumentBlock {
                        location: "Comment by Alice · paragraph 1".to_owned(),
                        text: "Comment".to_owned(),
                    }],
                },
            ],
            entries: Vec::new(),
        };

        let suggestions = scan_parts(&document.parts, &parse_word_terms("header\ncomment"), &[]);

        assert_eq!(suggestions.len(), 2);
        assert_eq!(suggestions[0].part_index, 1);
        assert_eq!(suggestions[1].part_index, 2);
    }

    #[test]
    fn builds_preview_with_highlights_and_maps_selection_back() {
        let original = "alpha beta gamma";
        let accepted = suggestion(0, 5, Some("X"));
        let rejected = Suggestion {
            accepted: false,
            ..suggestion(11, 16, None)
        };
        let preview = build_preview_block(original, &[&accepted, &rejected], "[REDACTED]");

        assert_eq!(preview.text, "X beta gamma");
        assert_eq!(
            preview.highlights,
            vec![
                PreviewHighlight {
                    start: 0,
                    end: 1,
                    kind: HighlightKind::Accepted,
                },
                PreviewHighlight {
                    start: 7,
                    end: 12,
                    kind: HighlightKind::Rejected,
                },
            ]
        );
        assert_eq!(preview.map_selection_to_original(0, 1), Some((0, 5)));
        assert_eq!(preview.map_selection_to_original(2, 6), Some((6, 10)));
        assert_eq!(preview.map_selection_to_original(0, 4), Some((0, 8)));
        assert_eq!(preview.map_selection_to_original(7, 12), Some((11, 16)));
        assert_eq!(preview.map_selection_to_original(3, 3), None);
    }

    #[test]
    fn loads_docx_parts_tables_entities_and_split_runs() {
        let path = temp_path("load.docx");
        let entries: Vec<(&str, Vec<u8>)> = vec![
            (
                "[Content_Types].xml",
                b"<Types/>".to_vec(),
            ),
            (
                "word/document.xml",
                document_xml(&format!(
                    "{}{}{}",
                    paragraph(&format!(
                        "{}<w:r><w:t>John </w:t></w:r><w:r><w:t>Doe</w:t></w:r>",
                        run("Hello &amp; ")
                    )),
                    "<w:tbl><w:tr><w:tc>".to_owned()
                        + &paragraph(&run("Cell &lt;text&gt;"))
                        + "</w:tc></w:tr></w:tbl>",
                    paragraph(&run("After"))
                )),
            ),
            (
                "word/header1.xml",
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="{WORD_NS}">{}</w:hdr>"#,
                    paragraph(&run("Header text"))
                )
                .into_bytes(),
            ),
            (
                "word/footer1.xml",
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?><w:ftr xmlns:w="{WORD_NS}">{}</w:ftr>"#,
                    paragraph(&run("Footer text"))
                )
                .into_bytes(),
            ),
            (
                "word/footnotes.xml",
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?><w:footnotes xmlns:w="{WORD_NS}"><w:footnote w:id="1">{}</w:footnote></w:footnotes>"#,
                    paragraph(&run("Footnote text"))
                )
                .into_bytes(),
            ),
            (
                "word/comments.xml",
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?><w:comments xmlns:w="{WORD_NS}"><w:comment w:id="0" w:author="Alice">{}</w:comment></w:comments>"#,
                    paragraph(&run("Comment text"))
                )
                .into_bytes(),
            ),
            ("word/media/image1.bin", vec![0, 1, 2, 3]),
        ];
        let borrowed: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, data)| (*name, data.as_slice()))
            .collect();
        write_zip(&path, &borrowed);

        let document = load_docx(&path).unwrap();
        fs::remove_file(&path).ok();

        let labels: Vec<&str> = document
            .parts
            .iter()
            .map(|part| part.label.as_str())
            .collect();
        assert_eq!(
            labels,
            vec!["Document", "Header 1", "Footer 1", "Footnotes", "Comments"]
        );

        let document_part = &document.parts[0];
        let texts: Vec<&str> = document_part
            .blocks
            .iter()
            .map(|block| block.text.as_str())
            .collect();
        assert_eq!(texts, vec!["Hello & John Doe", "Cell <text>", "After"]);

        assert_eq!(document.parts[1].blocks[0].text, "Header text");
        assert_eq!(document.parts[2].blocks[0].text, "Footer text");
        assert_eq!(
            document.parts[3].blocks[0].location,
            "Footnote 1 · paragraph 1"
        );
        assert_eq!(
            document.parts[4].blocks[0].location,
            "Comment by Alice · paragraph 1"
        );
        assert!(document.parts[4].blocks[0].text == "Comment text");
        assert!(
            document
                .entries
                .iter()
                .any(|entry| entry.name == "word/media/image1.bin")
        );
    }

    #[test]
    fn rejects_package_without_document_xml() {
        let path = temp_path("missing_document.docx");
        write_zip(&path, &[("[Content_Types].xml", b"<Types/>".as_slice())]);

        let error = load_docx(&path).unwrap_err();
        fs::remove_file(&path).ok();

        assert!(error.contains("missing word/document.xml"));
    }

    #[test]
    fn exports_accepted_replacements_across_runs_and_preserves_other_parts() {
        let input = temp_path("input.docx");
        let output = temp_path("output.docx");
        let replacement = "[REDACTED] & <safe>";
        let entries: Vec<(&str, Vec<u8>)> = vec![
            ("[Content_Types].xml", b"<Types/>".to_vec()),
            (
                "word/document.xml",
                document_xml(&format!(
                    "{}{}{}",
                    paragraph(&format!(
                        "{}<w:r><w:t xml:space=\"preserve\">John </w:t></w:r><w:r><w:t>Doe</w:t></w:r>{}",
                        run("Hello "),
                        run("!")
                    )),
                    paragraph(&run("Call [PHONE] now")),
                    paragraph(&run("Keep John Smith"))
                )),
            ),
            (
                "word/header1.xml",
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="{WORD_NS}">{}</w:hdr>"#,
                    paragraph(&run("Header [NAME]"))
                )
                .into_bytes(),
            ),
            ("word/media/image1.bin", vec![9, 8, 7, 6]),
        ];
        let borrowed: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, data)| (*name, data.as_slice()))
            .collect();
        write_zip(&input, &borrowed);

        let document = load_docx(&input).unwrap();
        let terms = parse_word_terms("[PHONE]\nJohn Doe => [PERSON]\n[NAME]\nHello");
        let mut suggestions = scan_parts(&document.parts, &terms, &[]);
        for item in &mut suggestions {
            if item.original == "Hello" {
                item.accepted = false;
            }
        }

        let overwrite_error =
            export_docx(&document, &suggestions, replacement, &input).unwrap_err();
        assert!(overwrite_error.contains("different file name"));

        export_docx(&document, &suggestions, replacement, &output).unwrap();
        let reloaded = load_docx(&output).unwrap();

        let body_texts: Vec<&str> = reloaded.parts[0]
            .blocks
            .iter()
            .map(|block| block.text.as_str())
            .collect();
        let call_text = format!("Call {replacement} now");
        assert_eq!(
            body_texts,
            vec!["Hello [PERSON]!", call_text.as_str(), "Keep John Smith"]
        );
        let header_text = format!("Header {replacement}");
        assert_eq!(reloaded.parts[1].blocks[0].text, header_text);
        assert_eq!(default_export_file_name(&document), {
            let name = input.file_name().unwrap().to_str().unwrap();
            format!("{}_anonymized.docx", name.trim_end_matches(".docx"))
        });

        let mut input_archive = ZipArchive::new(fs::File::open(&input).unwrap()).unwrap();
        let mut output_archive = ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        let mut input_bytes = Vec::new();
        input_archive
            .by_name("word/media/image1.bin")
            .unwrap()
            .read_to_end(&mut input_bytes)
            .unwrap();
        let mut output_bytes = Vec::new();
        output_archive
            .by_name("word/media/image1.bin")
            .unwrap()
            .read_to_end(&mut output_bytes)
            .unwrap();
        assert_eq!(input_bytes, vec![9, 8, 7, 6]);
        assert_eq!(output_bytes, input_bytes);

        let mut document_xml_out = String::new();
        output_archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut document_xml_out)
            .unwrap();
        assert!(document_xml_out.contains("xml:space=\"preserve\""));
        assert!(document_xml_out.contains("Keep John Smith"));
        assert!(document_xml_out.contains("[PERSON]"));

        fs::remove_file(&input).ok();
        fs::remove_file(&output).ok();
    }
}
