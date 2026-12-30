use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesRef, BytesStart, Event};

use crate::import::{DataTable, FileFormat, LoadedFile, Sheet};
use crate::word::{self, DocumentBlock, DocumentPart, Suggestion};

const MAX_XML_DEPTH: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmlEncoding {
    Utf8 { bom: bool },
    Utf16Le { bom: bool },
    Utf16Be { bom: bool },
    Legacy(&'static encoding_rs::Encoding),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlAttr {
    qname: String,
    value: String,
    value_span: Range<usize>,
    quote: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlTextRun {
    text: String,
    span: Range<usize>,
    cdata_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlNode {
    qname: String,
    attrs: Vec<XmlAttr>,
    children: Vec<usize>,
    text_runs: Vec<XmlTextRun>,
    content_span: Option<Range<usize>>,
    content_start: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlComment {
    text: String,
    inner_span: Range<usize>,
    parent: Option<usize>,
}

#[derive(Debug, Clone)]
struct XmlTree {
    nodes: Vec<XmlNode>,
    root: usize,
    comments: Vec<XmlComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum XmlBlockTarget {
    Attribute { node_id: usize, attr_index: usize },
    TextRun { node_id: usize, run_index: usize },
    Comment { comment_index: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum XmlFieldKey {
    Attribute(String),
    ChildPath(Vec<(String, usize)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum XmlCellTarget {
    Attribute { node_id: usize, attr_index: usize },
    ElementContent { node_id: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlColumn {
    key: XmlFieldKey,
    label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlRow {
    values: Vec<String>,
    targets: Vec<Option<XmlCellTarget>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlTableGroup {
    pub path: String,
    columns: Vec<XmlColumn>,
    rows: Vec<XmlRow>,
}

#[derive(Debug, Clone)]
pub struct XmlDocument {
    pub path: PathBuf,
    pub file_name: String,
    pub parts: Vec<DocumentPart>,
    pub groups: Vec<XmlTableGroup>,
    comments_part_index: Option<usize>,
    block_targets: Vec<Vec<XmlBlockTarget>>,
    tree: XmlTree,
    source: String,
    encoding: XmlEncoding,
}

impl XmlDocument {
    pub fn comments_part_index(&self) -> Option<usize> {
        self.comments_part_index
    }

    pub fn has_table_groups(&self) -> bool {
        !self.groups.is_empty()
    }

    pub fn table_group_paths(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(|group| group.path.as_str())
    }

    pub fn document_block_count(&self) -> usize {
        self.parts.iter().map(|part| part.blocks.len()).sum()
    }

    pub fn to_loaded_file(&self) -> LoadedFile {
        let sheets = self
            .groups
            .iter()
            .map(|group| {
                let columns: Vec<String> = group
                    .columns
                    .iter()
                    .map(|column| column.label.clone())
                    .collect();
                let rows: Vec<Vec<String>> =
                    group.rows.iter().map(|row| row.values.clone()).collect();
                let mut raw_rows = Vec::with_capacity(rows.len() + 1);
                raw_rows.push(columns.clone());
                raw_rows.extend(rows.iter().cloned());
                Sheet {
                    name: group.path.clone(),
                    raw_rows,
                    first_row: 1,
                    header_row: 0,
                    table: DataTable { columns, rows },
                }
            })
            .collect();
        LoadedFile {
            path: self.path.clone(),
            file_name: self.file_name.clone(),
            format: FileFormat::Xml,
            sheets,
        }
    }
}

pub fn load_xml(path: &Path) -> Result<XmlDocument, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("Could not open \"{}\": {error}", path.display()))?;
    parse_xml_bytes(path, bytes)
        .map_err(|error| format!("Could not read \"{}\": {error}", path.display()))
}

fn parse_xml_bytes(path: &Path, bytes: Vec<u8>) -> Result<XmlDocument, String> {
    let (source, encoding) = decode_xml_bytes(&bytes)?;
    if source.trim().is_empty() {
        return Err("Not a valid XML file: the file is empty.".to_owned());
    }

    let tree = parse_tree(&source)?;
    let extracted = extract_document_parts(&tree)?;
    let groups = extract_table_groups(&tree)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| path.display().to_string(), str::to_owned);
    Ok(XmlDocument {
        path: path.to_path_buf(),
        file_name,
        parts: extracted.parts,
        groups,
        comments_part_index: extracted.comments_part_index,
        block_targets: extracted.block_targets,
        tree,
        source,
        encoding,
    })
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

fn decode_xml_bytes(bytes: &[u8]) -> Result<(String, XmlEncoding), String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(rest)
            .map_err(|error| format!("The XML file is not valid UTF-8: {error}"))?;
        return Ok((text.to_owned(), XmlEncoding::Utf8 { bom: true }));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let text = decode_utf16(rest, true)?;
        return Ok((text, XmlEncoding::Utf16Le { bom: true }));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let text = decode_utf16(rest, false)?;
        return Ok((text, XmlEncoding::Utf16Be { bom: true }));
    }

    let declared = declared_encoding(bytes);
    let label = declared
        .as_deref()
        .unwrap_or("utf-8")
        .trim()
        .to_ascii_lowercase();
    match label.as_str() {
        "utf-8" | "utf8" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| format!("The XML file is not valid UTF-8: {error}"))?;
            Ok((text.to_owned(), XmlEncoding::Utf8 { bom: false }))
        }
        "utf-16" | "utf-16le" | "utf-16be" => {
            Err("UTF-16 XML files must start with a UTF-16 byte-order mark.".to_owned())
        }
        _ => {
            let encoding = encoding_rs::Encoding::for_label(label.as_bytes())
                .ok_or_else(|| format!("Unsupported XML encoding \"{label}\"."))?;
            let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
            if had_errors {
                return Err(format!(
                    "The XML file contains bytes that are not valid in the declared {} encoding.",
                    encoding.name()
                ));
            }
            Ok((text.into_owned(), XmlEncoding::Legacy(encoding)))
        }
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, String> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err("The UTF-16 XML file has an incomplete final code unit.".to_owned());
    }
    let units: Vec<u16> = pairs
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes(*pair)
            } else {
                u16::from_be_bytes(*pair)
            }
        })
        .collect();
    String::from_utf16(&units).map_err(|error| format!("The XML file is not valid UTF-16: {error}"))
}

fn declared_encoding(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(512)];
    if !head.starts_with(b"<?xml") {
        return None;
    }
    let end = head.windows(2).position(|window| window == b"?>")?;
    let declaration = &head[..end];
    let lower = declaration.to_ascii_lowercase();
    let position = lower.windows(8).position(|window| window == b"encoding")?;
    let mut index = position + 8;
    while index < declaration.len() && declaration[index].is_ascii_whitespace() {
        index += 1;
    }
    if declaration.get(index) != Some(&b'=') {
        return None;
    }
    index += 1;
    while index < declaration.len() && declaration[index].is_ascii_whitespace() {
        index += 1;
    }
    let quote = *declaration.get(index)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    index += 1;
    let value_start = index;
    while index < declaration.len() && declaration[index] != quote {
        index += 1;
    }
    if index >= declaration.len() {
        return None;
    }
    std::str::from_utf8(&declaration[value_start..index])
        .ok()
        .map(str::to_owned)
}

fn encode_xml_output(encoding: XmlEncoding, text: &str) -> Result<Vec<u8>, String> {
    match encoding {
        XmlEncoding::Utf8 { bom } => {
            let mut output = Vec::with_capacity(text.len() + usize::from(bom) * 3);
            if bom {
                output.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            output.extend_from_slice(text.as_bytes());
            Ok(output)
        }
        XmlEncoding::Utf16Le { bom } => Ok(encode_utf16(text, true, bom)),
        XmlEncoding::Utf16Be { bom } => Ok(encode_utf16(text, false, bom)),
        XmlEncoding::Legacy(encoding) => {
            let (encoded, _, had_errors) = encoding.encode(text);
            if had_errors {
                return Err(format!(
                    "The anonymized text contains characters that cannot be represented in the XML file's {} encoding.",
                    encoding.name()
                ));
            }
            Ok(encoded.into_owned())
        }
    }
}

fn encode_utf16(text: &str, little_endian: bool, bom: bool) -> Vec<u8> {
    let mut output = Vec::with_capacity(text.len() * 2 + 2);
    if bom {
        output.extend_from_slice(if little_endian {
            &[0xFF, 0xFE]
        } else {
            &[0xFE, 0xFF]
        });
    }
    for unit in text.encode_utf16() {
        let bytes = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        output.extend_from_slice(&bytes);
    }
    output
}

// ---------------------------------------------------------------------------
// Parsing into a span-preserving tree
// ---------------------------------------------------------------------------

struct ParseFrame {
    node_id: usize,
    text_open: bool,
}

fn parse_tree(source: &str) -> Result<XmlTree, String> {
    let mut reader = Reader::from_str(source);
    reader.config_mut().trim_text(false);

    let mut nodes: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut stack: Vec<ParseFrame> = Vec::new();
    let mut comments: Vec<XmlComment> = Vec::new();
    let mut previous_position = 0usize;

    loop {
        let event_start = previous_position;
        let event = reader
            .read_event()
            .map_err(|error| format!("Malformed XML: {error}"))?;
        let event_end = reader.buffer_position() as usize;

        match event {
            Event::Start(start) => {
                if let Some(parent) = stack.last_mut() {
                    parent.text_open = false;
                    let node_id =
                        add_node(source, &start, event_start, event_end, false, &mut nodes)?;
                    nodes[parent.node_id].children.push(node_id);
                    stack.push(ParseFrame {
                        node_id,
                        text_open: false,
                    });
                } else {
                    if !roots.is_empty() {
                        return Err("Malformed XML: multiple root elements.".to_owned());
                    }
                    let node_id =
                        add_node(source, &start, event_start, event_end, false, &mut nodes)?;
                    roots.push(node_id);
                    stack.push(ParseFrame {
                        node_id,
                        text_open: false,
                    });
                }
                if stack.len() > MAX_XML_DEPTH {
                    return Err(format!(
                        "XML nesting exceeds the supported depth of {MAX_XML_DEPTH} elements."
                    ));
                }
            }
            Event::Empty(start) => {
                if let Some(parent) = stack.last_mut() {
                    parent.text_open = false;
                    let node_id =
                        add_node(source, &start, event_start, event_end, true, &mut nodes)?;
                    nodes[parent.node_id].children.push(node_id);
                } else {
                    if !roots.is_empty() {
                        return Err("Malformed XML: multiple root elements.".to_owned());
                    }
                    let node_id =
                        add_node(source, &start, event_start, event_end, true, &mut nodes)?;
                    roots.push(node_id);
                }
            }
            Event::End(_) => {
                let frame = stack
                    .pop()
                    .ok_or_else(|| "Malformed XML: unexpected closing tag.".to_owned())?;
                nodes[frame.node_id].content_span =
                    Some(nodes[frame.node_id].content_start..event_start);
            }
            Event::Text(text) => {
                let content = text.xml10_content().into_owned();
                append_text_segment(
                    &mut nodes,
                    &mut stack,
                    content,
                    event_start..event_end,
                    false,
                );
            }
            Event::GeneralRef(reference) => {
                let content = resolve_reference(&reference)?;
                append_text_segment(
                    &mut nodes,
                    &mut stack,
                    content,
                    event_start..event_end,
                    false,
                );
            }
            Event::CData(cdata) => {
                let content = cdata.into_inner().into_owned();
                append_text_segment(
                    &mut nodes,
                    &mut stack,
                    content,
                    event_start..event_end,
                    true,
                );
            }
            Event::Comment(_) => {
                let inner_span = event_start.saturating_add(4)..event_end.saturating_sub(3);
                let text = normalize_eols(&source[inner_span.clone()]);
                let parent = stack.last().map(|frame| frame.node_id);
                if let Some(frame) = stack.last_mut() {
                    frame.text_open = false;
                }
                comments.push(XmlComment {
                    text,
                    inner_span,
                    parent,
                });
            }
            Event::DocType(_) => {
                return Err(
                    "XML files with DTD declarations are not supported because DTD-defined entities and external references cannot be processed safely."
                        .to_owned(),
                );
            }
            Event::Decl(_) | Event::PI(_) => {
                if let Some(frame) = stack.last_mut() {
                    frame.text_open = false;
                }
            }
            Event::Eof => break,
        }
        previous_position = event_end;
    }

    if !stack.is_empty() {
        return Err("Malformed XML: one or more elements were not closed.".to_owned());
    }
    if roots.len() != 1 {
        return Err("Malformed XML: expected exactly one root element.".to_owned());
    }

    Ok(XmlTree {
        nodes,
        root: roots[0],
        comments,
    })
}

fn add_node(
    source: &str,
    start: &BytesStart<'_>,
    event_start: usize,
    event_end: usize,
    self_closing: bool,
    nodes: &mut Vec<XmlNode>,
) -> Result<usize, String> {
    let qname = start.name().0.to_owned();
    let qname_len = start.name().0.len();
    let raw_tag = source
        .get(event_start..event_end)
        .ok_or_else(|| "Malformed XML: invalid tag boundaries.".to_owned())?;
    let attr_spans = attribute_value_spans(raw_tag, qname_len)?;

    let mut attrs = Vec::new();
    let mut span_index = 0usize;
    for attribute in start.attributes() {
        let attribute =
            attribute.map_err(|error| format!("Malformed XML attribute declaration: {error}"))?;
        let (relative_span, quote) = attr_spans.get(span_index).cloned().ok_or_else(|| {
            "Malformed XML: could not map the attributes in a start tag.".to_owned()
        })?;
        span_index += 1;
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|error| format!("Invalid XML attribute value: {error}"))?
            .into_owned();
        attrs.push(XmlAttr {
            qname: attribute.key.0.to_owned(),
            value,
            value_span: event_start + relative_span.start..event_start + relative_span.end,
            quote,
        });
    }
    if span_index != attr_spans.len() {
        return Err("Malformed XML: could not map the attributes in a start tag.".to_owned());
    }

    let node_id = nodes.len();
    nodes.push(XmlNode {
        qname,
        attrs,
        children: Vec::new(),
        text_runs: Vec::new(),
        content_span: if self_closing { None } else { Some(0..0) },
        content_start: event_end,
    });
    Ok(node_id)
}

fn attribute_value_spans(
    raw_tag: &str,
    qname_len: usize,
) -> Result<Vec<(Range<usize>, u8)>, String> {
    let bytes = raw_tag.as_bytes();
    if bytes.first() != Some(&b'<') {
        return Err("Malformed XML: start tag does not begin with '<'.".to_owned());
    }
    let mut index = 1usize.saturating_add(qname_len);
    if index > bytes.len() {
        return Err("Malformed XML: invalid start tag.".to_owned());
    }
    let mut spans = Vec::new();
    loop {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        if bytes[index] == b'/' || bytes[index] == b'>' {
            break;
        }
        let name_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && !matches!(bytes[index], b'=' | b'/' | b'>')
        {
            index += 1;
        }
        if index == name_start {
            return Err("Malformed XML: empty attribute name.".to_owned());
        }
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if bytes.get(index) != Some(&b'=') {
            return Err("Malformed XML: attribute is missing '='.".to_owned());
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let quote = *bytes
            .get(index)
            .filter(|byte| **byte == b'"' || **byte == b'\'')
            .ok_or_else(|| "Malformed XML: attribute value must be quoted.".to_owned())?;
        index += 1;
        let value_start = index;
        while index < bytes.len() && bytes[index] != quote {
            index += 1;
        }
        if index >= bytes.len() {
            return Err("Malformed XML: unterminated attribute value.".to_owned());
        }
        spans.push((value_start..index, quote));
        index += 1;
    }
    Ok(spans)
}

fn append_text_segment(
    nodes: &mut [XmlNode],
    stack: &mut [ParseFrame],
    text: String,
    span: Range<usize>,
    is_cdata: bool,
) {
    let Some(frame) = stack.last_mut() else {
        return;
    };
    let node = &mut nodes[frame.node_id];
    if frame.text_open
        && let Some(run) = node.text_runs.last_mut()
    {
        run.text.push_str(&text);
        run.span.end = span.end;
        if !is_cdata {
            run.cdata_only = false;
        }
        return;
    }
    node.text_runs.push(XmlTextRun {
        text,
        span,
        cdata_only: is_cdata,
    });
    frame.text_open = true;
}

fn resolve_reference(reference: &BytesRef<'_>) -> Result<String, String> {
    if let Ok(Some(character)) = reference.resolve_char_ref() {
        return Ok(character.to_string());
    }
    if let Some(resolved) = resolve_predefined_entity(reference.as_ref()) {
        return Ok(resolved.to_owned());
    }
    Err(format!(
        "Unsupported XML entity reference \"&{};\". DTD-defined entities are not supported.",
        reference.as_ref()
    ))
}

fn normalize_eols(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Document extraction
// ---------------------------------------------------------------------------

struct ExtractedDocument {
    parts: Vec<DocumentPart>,
    block_targets: Vec<Vec<XmlBlockTarget>>,
    comments_part_index: Option<usize>,
}

fn extract_document_parts(tree: &XmlTree) -> Result<ExtractedDocument, String> {
    let mut content_blocks = Vec::new();
    let mut content_targets = Vec::new();
    let mut comments_by_parent: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut orphan_comments = Vec::new();
    for (comment_index, comment) in tree.comments.iter().enumerate() {
        if let Some(parent) = comment.parent {
            comments_by_parent
                .entry(parent)
                .or_default()
                .push(comment_index);
        } else {
            orphan_comments.push(comment_index);
        }
    }
    let mut comment_items: Vec<(usize, DocumentBlock, XmlBlockTarget)> = Vec::new();

    let root_path = format!("/{}", tree.nodes[tree.root].qname);
    collect_document_blocks(
        tree,
        tree.root,
        &root_path,
        0,
        &comments_by_parent,
        &mut content_blocks,
        &mut content_targets,
        &mut comment_items,
    )?;

    for comment_index in orphan_comments {
        let comment = &tree.comments[comment_index];
        let text = comment.text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        comment_items.push((
            comment_index,
            DocumentBlock {
                location: format!("Comment {}", comment_index + 1),
                text,
            },
            XmlBlockTarget::Comment { comment_index },
        ));
    }
    comment_items.sort_by_key(|(comment_index, _, _)| *comment_index);

    let mut parts = Vec::new();
    let mut block_targets = Vec::new();
    if !content_blocks.is_empty() {
        parts.push(DocumentPart {
            entry_name: "xml-content".to_owned(),
            label: "XML content".to_owned(),
            blocks: content_blocks,
        });
        block_targets.push(content_targets);
    }

    let mut comments_part_index = None;
    if !comment_items.is_empty() {
        let mut blocks = Vec::with_capacity(comment_items.len());
        let mut targets = Vec::with_capacity(comment_items.len());
        for (_, block, target) in comment_items {
            blocks.push(block);
            targets.push(target);
        }
        comments_part_index = Some(parts.len());
        parts.push(DocumentPart {
            entry_name: "xml-comments".to_owned(),
            label: "Comments".to_owned(),
            blocks,
        });
        block_targets.push(targets);
    }

    Ok(ExtractedDocument {
        parts,
        block_targets,
        comments_part_index,
    })
}

#[allow(clippy::too_many_arguments)]
fn collect_document_blocks(
    tree: &XmlTree,
    node_id: usize,
    path: &str,
    depth: usize,
    comments_by_parent: &HashMap<usize, Vec<usize>>,
    content_blocks: &mut Vec<DocumentBlock>,
    content_targets: &mut Vec<XmlBlockTarget>,
    comment_items: &mut Vec<(usize, DocumentBlock, XmlBlockTarget)>,
) -> Result<(), String> {
    if depth > MAX_XML_DEPTH {
        return Err("XML nesting is too deep to display.".to_owned());
    }
    let node = &tree.nodes[node_id];

    if let Some(comment_indices) = comments_by_parent.get(&node_id) {
        for &comment_index in comment_indices {
            let comment = &tree.comments[comment_index];
            let text = comment.text.trim().to_owned();
            if text.is_empty() {
                continue;
            }
            comment_items.push((
                comment_index,
                DocumentBlock {
                    location: format!("Comment {} · {}", comment_index + 1, path),
                    text,
                },
                XmlBlockTarget::Comment { comment_index },
            ));
        }
    }

    for (attr_index, attribute) in node.attrs.iter().enumerate() {
        if is_xmlns_attribute(&attribute.qname) {
            continue;
        }
        let text = attribute.value.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        content_blocks.push(DocumentBlock {
            location: format!("{path}/@{}", attribute.qname),
            text,
        });
        content_targets.push(XmlBlockTarget::Attribute {
            node_id,
            attr_index,
        });
    }

    let leaf = node.children.is_empty();
    for (run_index, run) in node.text_runs.iter().enumerate() {
        let text = run.text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let location = if leaf && node.text_runs.len() == 1 {
            path.to_owned()
        } else {
            format!("{path} · text {}", run_index + 1)
        };
        content_blocks.push(DocumentBlock { location, text });
        content_targets.push(XmlBlockTarget::TextRun { node_id, run_index });
    }

    let children = &node.children;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for &child in children {
        *counts.entry(tree.nodes[child].qname.as_str()).or_default() += 1;
    }
    let mut ordinals: HashMap<&str, usize> = HashMap::new();
    for &child in children {
        let qname = tree.nodes[child].qname.as_str();
        let ordinal = {
            let entry = ordinals.entry(qname).or_insert(0);
            *entry += 1;
            *entry
        };
        let segment = if counts.get(qname).copied().unwrap_or(0) > 1 {
            format!("{qname}[{ordinal}]")
        } else {
            qname.to_owned()
        };
        let child_path = format!("{path}/{segment}");
        collect_document_blocks(
            tree,
            child,
            &child_path,
            depth + 1,
            comments_by_parent,
            content_blocks,
            content_targets,
            comment_items,
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Table extraction
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct GroupCandidate {
    path: String,
    first_node: usize,
}

#[derive(Default)]
struct PathIndex {
    paths: HashMap<String, Vec<usize>>,
    candidates: Vec<GroupCandidate>,
    candidate_paths: std::collections::HashSet<String>,
}

fn extract_table_groups(tree: &XmlTree) -> Result<Vec<XmlTableGroup>, String> {
    let mut index = PathIndex::default();
    let root_path = format!("/{}", tree.nodes[tree.root].qname);
    index
        .paths
        .entry(root_path.clone())
        .or_default()
        .push(tree.root);
    collect_paths(tree, tree.root, &root_path, 0, &mut index)?;
    index
        .candidates
        .sort_by_key(|candidate| candidate.first_node);

    let mut groups = Vec::new();
    for candidate in index.candidates {
        let Some(record_node_ids) = index.paths.get(&candidate.path) else {
            continue;
        };
        if record_node_ids.len() < 2 {
            continue;
        }
        if let Some(group) = build_table_group(tree, &candidate.path, record_node_ids) {
            groups.push(group);
        }
    }
    Ok(groups)
}

fn collect_paths(
    tree: &XmlTree,
    node_id: usize,
    path: &str,
    depth: usize,
    index: &mut PathIndex,
) -> Result<(), String> {
    if depth > MAX_XML_DEPTH {
        return Err("XML nesting is too deep to analyze.".to_owned());
    }
    let children = &tree.nodes[node_id].children;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for &child in children {
        *counts.entry(tree.nodes[child].qname.as_str()).or_default() += 1;
    }
    for &child in children {
        let qname = tree.nodes[child].qname.as_str();
        let child_path = format!("{path}/{qname}");
        if counts.get(qname).copied().unwrap_or(0) >= 2
            && index.candidate_paths.insert(child_path.clone())
        {
            index.candidates.push(GroupCandidate {
                path: child_path.clone(),
                first_node: child,
            });
        }
        index
            .paths
            .entry(child_path.clone())
            .or_default()
            .push(child);
        collect_paths(tree, child, &child_path, depth + 1, index)?;
    }
    Ok(())
}

struct RecordField {
    key: XmlFieldKey,
    label: String,
    value: String,
    target: Option<XmlCellTarget>,
}

fn build_table_group(
    tree: &XmlTree,
    path: &str,
    record_node_ids: &[usize],
) -> Option<XmlTableGroup> {
    let mut columns: Vec<XmlColumn> = Vec::new();
    let mut column_map: HashMap<XmlFieldKey, usize> = HashMap::new();
    let mut rows: Vec<XmlRow> = Vec::new();

    for &record_id in record_node_ids {
        let mut fields: Vec<RecordField> = Vec::new();
        for (attr_index, attribute) in tree.nodes[record_id].attrs.iter().enumerate() {
            if is_xmlns_attribute(&attribute.qname) {
                continue;
            }
            fields.push(RecordField {
                key: XmlFieldKey::Attribute(attribute.qname.clone()),
                label: format!("@{}", attribute.qname),
                value: attribute.value.trim().to_owned(),
                target: Some(XmlCellTarget::Attribute {
                    node_id: record_id,
                    attr_index,
                }),
            });
        }
        collect_leaf_fields(tree, record_id, &mut Vec::new(), &mut fields, 0);

        let mut row = XmlRow {
            values: vec![String::new(); columns.len()],
            targets: vec![None; columns.len()],
        };
        for field in fields {
            let column_index = if let Some(&index) = column_map.get(&field.key) {
                index
            } else {
                let index = columns.len();
                columns.push(XmlColumn {
                    key: field.key.clone(),
                    label: field.label,
                });
                column_map.insert(field.key, index);
                for existing in &mut rows {
                    existing.values.push(String::new());
                    existing.targets.push(None);
                }
                index
            };
            if column_index >= row.values.len() {
                row.values.resize(column_index + 1, String::new());
                row.targets.resize(column_index + 1, None);
            }
            row.values[column_index] = field.value;
            row.targets[column_index] = field.target;
        }
        rows.push(row);
    }

    if columns.is_empty() {
        return None;
    }
    Some(XmlTableGroup {
        path: path.to_owned(),
        columns,
        rows,
    })
}

fn collect_leaf_fields(
    tree: &XmlTree,
    node_id: usize,
    prefix: &mut Vec<(String, usize)>,
    fields: &mut Vec<RecordField>,
    depth: usize,
) {
    if depth > MAX_XML_DEPTH {
        return;
    }
    let node = &tree.nodes[node_id];
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for &child in &node.children {
        *counts.entry(tree.nodes[child].qname.as_str()).or_default() += 1;
    }
    let mut ordinals: HashMap<&str, usize> = HashMap::new();
    for &child in &node.children {
        let child_node = &tree.nodes[child];
        let qname = child_node.qname.as_str();
        let ordinal = {
            let entry = ordinals.entry(qname).or_insert(0);
            let value = *entry;
            *entry += 1;
            value
        };
        prefix.push((child_node.qname.clone(), ordinal));
        if child_node.children.is_empty() {
            let value = text_content(tree, child).trim().to_owned();
            let label = field_label(prefix);
            fields.push(RecordField {
                key: XmlFieldKey::ChildPath(prefix.clone()),
                label,
                value,
                target: Some(XmlCellTarget::ElementContent { node_id: child }),
            });
        } else {
            collect_leaf_fields(tree, child, prefix, fields, depth + 1);
        }
        prefix.pop();
    }
}

fn field_label(prefix: &[(String, usize)]) -> String {
    prefix
        .iter()
        .map(|(qname, ordinal)| {
            if *ordinal == 0 {
                qname.clone()
            } else {
                format!("{qname} ({})", ordinal + 1)
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn text_content(tree: &XmlTree, node_id: usize) -> String {
    let mut text = String::new();
    for run in &tree.nodes[node_id].text_runs {
        text.push_str(&run.text);
    }
    text
}

fn is_xmlns_attribute(qname: &str) -> bool {
    qname == "xmlns" || qname.starts_with("xmlns:")
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

struct RawEdit {
    start: usize,
    end: usize,
    replacement: String,
}

pub fn default_export_file_name(document: &XmlDocument) -> String {
    let stem = document
        .path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&document.file_name);
    format!("{stem}_anonymized.xml")
}

pub fn export_document(
    document: &XmlDocument,
    suggestions: &[Suggestion],
    global_replacement: &str,
    output_path: &Path,
) -> Result<(), String> {
    if output_path == document.path {
        return Err(
            "Choose a different file name so the original XML file is not overwritten.".to_owned(),
        );
    }

    let mut edits = Vec::new();
    for (part_index, targets) in document.block_targets.iter().enumerate() {
        for (block_index, target) in targets.iter().enumerate() {
            let accepted = word::resolve_accepted(suggestions, part_index, block_index);
            if accepted.is_empty() {
                continue;
            }
            let block = document
                .parts
                .get(part_index)
                .and_then(|part| part.blocks.get(block_index))
                .ok_or_else(|| "Could not locate the XML block to update.".to_owned())?;
            let new_text = apply_accepted_to_text(&block.text, &accepted, global_replacement);
            if let Some(edit) = build_block_edit(document, target, &new_text)? {
                edits.push(edit);
            }
        }
    }

    write_with_edits(document, edits, output_path)
}

pub fn export_table(
    document: &XmlDocument,
    file: &LoadedFile,
    output_path: &Path,
) -> Result<(), String> {
    if output_path == document.path {
        return Err(
            "Choose a different file name so the original XML file is not overwritten.".to_owned(),
        );
    }
    if file.sheets.len() != document.groups.len() {
        return Err("The loaded XML record groups no longer match the source file.".to_owned());
    }

    let mut edits = Vec::new();
    for (sheet_index, sheet) in file.sheets.iter().enumerate() {
        let group = document
            .groups
            .get(sheet_index)
            .ok_or_else(|| "Could not find the XML record group to export.".to_owned())?;
        if sheet.table.rows.len() != group.rows.len() {
            return Err(
                "The XML table row count no longer matches the source document.".to_owned(),
            );
        }
        for (row_index, current_row) in sheet.table.rows.iter().enumerate() {
            let original_row = sheet.raw_rows.get(row_index + 1);
            let group_row = group
                .rows
                .get(row_index)
                .ok_or_else(|| "Could not find the XML row to export.".to_owned())?;
            for column_index in 0..group.columns.len() {
                let current = current_row
                    .get(column_index)
                    .map(String::as_str)
                    .unwrap_or("");
                let original = original_row
                    .and_then(|row| row.get(column_index))
                    .map(String::as_str)
                    .unwrap_or("");
                if current == original {
                    continue;
                }
                let target = group_row
                    .targets
                    .get(column_index)
                    .and_then(|target| target.as_ref())
                    .ok_or_else(|| {
                        format!(
                            "Could not map the changed cell in row {} of \"{}\" back to the XML source.",
                            row_index + 1,
                            group.path
                        )
                    })?;
                edits.push(build_cell_edit(document, target, current)?);
            }
        }
    }

    write_with_edits(document, edits, output_path)
}

fn apply_accepted_to_text(
    original: &str,
    accepted: &[&Suggestion],
    global_replacement: &str,
) -> String {
    let chars: Vec<char> = original.chars().collect();
    let mut output = String::new();
    let mut cursor = 0usize;
    for suggestion in accepted {
        let start = suggestion.start.min(chars.len());
        let end = suggestion.end.min(chars.len());
        if start < cursor || start >= end {
            continue;
        }
        output.extend(chars[cursor..start].iter());
        output.push_str(&suggestion.replacement(global_replacement));
        cursor = end;
    }
    output.extend(chars[cursor..].iter());
    output
}

fn build_block_edit(
    document: &XmlDocument,
    target: &XmlBlockTarget,
    new_text: &str,
) -> Result<Option<RawEdit>, String> {
    match target {
        XmlBlockTarget::Attribute {
            node_id,
            attr_index,
        } => {
            let attribute = document
                .tree
                .nodes
                .get(*node_id)
                .and_then(|node| node.attrs.get(*attr_index))
                .ok_or_else(|| "Could not locate the XML attribute to update.".to_owned())?;
            let value = preserve_outer_whitespace(&attribute.value, new_text);
            Ok(Some(RawEdit {
                start: attribute.value_span.start,
                end: attribute.value_span.end,
                replacement: escape_xml_attribute(&value, attribute.quote),
            }))
        }
        XmlBlockTarget::TextRun { node_id, run_index } => {
            let run = document
                .tree
                .nodes
                .get(*node_id)
                .and_then(|node| node.text_runs.get(*run_index))
                .ok_or_else(|| "Could not locate the XML text to update.".to_owned())?;
            let value = preserve_outer_whitespace(&run.text, new_text);
            let replacement = if run.cdata_only {
                wrap_cdata(&value)
            } else {
                escape_xml_text(&value)
            };
            Ok(Some(RawEdit {
                start: run.span.start,
                end: run.span.end,
                replacement,
            }))
        }
        XmlBlockTarget::Comment { comment_index } => {
            let comment = document
                .tree
                .comments
                .get(*comment_index)
                .ok_or_else(|| "Could not locate the XML comment to update.".to_owned())?;
            let value = preserve_outer_whitespace(&comment.text, new_text);
            Ok(Some(RawEdit {
                start: comment.inner_span.start,
                end: comment.inner_span.end,
                replacement: sanitize_comment_text(&value),
            }))
        }
    }
}

fn build_cell_edit(
    document: &XmlDocument,
    target: &XmlCellTarget,
    new_value: &str,
) -> Result<RawEdit, String> {
    match target {
        XmlCellTarget::Attribute {
            node_id,
            attr_index,
        } => {
            let attribute = document
                .tree
                .nodes
                .get(*node_id)
                .and_then(|node| node.attrs.get(*attr_index))
                .ok_or_else(|| "Could not locate the XML attribute to update.".to_owned())?;
            let value = preserve_outer_whitespace(&attribute.value, new_value);
            Ok(RawEdit {
                start: attribute.value_span.start,
                end: attribute.value_span.end,
                replacement: escape_xml_attribute(&value, attribute.quote),
            })
        }
        XmlCellTarget::ElementContent { node_id } => {
            let node = document
                .tree
                .nodes
                .get(*node_id)
                .ok_or_else(|| "Could not locate the XML element to update.".to_owned())?;
            let span = node.content_span.clone().ok_or_else(|| {
                "Cannot replace the content of a self-closing XML element.".to_owned()
            })?;
            let original = text_content(&document.tree, *node_id);
            let value = preserve_outer_whitespace(&original, new_value);
            Ok(RawEdit {
                start: span.start,
                end: span.end,
                replacement: escape_xml_text(&value),
            })
        }
    }
}

fn preserve_outer_whitespace(original: &str, replacement: &str) -> String {
    let trimmed = original.trim();
    if trimmed.is_empty() {
        return replacement.to_owned();
    }
    let Some(start) = original.find(trimmed) else {
        return replacement.to_owned();
    };
    let end = start + trimmed.len();
    let mut output =
        String::with_capacity(original.len().saturating_sub(trimmed.len()) + replacement.len());
    output.push_str(&original[..start]);
    output.push_str(replacement);
    output.push_str(&original[end..]);
    output
}

fn write_with_edits(
    document: &XmlDocument,
    mut edits: Vec<RawEdit>,
    output_path: &Path,
) -> Result<(), String> {
    edits.sort_by_key(|edit| (edit.start, edit.end));
    let mut output = String::with_capacity(document.source.len());
    let mut cursor = 0usize;
    for edit in edits {
        if edit.start < cursor || edit.end > document.source.len() || edit.start > edit.end {
            return Err(
                "Could not apply XML edits because their source ranges overlap.".to_owned(),
            );
        }
        output.push_str(&document.source[cursor..edit.start]);
        output.push_str(&edit.replacement);
        cursor = edit.end;
    }
    output.push_str(&document.source[cursor..]);
    let bytes = encode_xml_output(document.encoding, &output)?;
    fs::write(output_path, bytes)
        .map_err(|error| format!("Could not write \"{}\": {error}", output_path.display()))
}

fn escape_xml_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '\r' => output.push_str("&#13;"),
            _ => output.push(character),
        }
    }
    output
}

fn escape_xml_attribute(text: &str, quote: u8) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' if quote == b'"' => output.push_str("&quot;"),
            '\'' if quote == b'\'' => output.push_str("&apos;"),
            '\n' => output.push_str("&#10;"),
            '\r' => output.push_str("&#13;"),
            '\t' => output.push_str("&#9;"),
            _ => output.push(character),
        }
    }
    output
}

fn wrap_cdata(text: &str) -> String {
    format!("<![CDATA[{}]]>", text.replace("]]>", "]]]]><![CDATA[>"))
}

fn sanitize_comment_text(text: &str) -> String {
    let mut sanitized = text.to_owned();
    while sanitized.contains("--") {
        sanitized = sanitized.replace("--", "- -");
    }
    if sanitized.ends_with('-') {
        sanitized.push(' ');
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anonymize;
    use crate::word::{self, DEFAULT_WORD_REPLACEMENT};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "data_anonymizer_xml_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    fn write_and_load(name: &str, xml: &str) -> (PathBuf, XmlDocument) {
        let path = temp_path(name);
        fs::write(&path, xml).unwrap();
        let document = load_xml(&path).unwrap();
        (path, document)
    }

    fn scan_document(document: &XmlDocument, terms: &str) -> Vec<Suggestion> {
        let parsed = word::parse_word_terms(terms);
        word::scan_parts(&document.parts, &parsed, &[])
    }

    #[test]
    fn detects_repeated_sibling_records_and_columns() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Root xmlns="urn:test" xmlns:x="urn:x">
  <Customers>
    <Customer id="C001" email="alice@example.com">
      <Name>Alice</Name>
      <Address><Street>Main Street 1</Street><City>Berlin</City></Address>
    </Customer>
    <Customer id="C002" email="bob@example.com">
      <Name>Bob</Name>
      <Address><Street>Second Street 2</Street><City>Hamburg</City></Address>
    </Customer>
  </Customers>
</Root>"#;
        let (path, document) = write_and_load("groups.xml", xml);
        fs::remove_file(path).ok();

        assert_eq!(document.groups.len(), 1);
        let group = &document.groups[0];
        assert_eq!(group.path, "/Root/Customers/Customer");
        assert_eq!(group.columns.len(), 5);
        assert_eq!(
            group
                .columns
                .iter()
                .map(|column| column.label.as_str())
                .collect::<Vec<_>>(),
            ["@id", "@email", "Name", "Address/Street", "Address/City"]
        );
        assert_eq!(group.rows.len(), 2);
        assert_eq!(
            group.rows[0].values,
            [
                "C001",
                "alice@example.com",
                "Alice",
                "Main Street 1",
                "Berlin"
            ]
        );
        assert_eq!(
            group.rows[1].values,
            [
                "C002",
                "bob@example.com",
                "Bob",
                "Second Street 2",
                "Hamburg"
            ]
        );
    }

    #[test]
    fn detects_multiple_record_groups_and_leaf_fields_are_not_groups() {
        let xml = r#"<Invoices>
  <Invoice number="I-1">
    <CustomerName>Alice</CustomerName>
    <Line><LineNo>1</LineNo><Item>Book</Item></Line>
    <Line><LineNo>2</LineNo><Item>Pen</Item></Line>
  </Invoice>
  <Invoice number="I-2">
    <CustomerName>Bob</CustomerName>
    <Line><LineNo>1</LineNo><Item>Paper</Item></Line>
  </Invoice>
</Invoices>"#;
        let (path, document) = write_and_load("multi.xml", xml);
        fs::remove_file(path).ok();

        assert_eq!(document.groups.len(), 2);
        assert_eq!(document.groups[0].path, "/Invoices/Invoice");
        assert_eq!(document.groups[1].path, "/Invoices/Invoice/Line");
        assert_eq!(document.groups[0].rows.len(), 2);
        assert_eq!(document.groups[1].rows.len(), 3);
        assert!(
            document
                .groups
                .iter()
                .all(|group| group.path != "/Invoices/Invoice/CustomerName")
        );
    }

    #[test]
    fn to_loaded_file_supports_existing_anonymization_flow() {
        let xml = r#"<People>
  <Person id="P1"><Name>Alice</Name><Phone>555-0100</Phone><City>Berlin</City></Person>
  <Person id="P2"><Name>Bob</Name><Phone>555-0101</Phone><City>Hamburg</City></Person>
</People>"#;
        let (path, document) = write_and_load("table_flow.xml", xml);
        fs::remove_file(path).ok();

        let mut loaded = document.to_loaded_file();
        assert_eq!(loaded.format, FileFormat::Xml);
        assert_eq!(loaded.sheets.len(), 1);
        assert_eq!(
            loaded.sheets[0].table.columns,
            ["@id", "Name", "Phone", "City"]
        );
        let terms = anonymize::parse_terms("name, phone");
        let marks = anonymize::matching_marks(
            &[loaded.sheets[0].table.columns.as_slice()],
            &[vec![true, false, false, false]],
            &terms,
        );
        assert_eq!(marks, [vec![false, true, true, false]]);
        let outcome = anonymize::anonymize_table(&mut loaded.sheets[0].table, &[1, 2], &[0]);
        assert_eq!(outcome.cells, 4);
        assert_eq!(
            loaded.sheets[0].table.rows[0],
            ["P1", "P1_Name", "P1_Phone", "Berlin"]
        );
    }

    #[test]
    fn extracts_text_attributes_cdata_comments_and_entities() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Root note="Call &quot;John&quot;">
  <!-- Review by Jane Doe -->
  <Name>John &amp; Jane</Name>
  <Mixed>Hello <B>John</B> Doe</Mixed>
  <Code><![CDATA[<raw>]]></Code>
  <Empty>   </Empty>
</Root>"#;
        let (path, document) = write_and_load("blocks.xml", xml);
        fs::remove_file(path).ok();

        let blocks: Vec<(&str, &str)> = document
            .parts
            .iter()
            .flat_map(|part| part.blocks.iter())
            .map(|block| (block.location.as_str(), block.text.as_str()))
            .collect();
        assert!(blocks.contains(&("/Root/@note", "Call \"John\"")));
        assert!(blocks.contains(&("/Root/Name", "John & Jane")));
        assert!(blocks.contains(&("/Root/Mixed · text 1", "Hello")));
        assert!(blocks.contains(&("/Root/Mixed/B", "John")));
        assert!(blocks.contains(&("/Root/Mixed · text 2", "Doe")));
        assert!(blocks.contains(&("/Root/Code", "<raw>")));
        assert!(
            blocks
                .iter()
                .any(|(location, text)| location.starts_with("Comment 1")
                    && text.contains("Review by Jane Doe"))
        );
        assert!(document.comments_part_index().is_some());
        assert!(
            !blocks
                .iter()
                .any(|(location, _)| location.contains("Empty"))
        );
    }

    #[test]
    fn scans_shared_document_terms_across_text_attributes_and_comments() {
        let xml = r#"<Root owner="John Doe">
  <Name>John Doe</Name>
  <Note>[PHONE]</Note>
  <!-- Jane Doe was the reviewer -->
</Root>"#;
        let (path, document) = write_and_load("scan.xml", xml);
        fs::remove_file(path).ok();

        let suggestions = scan_document(&document, "John Doe\n[PHONE]\nJane Doe");
        assert_eq!(suggestions.len(), 4);
        assert!(suggestions.iter().all(|suggestion| suggestion.accepted));
        let originals: Vec<&str> = suggestions
            .iter()
            .map(|suggestion| suggestion.original.as_str())
            .collect();
        assert!(originals.contains(&"John Doe"));
        assert!(originals.contains(&"[PHONE]"));
        assert!(originals.contains(&"Jane Doe"));
    }

    #[test]
    fn exports_document_edits_preserving_structure_and_escaping() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Root xmlns:x="urn:x" note="John Doe" single='John Doe'>
  <!-- Jane Doe note -->
  <Name>John Doe</Name>
  <Code><![CDATA[John Doe]]></Code>
  <Keep>Jane Doe</Keep>
  <Mixed>Hello <B>John Doe</B> world</Mixed>
</Root>"#;
        let (source_path, document) = write_and_load("export_doc.xml", xml);
        let mut suggestions = scan_document(&document, "John Doe => A&B <C>\nJane Doe => [PERSON]");
        assert_eq!(suggestions.len(), 7);
        // Reject the Keep block suggestion to verify rejected suggestions stay untouched.
        let keep_block = document
            .parts
            .iter()
            .enumerate()
            .find_map(|(part_index, part)| {
                part.blocks
                    .iter()
                    .position(|block| block.location == "/Root/Keep")
                    .map(|block_index| (part_index, block_index))
            })
            .unwrap();
        for suggestion in &mut suggestions {
            if suggestion.part_index == keep_block.0 && suggestion.block_index == keep_block.1 {
                suggestion.accepted = false;
            }
        }

        let output_path = temp_path("exported.xml");
        export_document(
            &document,
            &suggestions,
            DEFAULT_WORD_REPLACEMENT,
            &output_path,
        )
        .unwrap();
        let exported = fs::read_to_string(&output_path).unwrap();
        fs::remove_file(&source_path).ok();
        fs::remove_file(&output_path).ok();

        assert!(exported.contains("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(exported.contains("xmlns:x=\"urn:x\""));
        assert!(exported.contains("note=\"A&amp;B &lt;C&gt;\""));
        assert!(exported.contains("single='A&amp;B &lt;C&gt;'"));
        assert!(exported.contains("<!-- [PERSON] note -->"));
        assert!(exported.contains("<Name>A&amp;B &lt;C&gt;</Name>"));
        assert!(exported.contains("<![CDATA[A&B <C>]]>"));
        assert!(exported.contains("<Keep>Jane Doe</Keep>"));
        assert!(exported.contains("Hello <B>A&amp;B &lt;C&gt;</B> world"));
        assert!(!exported.contains("John Doe"));
        // Verify the exported file is still valid XML and can be loaded again.
        let (check_path, check_document) = write_and_load("exported_check.xml", &exported);
        fs::remove_file(check_path).ok();
        assert!(check_document.has_table_groups() || !check_document.parts.is_empty());
    }

    #[test]
    fn exports_table_edits_without_changing_untouched_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoices>
  <Invoice number="I-1" customer="Alice &amp; Co">
    <Name>Alice</Name>
    <Phone>555-0100</Phone>
    <Note keep="yes">Unchanged</Note>
  </Invoice>
  <Invoice number="I-2" customer="Bob">
    <Name>Bob</Name>
    <Phone>555-0101</Phone>
    <Note keep="yes">Unchanged too</Note>
  </Invoice>
</Invoices>"#;
        let (source_path, document) = write_and_load("export_table.xml", xml);
        let mut loaded = document.to_loaded_file();
        anonymize::anonymize_table(&mut loaded.sheets[0].table, &[2, 3], &[0]);

        let output_path = temp_path("exported_table.xml");
        export_table(&document, &loaded, &output_path).unwrap();
        let exported = fs::read_to_string(&output_path).unwrap();
        fs::remove_file(&source_path).ok();
        fs::remove_file(&output_path).ok();

        assert!(exported.contains("<Invoice number=\"I-1\" customer=\"Alice &amp; Co\">"));
        assert!(exported.contains("<Name>I-1_Name</Name>"));
        assert!(exported.contains("<Phone>I-1_Phone</Phone>"));
        assert!(exported.contains("<Name>I-2_Name</Name>"));
        assert!(exported.contains("<Note keep=\"yes\">Unchanged</Note>"));
        let reloaded = document;
        assert!(!reloaded.parts.is_empty());
    }

    #[test]
    fn table_columns_expand_for_variable_records_and_repeated_children() {
        let xml = r#"<Rows>
  <Row id="1"><Name>Alice</Name><Phone>111</Phone><Phone>222</Phone></Row>
  <Row id="2"><Name>Bob</Name><Email>bob@example.com</Email></Row>
</Rows>"#;
        let (path, document) = write_and_load("variable_rows.xml", xml);
        fs::remove_file(path).ok();

        let group = &document.groups[0];
        assert_eq!(
            group
                .columns
                .iter()
                .map(|column| column.label.as_str())
                .collect::<Vec<_>>(),
            ["@id", "Name", "Phone", "Phone (2)", "Email"]
        );
        assert_eq!(group.rows.len(), 2);
        assert_eq!(group.rows[0].values, ["1", "Alice", "111", "222", ""]);
        assert_eq!(
            group.rows[1].values,
            ["2", "Bob", "", "", "bob@example.com"]
        );
    }

    #[test]
    fn cdata_replacement_remains_valid_when_it_contains_cdata_end_marker() {
        let xml = r#"<Root><Code><![CDATA[Secret]]></Code><Keep>x</Keep></Root>"#;
        let (source_path, document) = write_and_load("cdata_split.xml", xml);
        let parsed = word::parse_word_terms("Secret => A]]>B");
        let suggestions = word::scan_parts(&document.parts, &parsed, &[]);
        assert_eq!(suggestions.len(), 1);
        let output_path = temp_path("cdata_split_out.xml");
        export_document(
            &document,
            &suggestions,
            DEFAULT_WORD_REPLACEMENT,
            &output_path,
        )
        .unwrap();
        let exported = fs::read_to_string(&output_path).unwrap();
        assert!(exported.contains("<![CDATA[A]]]]><![CDATA[>B]]>"));
        let (check_path, check_document) = write_and_load("cdata_split_check.xml", &exported);
        let code_text = check_document
            .parts
            .iter()
            .flat_map(|part| part.blocks.iter())
            .find(|block| block.location == "/Root/Code")
            .map(|block| block.text.as_str());
        assert_eq!(code_text, Some("A]]>B"));
        fs::remove_file(source_path).ok();
        fs::remove_file(output_path).ok();
        fs::remove_file(check_path).ok();
    }

    #[test]
    fn exports_attribute_columns_and_escapes_replacement_values() {
        let xml = r#"<Rows>
  <Row id="1" name="Alice" />
  <Row id="2" name="Bob" />
</Rows>"#;
        let (source_path, document) = write_and_load("export_attrs.xml", xml);
        let mut loaded = document.to_loaded_file();
        // Columns: @id, @name. Mark @name; replacement comes from anonymize rule.
        anonymize::anonymize_table(&mut loaded.sheets[0].table, &[1], &[0]);
        let output_path = temp_path("exported_attrs.xml");
        export_table(&document, &loaded, &output_path).unwrap();
        let exported = fs::read_to_string(&output_path).unwrap();
        fs::remove_file(&source_path).ok();
        fs::remove_file(&output_path).ok();

        assert!(exported.contains("<Row id=\"1\" name=\"1_@name\" />"));
        assert!(exported.contains("<Row id=\"2\" name=\"2_@name\" />"));
    }

    #[test]
    fn refuses_to_overwrite_original_and_reports_default_name() {
        let xml = r#"<Root><Row id="1" name="A"/><Row id="2" name="B"/></Root>"#;
        let (path, document) = write_and_load("overwrite.xml", xml);
        let error = export_document(&document, &[], "", &path).unwrap_err();
        assert!(error.contains("not overwritten"));
        assert_eq!(
            default_export_file_name(&document),
            format!(
                "{}_anonymized.xml",
                path.file_stem().and_then(|stem| stem.to_str()).unwrap()
            )
        );
        fs::remove_file(path).ok();
    }

    #[test]
    fn rejects_malformed_xml_dtd_and_unsupported_entities() {
        let path = temp_path("malformed.xml");
        fs::write(&path, "<Root><Name>Alice</Root>").unwrap();
        let error = load_xml(&path).unwrap_err();
        assert!(error.contains("Malformed XML") || error.contains("mismatched"));
        fs::remove_file(&path).ok();

        let path = temp_path("dtd.xml");
        fs::write(
            &path,
            "<!DOCTYPE Root [<!ENTITY name \"Alice\">]><Root><Name>&name;</Name></Root>",
        )
        .unwrap();
        let error = load_xml(&path).unwrap_err();
        assert!(error.contains("DTD declarations are not supported"));
        fs::remove_file(&path).ok();

        let path = temp_path("entity.xml");
        fs::write(&path, "<Root><Name>&unknown;</Name></Root>").unwrap();
        let error = load_xml(&path).unwrap_err();
        assert!(error.contains("Unsupported XML entity reference"));
        fs::remove_file(&path).ok();
    }

    #[test]
    fn preserves_utf8_bom_and_rejects_plain_utf16_without_bom() {
        let path = temp_path("bom.xml");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(
            b"<Root><Row id=\"1\" name=\"A\"/><Row id=\"2\" name=\"B\"/></Root>",
        );
        fs::write(&path, bytes).unwrap();
        let document = load_xml(&path).unwrap();
        let mut loaded = document.to_loaded_file();
        anonymize::anonymize_table(&mut loaded.sheets[0].table, &[1], &[0]);
        let output = temp_path("bom_out.xml");
        export_table(&document, &loaded, &output).unwrap();
        let output_bytes = fs::read(&output).unwrap();
        assert!(output_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        fs::remove_file(path).ok();
        fs::remove_file(output).ok();

        let path = temp_path("utf16_no_bom.xml");
        fs::write(&path, b"<?xml version=\"1.0\" encoding=\"UTF-16\"?><Root/>").unwrap();
        let error = load_xml(&path).unwrap_err();
        assert!(error.contains("byte-order mark"));
        fs::remove_file(path).ok();
    }

    #[test]
    fn loads_and_exports_utf16_with_bom() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<Root><Row id=\"1\" name=\"Alice\"/><Row id=\"2\" name=\"Bob\"/></Root>";
        let path = temp_path("utf16.xml");
        fs::write(&path, encode_utf16(xml, true, true)).unwrap();
        let document = load_xml(&path).unwrap();
        assert_eq!(
            document.to_loaded_file().sheets[0].table.rows[0][1],
            "Alice"
        );

        let mut loaded = document.to_loaded_file();
        anonymize::anonymize_table(&mut loaded.sheets[0].table, &[1], &[0]);
        let output_path = temp_path("utf16_out.xml");
        export_table(&document, &loaded, &output_path).unwrap();
        let bytes = fs::read(&output_path).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xFE]));
        let decoded = decode_utf16(&bytes[2..], true).unwrap();
        assert!(decoded.contains("name=\"1_@name\""));
        assert!(decoded.contains("encoding=\"UTF-16\""));
        fs::remove_file(path).ok();
        fs::remove_file(output_path).ok();
    }

    #[test]
    fn decodes_and_preserves_legacy_encoding() {
        let path = temp_path("legacy.xml");
        let xml = "<?xml version=\"1.0\" encoding=\"windows-1252\"?>\n<Root><Title>J\u{00e9}r\u{00f4}me</Title><Row id=\"1\" name=\"J\u{00e9}r\u{00f4}me\"/><Row id=\"2\" name=\"B\"/></Root>";
        let encoding = encoding_rs::WINDOWS_1252;
        let (encoded, _, had_errors) = encoding.encode(xml);
        assert!(!had_errors);
        fs::write(&path, encoded.as_ref()).unwrap();
        let document = load_xml(&path).unwrap();
        assert!(document.to_loaded_file().sheets[0].table.rows[0][1] == "J\u{00e9}r\u{00f4}me");

        let mut loaded = document.to_loaded_file();
        anonymize::anonymize_table(&mut loaded.sheets[0].table, &[1], &[0]);
        let output_path = temp_path("legacy_out.xml");
        export_table(&document, &loaded, &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        let (decoded, had_errors) = encoding.decode_without_bom_handling(&output_bytes);
        assert!(!had_errors);
        assert!(decoded.contains("encoding=\"windows-1252\""));
        assert!(decoded.contains("<Title>J\u{00e9}r\u{00f4}me</Title>"));
        assert!(decoded.contains("name=\"1_@name\""));
        assert!(output_bytes.contains(&0xE9));
        fs::remove_file(path).ok();
        fs::remove_file(output_path).ok();
    }

    #[test]
    fn sanitizes_comment_replacements_to_valid_xml_comments() {
        assert_eq!(sanitize_comment_text("a--b-"), "a- -b- ");
        let xml = r#"<Root><!-- Jane Doe --></Root>"#;
        let (source_path, document) = write_and_load("comment_sanitize.xml", xml);
        let parsed = word::parse_word_terms("Jane Doe => [A--B-]");
        let suggestions = word::scan_parts(&document.parts, &parsed, &[]);
        assert_eq!(suggestions.len(), 1);
        let output_path = temp_path("comment_sanitized.xml");
        export_document(
            &document,
            &suggestions,
            DEFAULT_WORD_REPLACEMENT,
            &output_path,
        )
        .unwrap();
        let exported = fs::read_to_string(&output_path).unwrap();
        assert!(exported.contains("<!-- [A- -B-] -->"));
        let (check_path, _) = write_and_load("comment_check.xml", &exported);
        fs::remove_file(source_path).ok();
        fs::remove_file(output_path).ok();
        fs::remove_file(check_path).ok();
    }
}
