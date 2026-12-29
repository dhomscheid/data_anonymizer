use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use lopdf::content::{Content, Operation};
use lopdf::{
    Dictionary, Document, Encoding, Object, ObjectId, StringFormat, decode_text_string,
    encode_utf16_be,
};
use quick_xml::Reader;
use quick_xml::events::{BytesRef, BytesStart, Event};

use crate::word::{self, DocumentBlock, DocumentPart, Suggestion};

const MAX_STREAM_SIZE: usize = 128 * 1024 * 1024;
const FALLBACK_FONT_NAME: &str = "PdfAnonFont";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfDocument {
    pub path: PathBuf,
    pub file_name: String,
    pub parts: Vec<DocumentPart>,
    original_bytes: Vec<u8>,
}

pub fn default_export_file_name(document: &PdfDocument) -> String {
    let stem = document
        .path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&document.file_name);
    format!("{stem}_anonymized.pdf")
}

pub fn load_pdf(path: &Path) -> Result<PdfDocument, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("Could not open \"{}\": {error}", path.display()))?;
    parse_pdf_bytes(path, bytes)
        .map_err(|error| format!("Could not read \"{}\": {error}", path.display()))
}

fn parse_pdf_bytes(path: &Path, bytes: Vec<u8>) -> Result<PdfDocument, String> {
    let document = load_document(&bytes)?;
    let extraction = extract_document(&document)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| path.display().to_string(), str::to_owned);
    Ok(PdfDocument {
        path: path.to_path_buf(),
        file_name,
        parts: extraction.parts,
        original_bytes: bytes,
    })
}

fn load_document(bytes: &[u8]) -> Result<Document, String> {
    let document = Document::load_mem(bytes).map_err(|error| match error {
        lopdf::Error::Decryption(_)
        | lopdf::Error::UnsupportedSecurityHandler(_)
        | lopdf::Error::AlreadyEncrypted
        | lopdf::Error::InvalidPassword => {
            "Encrypted or password-protected PDF files are not supported.".to_owned()
        }
        other => format!("Not a valid PDF file: {other}"),
    })?;
    if document.is_encrypted() {
        return Err("Encrypted or password-protected PDF files are not supported.".to_owned());
    }
    Ok(document)
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Matrix {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Matrix {
    const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    fn translate(tx: f32, ty: f32) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: tx,
            f: ty,
        }
    }
}

/// Multiplies two row-vector affine matrices: `mul(m1, m2)` applies `m1` first, then `m2`.
fn mul(m1: Matrix, m2: Matrix) -> Matrix {
    Matrix {
        a: m1.a * m2.a + m1.b * m2.c,
        b: m1.a * m2.b + m1.b * m2.d,
        c: m1.c * m2.a + m1.d * m2.c,
        d: m1.c * m2.b + m1.d * m2.d,
        e: m1.e * m2.a + m1.f * m2.c + m2.e,
        f: m1.e * m2.b + m1.f * m2.d + m2.f,
    }
}

// ---------------------------------------------------------------------------
// Fonts and decoding
// ---------------------------------------------------------------------------

struct FontWidths {
    simple_first: i32,
    simple_widths: Vec<f32>,
    composite_widths: HashMap<u16, f32>,
    default_width: f32,
    helvetica_fallback: bool,
}

impl FontWidths {
    fn simple_width(&self, code: u8) -> f32 {
        let index = i32::from(code) - self.simple_first;
        if index >= 0
            && let Some(width) = self.simple_widths.get(index as usize)
        {
            return *width;
        }
        if self.helvetica_fallback && (32..=126).contains(&code) {
            return helvetica_ascii_width(code);
        }
        self.default_width
    }

    fn composite_width(&self, code: u16) -> f32 {
        self.composite_widths
            .get(&code)
            .copied()
            .unwrap_or(self.default_width)
    }
}

struct FontInfo<'a> {
    composite: bool,
    encoding: Encoding<'a>,
    widths: FontWidths,
}

struct DecodedGlyph {
    code: Vec<u8>,
    text: String,
    width_units: f32,
    is_space: bool,
}

impl FontInfo<'_> {
    fn decode(&self, bytes: &[u8]) -> (Vec<DecodedGlyph>, bool) {
        let mut unsupported = false;
        if !self.composite {
            let glyphs = bytes
                .iter()
                .map(|&byte| {
                    let text = match self.encoding.bytes_to_string(&[byte]) {
                        Ok(text) => text,
                        Err(_) => {
                            unsupported = true;
                            Encoding::SimpleEncoding(b"WinAnsiEncoding")
                                .bytes_to_string(&[byte])
                                .unwrap_or_default()
                        }
                    };
                    DecodedGlyph {
                        code: vec![byte],
                        text,
                        width_units: self.widths.simple_width(byte),
                        is_space: byte == b' ',
                    }
                })
                .collect();
            (glyphs, unsupported)
        } else {
            let mut out = Vec::new();
            let mut index = 0usize;
            while index < bytes.len() {
                if index + 1 < bytes.len() {
                    let code_bytes = [bytes[index], bytes[index + 1]];
                    let code = u16::from_be_bytes(code_bytes);
                    let text = match self.encoding.bytes_to_string(&code_bytes) {
                        Ok(text) => {
                            if text.contains('\u{FFFD}') {
                                unsupported = true;
                            }
                            text
                        }
                        Err(_) => {
                            unsupported = true;
                            Encoding::SimpleEncoding(b"WinAnsiEncoding")
                                .bytes_to_string(&code_bytes)
                                .unwrap_or_default()
                        }
                    };
                    out.push(DecodedGlyph {
                        code: code_bytes.to_vec(),
                        is_space: code == 32
                            || (text.chars().count() == 1 && text.starts_with(' ')),
                        text,
                        width_units: self.widths.composite_width(code),
                    });
                    index += 2;
                } else {
                    unsupported = true;
                    let byte = bytes[index];
                    let text = Encoding::SimpleEncoding(b"WinAnsiEncoding")
                        .bytes_to_string(&[byte])
                        .unwrap_or_default();
                    out.push(DecodedGlyph {
                        code: vec![byte],
                        text,
                        width_units: self.widths.default_width,
                        is_space: byte == b' ',
                    });
                    index += 1;
                }
            }
            (out, unsupported)
        }
    }
}

fn build_fonts<'a>(
    doc: &'a Document,
    page_id: ObjectId,
) -> Result<HashMap<Vec<u8>, FontInfo<'a>>, String> {
    let fonts = doc
        .get_page_fonts(page_id)
        .map_err(|error| format!("Could not read page fonts: {error}"))?;
    let mut result = HashMap::new();

    for (name, dict) in fonts {
        let subtype = dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .unwrap_or(b"");
        let composite = subtype == b"Type0";
        let base_font = dict
            .get(b"BaseFont")
            .and_then(Object::as_name)
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .unwrap_or_default();
        let encoding = dict
            .get_font_encoding(doc)
            .unwrap_or(Encoding::SimpleEncoding(b"WinAnsiEncoding"));

        let mut widths = FontWidths {
            simple_first: 0,
            simple_widths: Vec::new(),
            composite_widths: HashMap::new(),
            default_width: 500.0,
            helvetica_fallback: false,
        };

        if composite {
            widths.default_width = 1000.0;
            if let Ok(descendants) = dict.get_deref(b"DescendantFonts", doc)
                && let Object::Array(items) = descendants
                && let Some(first) = items.first()
                && let Ok((_, Object::Dictionary(descendant))) = doc.dereference(first)
            {
                if let Some(width) = number_value(doc, descendant.get(b"DW").ok()) {
                    widths.default_width = width;
                }
                if let Ok(w_value) = descendant.get(b"W")
                    && let Ok((_, Object::Array(items))) = doc.dereference(w_value)
                {
                    parse_cid_widths(doc, items, &mut widths.composite_widths);
                }
            }
        } else {
            let is_courier = base_font.contains("Courier");
            widths.default_width = if is_courier { 600.0 } else { 500.0 };
            widths.helvetica_fallback = !is_courier
                && (base_font.is_empty()
                    || base_font.contains("Helvetica")
                    || base_font.contains("Arial")
                    || base_font.contains("Sans"));
            if let Some(first_char) = dict
                .get(b"FirstChar")
                .ok()
                .and_then(|value| integer_value(doc, Some(value)))
            {
                widths.simple_first = first_char as i32;
            }
            if let Ok(widths_obj) = dict.get_deref(b"Widths", doc)
                && let Object::Array(items) = widths_obj
            {
                widths.simple_widths = items
                    .iter()
                    .map(|item| number_value(doc, Some(item)).unwrap_or(0.0))
                    .collect();
            }
        }

        result.insert(
            name,
            FontInfo {
                composite,
                encoding,
                widths,
            },
        );
    }

    Ok(result)
}

fn parse_cid_widths(doc: &Document, items: &[Object], widths: &mut HashMap<u16, f32>) {
    let mut index = 0usize;
    while index < items.len() {
        let Some(first) = integer_value(doc, items.get(index)) else {
            index += 1;
            continue;
        };
        let Some(second_obj) = items.get(index + 1) else {
            break;
        };
        if let Ok((_, Object::Array(range_widths))) = doc.dereference(second_obj) {
            for (offset, width_obj) in range_widths.iter().enumerate() {
                if let (Some(cid), Some(width)) = (
                    u16::try_from(first + offset as i64).ok(),
                    number_value(doc, Some(width_obj)),
                ) {
                    widths.insert(cid, width);
                }
            }
            index += 2;
        } else if let (Some(last), Some(width)) = (
            integer_value(doc, Some(second_obj)),
            number_value(doc, items.get(index + 2)),
        ) {
            if last >= first {
                for cid in first..=last.min(first + 65_535) {
                    if let Ok(cid) = u16::try_from(cid) {
                        widths.insert(cid, width);
                    }
                }
            }
            index += 3;
        } else {
            index += 1;
        }
    }
}

fn helvetica_ascii_width(code: u8) -> f32 {
    const WIDTHS: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ];
    let index = code.wrapping_sub(32);
    if code <= 126 {
        f32::from(WIDTHS[index as usize])
    } else {
        556.0
    }
}

fn integer_value(doc: &Document, object: Option<&Object>) -> Option<i64> {
    match doc.dereference(object?).ok()?.1 {
        Object::Integer(value) => Some(*value),
        Object::Real(value) => Some(*value as i64),
        _ => None,
    }
}

fn number_value(doc: &Document, object: Option<&Object>) -> Option<f32> {
    match doc.dereference(object?).ok()?.1 {
        Object::Integer(value) => Some(*value as f32),
        Object::Real(value) => Some(*value as f32),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Page extraction
// ---------------------------------------------------------------------------

struct Glyph {
    text: String,
    code: Vec<u8>,
    width_units: f32,
    font_size: f32,
    char_spacing: f32,
    word_spacing: f32,
    is_space: bool,
    origin: (f32, f32),
    baseline: (f32, f32),
    advance: (f32, f32),
    x_axis: (f32, f32),
    y_axis: (f32, f32),
    color: (f32, f32, f32),
}

enum OpToken {
    Glyph(usize),
    Number(f32),
}

struct BlockPiece {
    char_start: usize,
    char_end: usize,
    glyph_index: usize,
}

struct PageBlockMap {
    pieces: Vec<BlockPiece>,
}

struct PageExtraction {
    page_id: ObjectId,
    page_number: usize,
    glyphs: Vec<Glyph>,
    blocks: Vec<PageBlockMap>,
    ops: HashMap<usize, Vec<OpToken>>,
}

struct PdfExtraction {
    parts: Vec<DocumentPart>,
    pages: Vec<PageExtraction>,
    annotations: Option<AnnotationPartExtraction>,
    metadata: Option<MetadataPartExtraction>,
    forms: Option<FormPartExtraction>,
}

#[derive(Debug, Clone, Copy)]
enum AnnotsArrayTarget {
    Page(ObjectId),
    Object(ObjectId),
}

enum AnnotationLocation {
    Object(ObjectId),
    ArrayItem {
        array: AnnotsArrayTarget,
        index: usize,
    },
}

struct AnnotationExtraction {
    text: String,
    subtype: String,
    contents_ref: Option<ObjectId>,
    location: AnnotationLocation,
    ap_ids: Vec<ObjectId>,
}

struct AnnotationPartExtraction {
    part_index: usize,
    annotations: Vec<AnnotationExtraction>,
}

#[derive(Debug, Clone, Copy)]
enum InfoDictTarget {
    TrailerEntry,
    Object(ObjectId),
}

struct InfoFieldExtraction {
    key: Vec<u8>,
    value_ref: Option<ObjectId>,
}

struct InfoExtraction {
    target: InfoDictTarget,
    fields: Vec<InfoFieldExtraction>,
}

struct XmpTextNode {
    node_index: usize,
    path: String,
    text: String,
}

struct XmpExtraction {
    stream_id: ObjectId,
    root: XmlNode,
}

enum MetadataBlockTarget {
    Info(usize),
    Xmp(usize),
}

struct MetadataPartExtraction {
    part_index: usize,
    info: Option<InfoExtraction>,
    xmp: Option<XmpExtraction>,
    targets: Vec<MetadataBlockTarget>,
}

#[derive(Debug, Clone, Copy)]
enum AcroFormTarget {
    CatalogEntry,
    Object(ObjectId),
}

struct FormFieldExtraction {
    field_id: ObjectId,
    widget_ids: Vec<ObjectId>,
    v_text: Option<String>,
    v_ref: Option<ObjectId>,
    v_block: Option<usize>,
    dv_text: Option<String>,
    dv_ref: Option<ObjectId>,
    dv_block: Option<usize>,
    ap_ids: Vec<ObjectId>,
}

struct FormPartExtraction {
    part_index: usize,
    acroform_target: AcroFormTarget,
    fields: Vec<FormFieldExtraction>,
}

#[derive(Clone)]
struct GraphicsState {
    ctm: Matrix,
    fill_color: (f32, f32, f32),
    fill_color_space: Vec<u8>,
    font_name: Option<Vec<u8>>,
    font_size: f32,
    char_spacing: f32,
    word_spacing: f32,
    horizontal_scale: f32,
    leading: f32,
    render_mode: i64,
    rise: f32,
}

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            ctm: Matrix::IDENTITY,
            fill_color: (0.0, 0.0, 0.0),
            fill_color_space: b"DeviceGray".to_vec(),
            font_name: None,
            font_size: 12.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            horizontal_scale: 1.0,
            leading: 0.0,
            render_mode: 0,
            rise: 0.0,
        }
    }
}

fn extract_document(doc: &Document) -> Result<PdfExtraction, String> {
    let page_ids: Vec<(usize, ObjectId)> = doc
        .get_pages()
        .into_iter()
        .map(|(number, id)| (number as usize, id))
        .collect();
    if page_ids.is_empty() {
        return Err("The PDF does not contain any pages.".to_owned());
    }

    let mut parts = Vec::new();
    let mut page_extractions = Vec::new();
    let mut visible_text_found = false;

    for &(page_number, page_id) in &page_ids {
        let extraction = extract_page(doc, page_number, page_id)?;
        if extraction
            .layout
            .glyphs
            .iter()
            .any(|glyph| !glyph.text.trim().is_empty())
        {
            visible_text_found = true;
        }
        let blocks: Vec<DocumentBlock> = extraction.blocks_text.to_vec();
        parts.push(DocumentPart {
            entry_name: format!("page:{page_number}"),
            label: format!("Page {page_number}"),
            blocks,
        });
        page_extractions.push(extraction.layout);
    }

    if !visible_text_found {
        return Err(
            "This PDF has no extractable text layer. Scanned or image-only PDFs are not supported yet; OCR is not supported.".to_owned(),
        );
    }

    let (annotation_blocks, annotation_entries) = extract_annotations(doc, &page_ids)?;
    let annotations = if annotation_blocks.is_empty() {
        None
    } else {
        let part_index = parts.len();
        parts.push(DocumentPart {
            entry_name: "annotations".to_owned(),
            label: "Comments & annotations".to_owned(),
            blocks: annotation_blocks,
        });
        Some(AnnotationPartExtraction {
            part_index,
            annotations: annotation_entries,
        })
    };

    let (metadata_blocks, metadata_extraction) = extract_metadata(doc)?;
    let metadata = if metadata_blocks.is_empty() {
        None
    } else {
        let part_index = parts.len();
        parts.push(DocumentPart {
            entry_name: "metadata".to_owned(),
            label: "Document metadata".to_owned(),
            blocks: metadata_blocks,
        });
        metadata_extraction.map(|mut metadata| {
            metadata.part_index = part_index;
            metadata
        })
    };

    let (form_blocks, form_extraction) = extract_form_fields(doc)?;
    let forms = if form_blocks.is_empty() {
        None
    } else {
        let part_index = parts.len();
        parts.push(DocumentPart {
            entry_name: "form_fields".to_owned(),
            label: "Form fields".to_owned(),
            blocks: form_blocks,
        });
        form_extraction.map(|mut forms| {
            forms.part_index = part_index;
            forms
        })
    };

    Ok(PdfExtraction {
        parts,
        pages: page_extractions,
        annotations,
        metadata,
        forms,
    })
}

struct PageExtractionResult {
    layout: PageExtraction,
    blocks_text: Vec<DocumentBlock>,
}

fn extract_page(
    doc: &Document,
    page_number: usize,
    page_id: ObjectId,
) -> Result<PageExtractionResult, String> {
    let content_data = doc
        .get_page_content_with_limit(page_id, MAX_STREAM_SIZE)
        .map_err(|error| format!("Could not read page {page_number} content: {error}"))?;
    let content = Content::decode(&content_data)
        .map_err(|error| format!("Could not parse page {page_number} content: {error}"))?;

    if page_content_has_form_text(doc, page_id, &content.operations)? {
        return Err(
            "PDFs with text inside embedded form objects are not supported yet.".to_owned(),
        );
    }

    let fonts = build_fonts(doc, page_id)?;
    let fallback_font = FontInfo {
        composite: false,
        encoding: Encoding::SimpleEncoding(b"WinAnsiEncoding"),
        widths: FontWidths {
            simple_first: 0,
            simple_widths: Vec::new(),
            composite_widths: HashMap::new(),
            default_width: 500.0,
            helvetica_fallback: true,
        },
    };

    let mut state = GraphicsState::default();
    let mut stack: Vec<GraphicsState> = Vec::new();
    let mut text_matrix = Matrix::IDENTITY;
    let mut line_matrix = Matrix::IDENTITY;
    let mut glyphs: Vec<Glyph> = Vec::new();
    let mut op_tokens: HashMap<usize, Vec<OpToken>> = HashMap::new();
    let mut invisible_text = false;
    let mut unsupported_encoding = false;

    for (op_index, operation) in content.operations.iter().enumerate() {
        let operands = &operation.operands;
        match operation.operator.as_str() {
            "q" => stack.push(state.clone()),
            "Q" => {
                if let Some(previous) = stack.pop() {
                    state = previous;
                }
            }
            "cm" => {
                if let Some(matrix) = matrix_operand(operands) {
                    state.ctm = mul(matrix, state.ctm);
                }
            }
            "g" => {
                if let Some(gray) = number_operand(operands, 0) {
                    state.fill_color = (gray, gray, gray);
                    state.fill_color_space = b"DeviceGray".to_vec();
                }
            }
            "rg" => {
                if let (Some(r), Some(g), Some(b)) = (
                    number_operand(operands, 0),
                    number_operand(operands, 1),
                    number_operand(operands, 2),
                ) {
                    state.fill_color = (r, g, b);
                    state.fill_color_space = b"DeviceRGB".to_vec();
                }
            }
            "k" => {
                if let (Some(c), Some(m), Some(y), Some(k)) = (
                    number_operand(operands, 0),
                    number_operand(operands, 1),
                    number_operand(operands, 2),
                    number_operand(operands, 3),
                ) {
                    state.fill_color = (
                        1.0 - (c + k).min(1.0),
                        1.0 - (m + k).min(1.0),
                        1.0 - (y + k).min(1.0),
                    );
                    state.fill_color_space = b"DeviceCMYK".to_vec();
                }
            }
            "cs" => {
                if let Some(Object::Name(name)) = operands.first() {
                    state.fill_color_space = name.clone();
                }
            }
            "sc" | "scn" => {
                let components: Vec<f32> = operands
                    .iter()
                    .filter_map(|operand| match operand {
                        Object::Integer(value) => Some(*value as f32),
                        Object::Real(value) => Some(*value as f32),
                        _ => None,
                    })
                    .collect();
                if let Some(color) = components_to_rgb(&state.fill_color_space, &components) {
                    state.fill_color = color;
                }
            }
            "BT" => {
                text_matrix = Matrix::IDENTITY;
                line_matrix = Matrix::IDENTITY;
            }
            "ET" => {}
            "Tf" => {
                if let Some(Object::Name(name)) = operands.first() {
                    state.font_name = Some(name.clone());
                }
                if let Some(size) = number_operand(operands, 1) {
                    state.font_size = size;
                }
            }
            "Tc" => {
                if let Some(value) = number_operand(operands, 0) {
                    state.char_spacing = value;
                }
            }
            "Tw" => {
                if let Some(value) = number_operand(operands, 0) {
                    state.word_spacing = value;
                }
            }
            "Tz" => {
                if let Some(value) = number_operand(operands, 0) {
                    state.horizontal_scale = value / 100.0;
                }
            }
            "TL" => {
                if let Some(value) = number_operand(operands, 0) {
                    state.leading = value;
                }
            }
            "Tr" => {
                if let Some(value) = integer_operand(operands, 0) {
                    state.render_mode = value;
                }
            }
            "Ts" => {
                if let Some(value) = number_operand(operands, 0) {
                    state.rise = value;
                }
            }
            "Td" => {
                if let (Some(tx), Some(ty)) =
                    (number_operand(operands, 0), number_operand(operands, 1))
                {
                    line_matrix = mul(Matrix::translate(tx, ty), line_matrix);
                    text_matrix = line_matrix;
                }
            }
            "TD" => {
                if let (Some(tx), Some(ty)) =
                    (number_operand(operands, 0), number_operand(operands, 1))
                {
                    state.leading = -ty;
                    line_matrix = mul(Matrix::translate(tx, ty), line_matrix);
                    text_matrix = line_matrix;
                }
            }
            "Tm" => {
                if let Some(matrix) = matrix_operand(operands) {
                    line_matrix = matrix;
                    text_matrix = matrix;
                }
            }
            "T*" => {
                line_matrix = mul(Matrix::translate(0.0, -state.leading), line_matrix);
                text_matrix = line_matrix;
            }
            "Tj" | "'" | "\"" => {
                if operation.operator == "'" || operation.operator == "\"" {
                    if operation.operator == "\""
                        && let (Some(word_spacing), Some(char_spacing)) =
                            (number_operand(operands, 0), number_operand(operands, 1))
                    {
                        state.word_spacing = word_spacing;
                        state.char_spacing = char_spacing;
                    }
                    line_matrix = mul(Matrix::translate(0.0, -state.leading), line_matrix);
                    text_matrix = line_matrix;
                }
                let string_index = if operation.operator == "\"" { 2 } else { 0 };
                if let Some(Object::String(bytes, _)) = operands.get(string_index) {
                    let font = state
                        .font_name
                        .as_ref()
                        .and_then(|name| fonts.get(name))
                        .unwrap_or(&fallback_font);
                    let (tokens, decode_failed) = show_string(
                        bytes,
                        font,
                        &mut state,
                        &mut text_matrix,
                        &mut glyphs,
                        &mut invisible_text,
                    );
                    unsupported_encoding |= decode_failed;
                    if !tokens.is_empty() {
                        op_tokens.insert(op_index, tokens);
                    }
                }
            }
            "TJ" => {
                if let Some(Object::Array(items)) = operands.first() {
                    let mut tokens = Vec::new();
                    for item in items {
                        match item {
                            Object::String(bytes, _) => {
                                let font = state
                                    .font_name
                                    .as_ref()
                                    .and_then(|name| fonts.get(name))
                                    .unwrap_or(&fallback_font);
                                let (glyph_tokens, decode_failed) = show_string(
                                    bytes,
                                    font,
                                    &mut state,
                                    &mut text_matrix,
                                    &mut glyphs,
                                    &mut invisible_text,
                                );
                                unsupported_encoding |= decode_failed;
                                tokens.extend(glyph_tokens);
                            }
                            Object::Integer(value) => {
                                apply_tj_adjustment(*value as f32, &state, &mut text_matrix);
                                tokens.push(OpToken::Number(*value as f32));
                            }
                            Object::Real(value) => {
                                apply_tj_adjustment(*value as f32, &state, &mut text_matrix);
                                tokens.push(OpToken::Number(*value as f32));
                            }
                            _ => {}
                        }
                    }
                    if !tokens.is_empty() {
                        op_tokens.insert(op_index, tokens);
                    }
                }
            }
            _ => {}
        }
    }

    if invisible_text {
        return Err(format!(
            "Page {page_number} contains invisible text (for example an OCR text layer). Scanned/OCR PDFs are not supported yet; OCR is not supported."
        ));
    }
    if unsupported_encoding {
        return Err(format!(
            "Page {page_number} contains text using a font encoding that is not supported. This PDF cannot be anonymized safely."
        ));
    }

    let (blocks_text, blocks) = build_page_blocks(&glyphs, page_number);

    Ok(PageExtractionResult {
        layout: PageExtraction {
            page_id,
            page_number,
            glyphs,
            blocks,
            ops: op_tokens,
        },
        blocks_text,
    })
}

fn show_string(
    bytes: &[u8],
    font: &FontInfo<'_>,
    state: &mut GraphicsState,
    text_matrix: &mut Matrix,
    glyphs: &mut Vec<Glyph>,
    invisible_text: &mut bool,
) -> (Vec<OpToken>, bool) {
    let (decoded, decode_failed) = font.decode(bytes);
    let mut tokens = Vec::new();
    for glyph in decoded {
        if !glyph.text.trim().is_empty() && matches!(state.render_mode, 3 | 7) {
            *invisible_text = true;
        }
        let tm_ctm = mul(*text_matrix, state.ctm);
        let render_scale = Matrix {
            a: state.font_size * state.horizontal_scale,
            b: 0.0,
            c: 0.0,
            d: state.font_size,
            e: 0.0,
            f: state.rise,
        };
        let render_matrix = mul(render_scale, tm_ctm);
        let tx = (glyph.width_units / 1000.0 * state.font_size
            + state.char_spacing
            + if glyph.is_space {
                state.word_spacing
            } else {
                0.0
            })
            * state.horizontal_scale;
        let glyph_index = glyphs.len();
        glyphs.push(Glyph {
            text: glyph.text,
            code: glyph.code,
            width_units: glyph.width_units,
            font_size: state.font_size,
            char_spacing: state.char_spacing,
            word_spacing: state.word_spacing,
            is_space: glyph.is_space,
            origin: (render_matrix.e, render_matrix.f),
            baseline: (tm_ctm.e, tm_ctm.f),
            advance: (tx * tm_ctm.a, tx * tm_ctm.b),
            x_axis: (render_matrix.a, render_matrix.b),
            y_axis: (render_matrix.c, render_matrix.d),
            color: state.fill_color,
        });
        tokens.push(OpToken::Glyph(glyph_index));
        *text_matrix = mul(Matrix::translate(tx, 0.0), *text_matrix);
    }
    (tokens, decode_failed)
}

fn apply_tj_adjustment(value: f32, state: &GraphicsState, text_matrix: &mut Matrix) {
    let tx = -value / 1000.0 * state.font_size * state.horizontal_scale;
    *text_matrix = mul(Matrix::translate(tx, 0.0), *text_matrix);
}

fn components_to_rgb(space: &[u8], components: &[f32]) -> Option<(f32, f32, f32)> {
    match components {
        [gray] => Some((*gray, *gray, *gray)),
        [r, g, b] if space == b"DeviceRGB" || components.len() == 3 => Some((*r, *g, *b)),
        [c, m, y, k] => Some((
            1.0 - (c + k).min(1.0),
            1.0 - (m + k).min(1.0),
            1.0 - (y + k).min(1.0),
        )),
        _ => None,
    }
}

fn build_page_blocks(
    glyphs: &[Glyph],
    page_number: usize,
) -> (Vec<DocumentBlock>, Vec<PageBlockMap>) {
    let mut order: Vec<usize> = (0..glyphs.len())
        .filter(|&index| !glyphs[index].text.is_empty())
        .collect();
    order.sort_by(|&left, &right| {
        let a = &glyphs[left];
        let b = &glyphs[right];
        b.baseline
            .1
            .total_cmp(&a.baseline.1)
            .then_with(|| a.baseline.0.total_cmp(&b.baseline.0))
    });

    let mut lines: Vec<Vec<usize>> = Vec::new();
    for glyph_index in order {
        let glyph = &glyphs[glyph_index];
        let tolerance = (glyph.font_size.abs() * 0.45).max(1.0);
        if let Some(last) = lines.last_mut() {
            let reference = &glyphs[last[0]];
            if (glyph.baseline.1 - reference.baseline.1).abs() <= tolerance {
                last.push(glyph_index);
                continue;
            }
        }
        lines.push(vec![glyph_index]);
    }

    let mut blocks = Vec::new();
    let mut page_blocks = Vec::new();
    let mut block_number = 1usize;

    for line in lines {
        let mut sorted = line;
        sorted
            .sort_by(|&left, &right| glyphs[left].baseline.0.total_cmp(&glyphs[right].baseline.0));

        let mut segments: Vec<Vec<usize>> = Vec::new();
        for glyph_index in sorted {
            let glyph = &glyphs[glyph_index];
            let mut starts_new = true;
            if let Some(current) = segments.last()
                && let Some(&previous_index) = current.last()
            {
                let previous = &glyphs[previous_index];
                let previous_end = previous.baseline.0 + previous.advance.0;
                let gap = glyph.baseline.0 - previous_end;
                let threshold = 2.5 * glyph.font_size.abs().max(previous.font_size.abs()).max(1.0);
                if gap <= threshold {
                    starts_new = false;
                }
            }
            if starts_new {
                segments.push(vec![glyph_index]);
            } else if let Some(current) = segments.last_mut() {
                current.push(glyph_index);
            }
        }

        for segment in segments {
            let mut text = String::new();
            let mut char_cursor = 0usize;
            let mut pieces = Vec::new();
            let mut previous_end_x: Option<f32> = None;
            let mut previous_size = 0.0f32;

            for glyph_index in segment {
                let glyph = &glyphs[glyph_index];
                if let Some(end_x) = previous_end_x {
                    let threshold = (0.15 * glyph.font_size.abs().max(previous_size)).max(0.5);
                    let previous_is_space = text.chars().last().is_some_and(char::is_whitespace);
                    let next_is_space = glyph.text.chars().next().is_some_and(char::is_whitespace);
                    if glyph.baseline.0 - end_x > threshold && !previous_is_space && !next_is_space
                    {
                        text.push(' ');
                        char_cursor += 1;
                    }
                }
                let start = char_cursor;
                let count = glyph.text.chars().count();
                if count > 0 {
                    text.push_str(&glyph.text);
                    char_cursor += count;
                    pieces.push(BlockPiece {
                        char_start: start,
                        char_end: char_cursor,
                        glyph_index,
                    });
                }
                previous_end_x = Some(glyph.baseline.0 + glyph.advance.0);
                previous_size = glyph.font_size.abs();
            }

            if !text.trim().is_empty() {
                blocks.push(DocumentBlock {
                    location: format!("Page {page_number} · block {block_number}"),
                    text,
                });
                page_blocks.push(PageBlockMap { pieces });
                block_number += 1;
            }
        }
    }

    (blocks, page_blocks)
}

fn matrix_operand(operands: &[Object]) -> Option<Matrix> {
    if operands.len() < 6 {
        return None;
    }
    let values: Vec<f32> = operands
        .iter()
        .take(6)
        .map(object_number)
        .collect::<Option<Vec<_>>>()?;
    Some(Matrix {
        a: values[0],
        b: values[1],
        c: values[2],
        d: values[3],
        e: values[4],
        f: values[5],
    })
}

fn number_operand(operands: &[Object], index: usize) -> Option<f32> {
    operands.get(index).and_then(object_number)
}

fn integer_operand(operands: &[Object], index: usize) -> Option<i64> {
    match operands.get(index)? {
        Object::Integer(value) => Some(*value),
        Object::Real(value) => Some(*value as i64),
        _ => None,
    }
}

fn object_number(object: &Object) -> Option<f32> {
    match object {
        Object::Integer(value) => Some(*value as f32),
        Object::Real(value) => Some(*value as f32),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Embedded form detection (to avoid silently missing text)
// ---------------------------------------------------------------------------

fn page_content_has_form_text(
    doc: &Document,
    page_id: ObjectId,
    page_ops: &[Operation],
) -> Result<bool, String> {
    let names = used_xobject_names(page_ops);
    if names.is_empty() {
        return Ok(false);
    }
    let resources = page_resources(doc, page_id);
    let Some(resources) = resources else {
        return Ok(false);
    };
    let mut visited = HashSet::new();
    xobject_names_have_text(doc, resources, &names, 0, &mut visited)
}

fn page_resources(doc: &Document, page_id: ObjectId) -> Option<&Dictionary> {
    let (direct, ids) = doc.get_page_resources(page_id).ok()?;
    if let Some(dictionary) = direct {
        return Some(dictionary);
    }
    for id in ids {
        if let Ok(dictionary) = doc.get_dictionary(id) {
            return Some(dictionary);
        }
    }
    None
}

fn used_xobject_names(operations: &[Operation]) -> HashSet<Vec<u8>> {
    let mut names = HashSet::new();
    for operation in operations {
        if operation.operator == "Do"
            && let Some(Object::Name(name)) = operation.operands.first()
        {
            names.insert(name.clone());
        }
    }
    names
}

fn xobject_names_have_text(
    doc: &Document,
    resources: &Dictionary,
    names: &HashSet<Vec<u8>>,
    depth: usize,
    visited: &mut HashSet<ObjectId>,
) -> Result<bool, String> {
    if depth > 12 {
        return Err("PDF form nesting is too deep.".to_owned());
    }
    let Ok(xobjects_obj) = resources.get_deref(b"XObject", doc) else {
        return Ok(false);
    };
    let Object::Dictionary(xobjects) = xobjects_obj else {
        return Ok(false);
    };

    for name in names {
        let Some((_, value)) = xobjects
            .get(name)
            .ok()
            .and_then(|object| doc.dereference(object).ok())
        else {
            continue;
        };
        let Object::Stream(stream) = value else {
            continue;
        };
        let subtype = stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .unwrap_or(b"");
        if subtype != b"Form" {
            continue;
        }
        if let Some(id) = xobjects
            .get(name)
            .ok()
            .and_then(|object| object.as_reference().ok())
            && !visited.insert(id)
        {
            continue;
        }
        let data = stream
            .get_plain_content_with_limit(MAX_STREAM_SIZE)
            .map_err(|error| format!("Could not read form object: {error}"))?;
        let content = Content::decode(&data)
            .map_err(|error| format!("Could not parse form object content: {error}"))?;
        if operations_have_text(&content.operations) {
            return Ok(true);
        }
        let nested_names = used_xobject_names(&content.operations);
        if !nested_names.is_empty() {
            let nested_resources = match stream.dict.get_deref(b"Resources", doc) {
                Ok(Object::Dictionary(dictionary)) => dictionary,
                _ => resources,
            };
            if xobject_names_have_text(doc, nested_resources, &nested_names, depth + 1, visited)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn operations_have_text(operations: &[Operation]) -> bool {
    for operation in operations {
        let is_show = matches!(operation.operator.as_str(), "Tj" | "TJ" | "'" | "\"");
        if !is_show {
            continue;
        }
        for operand in &operation.operands {
            match operand {
                Object::String(bytes, _) if !bytes.is_empty() => return true,
                Object::Array(items)
                    if items.iter().any(
                        |item| matches!(item, Object::String(bytes, _) if !bytes.is_empty()),
                    ) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Annotations
// ---------------------------------------------------------------------------

fn extract_annotations(
    doc: &Document,
    page_ids: &[(usize, ObjectId)],
) -> Result<(Vec<DocumentBlock>, Vec<AnnotationExtraction>), String> {
    let mut blocks = Vec::new();
    let mut entries = Vec::new();

    for &(page_number, page_id) in page_ids {
        let Ok(page) = doc.get_dictionary(page_id) else {
            continue;
        };
        let Ok(annots_object) = page.get(b"Annots") else {
            continue;
        };
        let Ok((array_id, resolved)) = doc.dereference(annots_object) else {
            continue;
        };
        let Object::Array(items) = resolved else {
            continue;
        };
        let array_target = if let Some(id) = array_id {
            AnnotsArrayTarget::Object(id)
        } else {
            AnnotsArrayTarget::Page(page_id)
        };

        for (index, item) in items.iter().enumerate() {
            let Ok((resolved_id, Object::Dictionary(dict))) = doc.dereference(item) else {
                continue;
            };
            let subtype = dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map(|name| String::from_utf8_lossy(name).into_owned())
                .unwrap_or_else(|_| "Annotation".to_owned());
            if subtype == "Widget" || subtype == "Popup" {
                continue;
            }
            let Ok(contents_object) = dict.get(b"Contents") else {
                continue;
            };
            let Ok((_, resolved_contents)) = doc.dereference(contents_object) else {
                continue;
            };
            if !matches!(resolved_contents, Object::String(_, _)) {
                continue;
            }
            let Ok(text) = decode_text_string(resolved_contents) else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            let author = dict
                .get(b"T")
                .ok()
                .and_then(|value| {
                    doc.dereference(value)
                        .ok()
                        .and_then(|(_, object)| decode_text_string(object).ok())
                })
                .filter(|value| !value.trim().is_empty());
            let base = if subtype == "Text" {
                "Comment".to_owned()
            } else {
                format!("{subtype} annotation")
            };
            let location_text = match author {
                Some(author) => format!("{base} by {author} · Page {page_number}"),
                None => format!("{base} · Page {page_number}"),
            };
            let contents_ref = if matches!(contents_object, Object::Reference(_)) {
                resolved_id
            } else {
                None
            };
            let location = if matches!(item, Object::Reference(_)) {
                AnnotationLocation::Object(item.as_reference().map_err(|error| error.to_string())?)
            } else {
                AnnotationLocation::ArrayItem {
                    array: array_target,
                    index,
                }
            };
            let ap_ids = if subtype == "FreeText" {
                collect_ap_ids_from_dict(doc, dict)
            } else {
                Vec::new()
            };
            blocks.push(DocumentBlock {
                location: location_text,
                text: text.clone(),
            });
            entries.push(AnnotationExtraction {
                text,
                subtype,
                contents_ref,
                location,
                ap_ids,
            });
        }
    }

    Ok((blocks, entries))
}

fn collect_ap_ids_from_dict(doc: &Document, dict: &Dictionary) -> Vec<ObjectId> {
    let mut ids = Vec::new();
    let Ok(ap) = dict.get(b"AP") else {
        return ids;
    };
    match ap {
        Object::Reference(ap_id) => {
            ids.push(*ap_id);
            if let Ok(ap_dict) = doc.get_dictionary(*ap_id) {
                collect_appearance_stream_ids(doc, ap_dict, &mut ids);
            }
        }
        Object::Dictionary(ap_dict) => collect_appearance_stream_ids(doc, ap_dict, &mut ids),
        _ => {}
    }
    ids.sort();
    ids.dedup();
    ids
}

fn collect_appearance_stream_ids(doc: &Document, ap_dict: &Dictionary, ids: &mut Vec<ObjectId>) {
    for key in [b"N".as_slice(), b"R".as_slice(), b"D".as_slice()] {
        let Ok(value) = ap_dict.get(key) else {
            continue;
        };
        match value {
            Object::Reference(id) => {
                ids.push(*id);
                if let Ok(Object::Dictionary(nested)) = doc.get_object(*id)
                    && !matches!(doc.get_object(*id), Ok(Object::Stream(_)))
                {
                    for (_, nested_value) in nested.iter() {
                        if let Ok(id) = nested_value.as_reference() {
                            ids.push(id);
                        }
                    }
                }
            }
            Object::Dictionary(nested) => {
                for (_, nested_value) in nested.iter() {
                    if let Ok(id) = nested_value.as_reference() {
                        ids.push(id);
                    }
                }
            }
            _ => {}
        }
    }
}

fn annotation_dict_mut<'a>(
    doc: &'a mut Document,
    location: &AnnotationLocation,
) -> Result<&'a mut Dictionary, String> {
    match location {
        AnnotationLocation::Object(id) => doc
            .get_dictionary_mut(*id)
            .map_err(|error| format!("Could not access annotation: {error}")),
        AnnotationLocation::ArrayItem { array, index } => {
            let array = match array {
                AnnotsArrayTarget::Page(page_id) => doc
                    .get_dictionary_mut(*page_id)
                    .map_err(|error| format!("Could not access page annotations: {error}"))?
                    .get_mut(b"Annots")
                    .map_err(|error| format!("Could not access page annotations: {error}"))?
                    .as_array_mut()
                    .map_err(|error| format!("Could not access page annotations: {error}"))?,
                AnnotsArrayTarget::Object(id) => doc
                    .get_object_mut(*id)
                    .map_err(|error| format!("Could not access page annotations: {error}"))?
                    .as_array_mut()
                    .map_err(|error| format!("Could not access page annotations: {error}"))?,
            };
            array
                .get_mut(*index)
                .ok_or_else(|| "PDF annotation index is out of range.".to_owned())?
                .as_dict_mut()
                .map_err(|error| format!("Could not access annotation: {error}"))
        }
    }
}

// ---------------------------------------------------------------------------
// Metadata (Info dictionary and XMP)
// ---------------------------------------------------------------------------

fn extract_metadata(
    doc: &Document,
) -> Result<(Vec<DocumentBlock>, Option<MetadataPartExtraction>), String> {
    let mut blocks = Vec::new();
    let mut targets = Vec::new();
    let mut info_extraction: Option<InfoExtraction> = None;
    let mut xmp_extraction: Option<XmpExtraction> = None;

    if let Ok(info_object) = doc.trailer.get(b"Info")
        && let Ok((info_id, Object::Dictionary(info_dict))) = doc.dereference(info_object)
    {
        let target = if matches!(info_object, Object::Reference(_)) {
            InfoDictTarget::Object(info_id.expect("reference has an id"))
        } else {
            InfoDictTarget::TrailerEntry
        };
        let mut fields = Vec::new();
        for (key, value) in info_dict.iter() {
            let Ok((resolved_id, resolved)) = doc.dereference(value) else {
                continue;
            };
            if !matches!(resolved, Object::String(_, _)) {
                continue;
            }
            let Ok(text) = decode_text_string(resolved) else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            let key_string = String::from_utf8_lossy(key).into_owned();
            let field_index = fields.len();
            blocks.push(DocumentBlock {
                location: format!("Metadata · {key_string}"),
                text: text.clone(),
            });
            targets.push(MetadataBlockTarget::Info(field_index));
            fields.push(InfoFieldExtraction {
                key: key.clone(),
                value_ref: if matches!(value, Object::Reference(_)) {
                    resolved_id
                } else {
                    None
                },
            });
        }
        if !fields.is_empty() {
            info_extraction = Some(InfoExtraction { target, fields });
        }
    }

    if let Ok(catalog) = doc.catalog()
        && let Ok(metadata_object) = catalog.get(b"Metadata")
        && let Object::Reference(stream_id) = metadata_object
        && let Ok((_, Object::Stream(stream))) = doc.dereference(metadata_object)
    {
        let data = stream
            .get_plain_content_with_limit(MAX_STREAM_SIZE)
            .map_err(|error| format!("Could not read XMP metadata: {error}"))?;
        let xml = decode_xml_bytes(&data);
        let root =
            parse_xml(&xml).map_err(|error| format!("Could not parse XMP metadata: {error}"))?;
        let mut nodes = Vec::new();
        collect_xmp_text_nodes(&root, &mut Vec::new(), &mut nodes);
        let mut has_xmp_blocks = false;
        for node in &nodes {
            if node.text.trim().is_empty() {
                continue;
            }
            blocks.push(DocumentBlock {
                location: format!("XMP metadata · {}", node.path),
                text: node.text.clone(),
            });
            targets.push(MetadataBlockTarget::Xmp(node.node_index));
            has_xmp_blocks = true;
        }
        if has_xmp_blocks {
            xmp_extraction = Some(XmpExtraction {
                stream_id: *stream_id,
                root,
            });
        }
    }

    if blocks.is_empty() {
        Ok((Vec::new(), None))
    } else {
        Ok((
            blocks,
            Some(MetadataPartExtraction {
                part_index: 0,
                info: info_extraction,
                xmp: xmp_extraction,
                targets,
            }),
        ))
    }
}

fn decode_xml_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

fn collect_xmp_text_nodes(node: &XmlNode, path: &mut Vec<String>, out: &mut Vec<XmpTextNode>) {
    let local = local_name(&node.name);
    let skip = matches!(
        local,
        "RDF" | "Description" | "Seq" | "Bag" | "Alt" | "li" | "xmpmeta"
    );
    if !skip {
        path.push(node.name.clone());
    }
    for child in &node.children {
        match child {
            XmlChild::Element(child_node) => collect_xmp_text_nodes(child_node, path, out),
            XmlChild::Text(text) => {
                let node_index = out.len();
                let path_label = if path.is_empty() {
                    local_name(&node.name).to_owned()
                } else {
                    path.join(" / ")
                };
                out.push(XmpTextNode {
                    node_index,
                    path: path_label,
                    text: text.clone(),
                });
            }
        }
    }
    if !skip {
        path.pop();
    }
}

fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn info_dict_mut(doc: &mut Document, target: InfoDictTarget) -> Result<&mut Dictionary, String> {
    match target {
        InfoDictTarget::TrailerEntry => doc
            .trailer
            .get_mut(b"Info")
            .map_err(|error| format!("Could not access document metadata: {error}"))?
            .as_dict_mut()
            .map_err(|error| format!("Could not access document metadata: {error}")),
        InfoDictTarget::Object(id) => doc
            .get_dictionary_mut(id)
            .map_err(|error| format!("Could not access document metadata: {error}")),
    }
}

fn set_xmp_text_nodes(node: &mut XmlNode, updates: &HashMap<usize, String>, counter: &mut usize) {
    for child in &mut node.children {
        match child {
            XmlChild::Element(child_node) => set_xmp_text_nodes(child_node, updates, counter),
            XmlChild::Text(text) => {
                if let Some(replacement) = updates.get(counter) {
                    *text = replacement.clone();
                }
                *counter += 1;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Form fields
// ---------------------------------------------------------------------------

fn extract_form_fields(
    doc: &Document,
) -> Result<(Vec<DocumentBlock>, Option<FormPartExtraction>), String> {
    let Ok(catalog) = doc.catalog() else {
        return Ok((Vec::new(), None));
    };
    let Ok(acroform_object) = catalog.get(b"AcroForm") else {
        return Ok((Vec::new(), None));
    };
    let Ok((acroform_id, Object::Dictionary(acroform))) = doc.dereference(acroform_object) else {
        return Ok((Vec::new(), None));
    };
    if let Ok(xfa) = acroform.get(b"XFA")
        && !matches!(xfa, Object::Null)
    {
        return Err("PDF files with XFA forms are not supported.".to_owned());
    }
    let acroform_target = if matches!(acroform_object, Object::Reference(_)) {
        AcroFormTarget::Object(acroform_id.expect("reference has an id"))
    } else {
        AcroFormTarget::CatalogEntry
    };
    let Ok(fields_object) = acroform.get(b"Fields") else {
        return Ok((Vec::new(), None));
    };
    let Ok((_, Object::Array(field_items))) = doc.dereference(fields_object) else {
        return Ok((Vec::new(), None));
    };

    let mut blocks = Vec::new();
    let mut fields = Vec::new();
    for item in field_items {
        walk_form_field(doc, item, None, "", 0, &mut blocks, &mut fields)?;
    }

    if blocks.is_empty() {
        Ok((Vec::new(), None))
    } else {
        Ok((
            blocks,
            Some(FormPartExtraction {
                part_index: 0,
                acroform_target,
                fields,
            }),
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_form_field(
    doc: &Document,
    field_object: &Object,
    inherited_ft: Option<Vec<u8>>,
    parent_name: &str,
    depth: usize,
    blocks: &mut Vec<DocumentBlock>,
    fields: &mut Vec<FormFieldExtraction>,
) -> Result<(), String> {
    if depth > 32 {
        return Err("PDF form field nesting is too deep.".to_owned());
    }
    let Ok((resolved_id, Object::Dictionary(field))) = doc.dereference(field_object) else {
        return Ok(());
    };
    let field_id = if matches!(field_object, Object::Reference(_)) {
        resolved_id
    } else {
        None
    };
    let ft = field
        .get(b"FT")
        .and_then(Object::as_name)
        .map(|name| name.to_vec())
        .ok()
        .or(inherited_ft);
    let own_name = field
        .get(b"T")
        .ok()
        .and_then(|value| {
            doc.dereference(value).ok().and_then(|(_, object)| {
                decode_text_string(object).ok().or_else(|| {
                    object
                        .as_name()
                        .ok()
                        .map(|n| String::from_utf8_lossy(n).into_owned())
                })
            })
        })
        .unwrap_or_default();
    let full_name = match (parent_name.is_empty(), own_name.is_empty()) {
        (true, true) => String::new(),
        (true, false) => own_name,
        (false, true) => parent_name.to_owned(),
        (false, false) => format!("{parent_name}.{own_name}"),
    };

    let mut widget_ids = Vec::new();
    let mut has_direct_widget = false;
    if let Ok(kids_object) = field.get(b"Kids")
        && let Ok((_, Object::Array(kids))) = doc.dereference(kids_object)
    {
        let kids_are_fields = kids.iter().any(|kid| {
            matches!(
                doc.dereference(kid),
                Ok((_, Object::Dictionary(kid_dict))) if kid_dict.has(b"T") || kid_dict.has(b"FT")
            )
        });
        if kids_are_fields {
            for kid in kids {
                walk_form_field(doc, kid, ft.clone(), &full_name, depth + 1, blocks, fields)?;
            }
            return Ok(());
        }
        for kid in kids {
            if let Ok(id) = kid.as_reference() {
                widget_ids.push(id);
            } else {
                has_direct_widget = true;
            }
        }
    }

    if !ft
        .as_deref()
        .is_some_and(|name| name == b"Tx" || name == b"Ch")
    {
        return Ok(());
    }

    let value_pair = field
        .get(b"V")
        .ok()
        .and_then(|object| extract_form_string(doc, object));
    let default_pair = field
        .get(b"DV")
        .ok()
        .and_then(|object| extract_form_string(doc, object));
    let value_text = value_pair
        .as_ref()
        .map(|(text, _)| text.clone())
        .filter(|text| !text.trim().is_empty());
    let value_ref = value_pair.and_then(|(_, id)| id);
    let default_text = default_pair
        .as_ref()
        .map(|(text, _)| text.clone())
        .filter(|text| !text.trim().is_empty());
    let dv_ref = default_pair.and_then(|(_, id)| id);
    if value_text.is_none() && default_text.is_none() {
        return Ok(());
    }
    let Some(field_id) = field_id else {
        return Err("Unsupported PDF form structure (inline form field).".to_owned());
    };
    if has_direct_widget {
        return Err("Unsupported PDF form structure (inline widget annotation).".to_owned());
    }
    if field
        .get(b"Subtype")
        .and_then(Object::as_name)
        .is_ok_and(|name| name == b"Widget")
        && !widget_ids.contains(&field_id)
    {
        widget_ids.push(field_id);
    }
    if !widget_ids.contains(&field_id) {
        widget_ids.push(field_id);
    }

    let mut ap_ids = collect_ap_ids_from_dict(doc, field);
    for widget_id in &widget_ids {
        if *widget_id == field_id {
            continue;
        }
        if let Ok(widget) = doc.get_dictionary(*widget_id) {
            ap_ids.extend(collect_ap_ids_from_dict(doc, widget));
        }
    }
    ap_ids.sort();
    ap_ids.dedup();

    let label = if full_name.is_empty() {
        "Unnamed".to_owned()
    } else {
        full_name
    };
    let mut v_block = None;
    let mut dv_block = None;
    if let Some(text) = &value_text {
        v_block = Some(blocks.len());
        blocks.push(DocumentBlock {
            location: format!("Form field · {label}"),
            text: text.clone(),
        });
    }
    if let Some(text) = &default_text {
        dv_block = Some(blocks.len());
        blocks.push(DocumentBlock {
            location: format!("Form field default · {label}"),
            text: text.clone(),
        });
    }
    if v_block.is_none() && dv_block.is_none() {
        return Ok(());
    }
    fields.push(FormFieldExtraction {
        field_id,
        widget_ids,
        v_text: value_text,
        v_ref: value_ref,
        v_block,
        dv_text: default_text,
        dv_ref,
        dv_block,
        ap_ids,
    });
    Ok(())
}

fn extract_form_string(doc: &Document, object: &Object) -> Option<(String, Option<ObjectId>)> {
    let (resolved_id, resolved) = doc.dereference(object).ok()?;
    if !matches!(resolved, Object::String(_, _)) {
        return None;
    }
    let text = decode_text_string(resolved).ok()?;
    let value_ref = if matches!(object, Object::Reference(_)) {
        resolved_id
    } else {
        None
    };
    Some((text, value_ref))
}

fn set_acroform_need_appearances(doc: &mut Document, target: AcroFormTarget) -> Result<(), String> {
    match target {
        AcroFormTarget::CatalogEntry => {
            doc.catalog_mut()
                .map_err(|error| format!("Could not access AcroForm: {error}"))?
                .get_mut(b"AcroForm")
                .map_err(|error| format!("Could not access AcroForm: {error}"))?
                .as_dict_mut()
                .map_err(|error| format!("Could not access AcroForm: {error}"))?
                .set("NeedAppearances", true);
        }
        AcroFormTarget::Object(id) => {
            doc.get_dictionary_mut(id)
                .map_err(|error| format!("Could not access AcroForm: {error}"))?
                .set("NeedAppearances", true);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Preview / placeholder types needed before annotations etc. are added below
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct TextEdit {
    start: usize,
    end: usize,
    replacement: String,
}

fn collect_block_edits(
    suggestions: &[Suggestion],
    part_index: usize,
    block_count: usize,
    global_replacement: &str,
) -> Vec<Vec<TextEdit>> {
    let mut edits = vec![Vec::new(); block_count];
    for (block_index, block_edits) in edits.iter_mut().enumerate() {
        for suggestion in word::resolve_accepted(suggestions, part_index, block_index) {
            block_edits.push(TextEdit {
                start: suggestion.start,
                end: suggestion.end,
                replacement: suggestion.replacement(global_replacement),
            });
        }
    }
    edits
}

fn apply_text_edits(original: &str, edits: &[TextEdit]) -> String {
    let mut chars: Vec<char> = original.chars().collect();
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|edit| std::cmp::Reverse(edit.start));
    for edit in sorted {
        let start = edit.start.min(chars.len());
        let end = edit.end.min(chars.len()).max(start);
        chars.splice(start..end, edit.replacement.chars());
    }
    chars.into_iter().collect()
}

struct Overlay {
    matrix: [f32; 6],
    color: (f32, f32, f32),
    text: Vec<u8>,
}

pub fn export_pdf(
    document: &PdfDocument,
    suggestions: &[Suggestion],
    global_replacement: &str,
    output_path: &Path,
) -> Result<(), String> {
    if output_path == document.path {
        return Err(
            "Choose a different file name so the original document is not overwritten.".to_owned(),
        );
    }

    let mut doc = load_document(&document.original_bytes)?;
    let mut extraction = extract_document(&doc)?;
    let mut fallback_font_id: Option<ObjectId> = None;

    for (page_index, page) in extraction.pages.iter().enumerate() {
        let edits = collect_block_edits(
            suggestions,
            page_index,
            page.blocks.len(),
            global_replacement,
        );
        if edits.iter().all(Vec::is_empty) {
            continue;
        }

        let content_data = doc
            .get_page_content_with_limit(page.page_id, MAX_STREAM_SIZE)
            .map_err(|error| {
                format!("Could not read page {} content: {error}", page.page_number)
            })?;
        let content = Content::decode(&content_data).map_err(|error| {
            format!("Could not parse page {} content: {error}", page.page_number)
        })?;

        let mut removed = vec![false; page.glyphs.len()];
        let mut overlays = Vec::new();
        for (block_index, block_edits) in edits.iter().enumerate() {
            if block_edits.is_empty() {
                continue;
            }
            let block = page
                .blocks
                .get(block_index)
                .ok_or_else(|| "PDF block mapping is inconsistent.".to_owned())?;
            for edit in block_edits {
                let mut first_glyph = None;
                let mut last_glyph = None;
                for piece in &block.pieces {
                    if piece.char_end > edit.start && piece.char_start < edit.end {
                        removed[piece.glyph_index] = true;
                        if first_glyph.is_none() {
                            first_glyph = Some(piece.glyph_index);
                        }
                        last_glyph = Some(piece.glyph_index);
                    }
                }
                let (Some(first_index), Some(last_index)) = (first_glyph, last_glyph) else {
                    continue;
                };
                if edit.replacement.is_empty() {
                    continue;
                }
                let first = &page.glyphs[first_index];
                let last = &page.glyphs[last_index];
                let replacement_width_units: f32 = edit
                    .replacement
                    .chars()
                    .map(helvetica_char_width)
                    .sum::<f32>()
                    / 1000.0;
                let x_axis_length =
                    (first.x_axis.0 * first.x_axis.0 + first.x_axis.1 * first.x_axis.1).sqrt();
                if x_axis_length <= f32::EPSILON {
                    continue;
                }
                let unit_x = (
                    first.x_axis.0 / x_axis_length,
                    first.x_axis.1 / x_axis_length,
                );
                let end_point = (
                    last.baseline.0 + last.advance.0,
                    last.baseline.1 + last.advance.1,
                );
                let span_vector = (
                    end_point.0 - first.baseline.0,
                    end_point.1 - first.baseline.1,
                );
                let span_width = (span_vector.0 * unit_x.0 + span_vector.1 * unit_x.1).max(0.0);
                let replacement_width = replacement_width_units * x_axis_length;
                let fit = if replacement_width > span_width && replacement_width > 0.0 {
                    (span_width / replacement_width).clamp(0.30, 1.0)
                } else {
                    1.0
                };
                let encoded = encode_win_ansi(&edit.replacement);
                if encoded.is_empty() {
                    continue;
                }
                overlays.push(Overlay {
                    matrix: [
                        first.x_axis.0 * fit,
                        first.x_axis.1 * fit,
                        first.y_axis.0,
                        first.y_axis.1,
                        first.origin.0,
                        first.origin.1,
                    ],
                    color: first.color,
                    text: encoded,
                });
            }
        }

        let mut new_operations: Vec<Operation> = Vec::with_capacity(content.operations.len() + 8);
        for (op_index, operation) in content.operations.iter().enumerate() {
            let Some(tokens) = page.ops.get(&op_index) else {
                new_operations.push(operation.clone());
                continue;
            };
            let has_removed = tokens
                .iter()
                .any(|token| matches!(token, OpToken::Glyph(index) if removed[*index]));
            if !has_removed {
                new_operations.push(operation.clone());
                continue;
            }
            let elements = rebuild_tj_elements(tokens, &page.glyphs, &removed);
            match operation.operator.as_str() {
                "Tj" | "TJ" => {
                    if !elements.is_empty() {
                        new_operations.push(Operation::new("TJ", vec![Object::Array(elements)]));
                    }
                }
                "'" => {
                    new_operations.push(Operation::new("T*", vec![]));
                    if !elements.is_empty() {
                        new_operations.push(Operation::new("TJ", vec![Object::Array(elements)]));
                    }
                }
                "\"" => {
                    if let Some(word_spacing) = operation.operands.first().cloned() {
                        new_operations.push(Operation::new("Tw", vec![word_spacing]));
                    }
                    if let Some(char_spacing) = operation.operands.get(1).cloned() {
                        new_operations.push(Operation::new("Tc", vec![char_spacing]));
                    }
                    new_operations.push(Operation::new("T*", vec![]));
                    if !elements.is_empty() {
                        new_operations.push(Operation::new("TJ", vec![Object::Array(elements)]));
                    }
                }
                _ => new_operations.push(operation.clone()),
            }
        }

        if !overlays.is_empty() {
            let font_name = ensure_fallback_font(&mut doc, page.page_id, &mut fallback_font_id)?;
            for overlay in overlays {
                new_operations.push(Operation::new("q", vec![]));
                new_operations.push(Operation::new(
                    "rg",
                    vec![
                        Object::Real(f64::from(overlay.color.0)),
                        Object::Real(f64::from(overlay.color.1)),
                        Object::Real(f64::from(overlay.color.2)),
                    ],
                ));
                new_operations.push(Operation::new("BT", vec![]));
                new_operations.push(Operation::new(
                    "Tf",
                    vec![Object::Name(font_name.clone()), Object::Integer(1)],
                ));
                new_operations.push(Operation::new(
                    "Tm",
                    overlay
                        .matrix
                        .iter()
                        .map(|value| Object::Real(f64::from(*value)))
                        .collect(),
                ));
                new_operations.push(Operation::new(
                    "Tj",
                    vec![Object::String(overlay.text, StringFormat::Hexadecimal)],
                ));
                new_operations.push(Operation::new("ET", vec![]));
                new_operations.push(Operation::new("Q", vec![]));
            }
        }

        let old_content_ids = doc.get_page_contents(page.page_id);
        let encoded = Content {
            operations: new_operations,
        }
        .encode()
        .map_err(|error| {
            format!(
                "Could not encode page {} content: {error}",
                page.page_number
            )
        })?;
        doc.change_page_content(page.page_id, encoded)
            .map_err(|error| {
                format!(
                    "Could not update page {} content: {error}",
                    page.page_number
                )
            })?;
        let current_ids: HashSet<ObjectId> =
            doc.get_page_contents(page.page_id).into_iter().collect();
        for old_id in old_content_ids {
            if !current_ids.contains(&old_id) {
                doc.delete_object(old_id);
            }
        }
    }

    if let Some(annotations) = &extraction.annotations {
        let edits = collect_block_edits(
            suggestions,
            annotations.part_index,
            annotations.annotations.len(),
            global_replacement,
        );
        for (annotation, block_edits) in annotations.annotations.iter().zip(edits.iter()) {
            if block_edits.is_empty() {
                continue;
            }
            let new_text = apply_text_edits(&annotation.text, block_edits);
            if let Some(contents_ref) = annotation.contents_ref {
                *doc.get_object_mut(contents_ref)
                    .map_err(|error| format!("Could not update annotation: {error}"))? =
                    pdf_text_string_object(&new_text);
            } else {
                annotation_dict_mut(&mut doc, &annotation.location)?
                    .set("Contents", pdf_text_string_object(&new_text));
            }
            if annotation.subtype == "FreeText" {
                annotation_dict_mut(&mut doc, &annotation.location)?.remove(b"AP");
                for id in &annotation.ap_ids {
                    doc.delete_object(*id);
                }
            }
        }
    }

    apply_metadata_edits(&mut doc, &mut extraction, suggestions, global_replacement)?;

    apply_form_edits(&mut doc, &extraction, suggestions, global_replacement)?;

    let mut output_bytes = Vec::new();
    doc.save_to(&mut output_bytes)
        .map_err(|error| format!("Could not build anonymized PDF: {error}"))?;
    fs::write(output_path, output_bytes)
        .map_err(|error| format!("Could not write \"{}\": {error}", output_path.display()))?;
    Ok(())
}

fn apply_metadata_edits(
    doc: &mut Document,
    extraction: &mut PdfExtraction,
    suggestions: &[Suggestion],
    global_replacement: &str,
) -> Result<(), String> {
    let Some(metadata_index) = extraction
        .metadata
        .as_ref()
        .map(|metadata| metadata.part_index)
    else {
        return Ok(());
    };
    let original_blocks = extraction
        .parts
        .get(metadata_index)
        .map(|part| part.blocks.clone())
        .unwrap_or_default();
    let metadata = extraction
        .metadata
        .as_mut()
        .expect("metadata part checked above");
    let edits = collect_block_edits(
        suggestions,
        metadata.part_index,
        original_blocks.len(),
        global_replacement,
    );
    let mut info_updates: Vec<(usize, String)> = Vec::new();
    let mut xmp_updates: HashMap<usize, String> = HashMap::new();
    for (block_index, target) in metadata.targets.iter().enumerate() {
        let Some(block_edits) = edits.get(block_index) else {
            continue;
        };
        if block_edits.is_empty() {
            continue;
        }
        let original = original_blocks
            .get(block_index)
            .map(|block| block.text.as_str())
            .unwrap_or("");
        let new_text = apply_text_edits(original, block_edits);
        match target {
            MetadataBlockTarget::Info(index) => info_updates.push((*index, new_text)),
            MetadataBlockTarget::Xmp(node_index) => {
                xmp_updates.insert(*node_index, new_text);
            }
        }
    }

    if let Some(info) = &metadata.info {
        for (field_index, new_text) in info_updates {
            let Some(field) = info.fields.get(field_index) else {
                continue;
            };
            if let Some(id) = field.value_ref {
                *doc.get_object_mut(id)
                    .map_err(|error| format!("Could not update document metadata: {error}"))? =
                    pdf_text_string_object(&new_text);
            } else {
                info_dict_mut(doc, info.target)?
                    .set(field.key.clone(), pdf_text_string_object(&new_text));
            }
        }
    }

    if let Some(xmp) = &mut metadata.xmp
        && !xmp_updates.is_empty()
    {
        let mut counter = 0usize;
        set_xmp_text_nodes(&mut xmp.root, &xmp_updates, &mut counter);
        let serialized = serialize_xml(&xmp.root);
        let stream_id = xmp.stream_id;
        if let Ok(Object::Stream(stream)) = doc.get_object_mut(stream_id) {
            stream.set_plain_content(serialized.into_bytes());
        } else {
            return Err("Could not update XMP metadata stream.".to_owned());
        }
    }

    Ok(())
}

fn apply_form_edits(
    doc: &mut Document,
    extraction: &PdfExtraction,
    suggestions: &[Suggestion],
    global_replacement: &str,
) -> Result<(), String> {
    let Some(forms) = &extraction.forms else {
        return Ok(());
    };
    let block_count = extraction
        .parts
        .get(forms.part_index)
        .map_or(0, |part| part.blocks.len());
    let edits = collect_block_edits(
        suggestions,
        forms.part_index,
        block_count,
        global_replacement,
    );
    let mut modified_any = false;

    for field in &forms.fields {
        let v_edits = field
            .v_block
            .and_then(|block| edits.get(block))
            .map_or(&[][..], Vec::as_slice);
        let dv_edits = field
            .dv_block
            .and_then(|block| edits.get(block))
            .map_or(&[][..], Vec::as_slice);
        let change_v = !v_edits.is_empty();
        let change_dv = !dv_edits.is_empty();
        if !change_v && !change_dv {
            continue;
        }
        modified_any = true;
        let new_v = if change_v {
            field
                .v_text
                .as_ref()
                .map(|text| apply_text_edits(text, v_edits))
        } else {
            None
        };
        let new_dv = if change_dv {
            field
                .dv_text
                .as_ref()
                .map(|text| apply_text_edits(text, dv_edits))
        } else {
            None
        };

        let mut delete_ids = Vec::new();
        if change_v {
            if let Ok(dict) = doc.get_dictionary(field.field_id) {
                if let Ok(Object::Reference(id)) = dict.get(b"RV") {
                    delete_ids.push(*id);
                }
                if !change_dv && let Ok(Object::Reference(id)) = dict.get(b"DV") {
                    delete_ids.push(*id);
                }
            }
            delete_ids.extend_from_slice(&field.ap_ids);
        }

        if let Some(text) = new_v {
            if let Some(id) = field.v_ref {
                *doc.get_object_mut(id)
                    .map_err(|error| format!("Could not update form field: {error}"))? =
                    pdf_text_string_object(&text);
            } else {
                doc.get_dictionary_mut(field.field_id)
                    .map_err(|error| format!("Could not update form field: {error}"))?
                    .set("V", pdf_text_string_object(&text));
            }
        }
        if let Some(text) = new_dv {
            if let Some(id) = field.dv_ref {
                *doc.get_object_mut(id)
                    .map_err(|error| format!("Could not update form field default: {error}"))? =
                    pdf_text_string_object(&text);
            } else {
                doc.get_dictionary_mut(field.field_id)
                    .map_err(|error| format!("Could not update form field default: {error}"))?
                    .set("DV", pdf_text_string_object(&text));
            }
        }

        if change_v {
            {
                let dict = doc
                    .get_dictionary_mut(field.field_id)
                    .map_err(|error| format!("Could not update form field: {error}"))?;
                dict.remove(b"AP");
                dict.remove(b"RV");
                if !change_dv {
                    dict.remove(b"DV");
                }
            }
            for widget_id in &field.widget_ids {
                if *widget_id == field.field_id {
                    continue;
                }
                if let Ok(widget) = doc.get_dictionary_mut(*widget_id) {
                    widget.remove(b"AP");
                }
            }
        }

        delete_ids.sort();
        delete_ids.dedup();
        for id in delete_ids {
            if id != field.field_id {
                doc.delete_object(id);
            }
        }
    }

    if modified_any {
        set_acroform_need_appearances(doc, forms.acroform_target)?;
    }
    Ok(())
}

fn rebuild_tj_elements(tokens: &[OpToken], glyphs: &[Glyph], removed: &[bool]) -> Vec<Object> {
    let mut elements: Vec<Object> = Vec::new();
    let mut bytes: Vec<u8> = Vec::new();
    let mut pending_adjustment = 0.0f32;
    let mut has_pending = false;

    for token in tokens {
        match token {
            OpToken::Glyph(glyph_index) => {
                if removed[*glyph_index] {
                    if !bytes.is_empty() {
                        elements.push(Object::String(
                            std::mem::take(&mut bytes),
                            StringFormat::Hexadecimal,
                        ));
                    }
                    let glyph = &glyphs[*glyph_index];
                    let font_size = if glyph.font_size.abs() > 1e-6 {
                        glyph.font_size
                    } else {
                        12.0
                    };
                    let spacing = glyph.char_spacing
                        + if glyph.is_space {
                            glyph.word_spacing
                        } else {
                            0.0
                        };
                    pending_adjustment += -(glyph.width_units + 1000.0 * spacing / font_size);
                    has_pending = true;
                } else {
                    if has_pending {
                        elements.push(adjustment_object(pending_adjustment));
                        pending_adjustment = 0.0;
                        has_pending = false;
                    }
                    bytes.extend_from_slice(&glyphs[*glyph_index].code);
                }
            }
            OpToken::Number(value) => {
                if !bytes.is_empty() {
                    elements.push(Object::String(
                        std::mem::take(&mut bytes),
                        StringFormat::Hexadecimal,
                    ));
                }
                pending_adjustment += *value;
                has_pending = true;
            }
        }
    }
    if !bytes.is_empty() {
        elements.push(Object::String(bytes, StringFormat::Hexadecimal));
    }
    if has_pending {
        elements.push(adjustment_object(pending_adjustment));
    }
    elements
}

fn adjustment_object(value: f32) -> Object {
    if !value.is_finite() {
        return Object::Integer(0);
    }
    Object::Integer(value.round() as i64)
}

fn helvetica_char_width(character: char) -> f32 {
    let code = u32::from(character);
    if (32..=126).contains(&code) {
        helvetica_ascii_width(code as u8)
    } else {
        556.0
    }
}

fn encode_win_ansi(text: &str) -> Vec<u8> {
    let encoding = Encoding::SimpleEncoding(b"WinAnsiEncoding");
    let mut out = Vec::new();
    for character in text.chars() {
        let mut buffer = [0u8; 4];
        let encoded = Document::encode_text(&encoding, character.encode_utf8(&mut buffer));
        if encoded.is_empty() {
            out.push(b'?');
        } else {
            out.extend_from_slice(&encoded);
        }
    }
    out
}

fn ensure_fallback_font(
    doc: &mut Document,
    page_id: ObjectId,
    font_id: &mut Option<ObjectId>,
) -> Result<Vec<u8>, String> {
    let id = if let Some(id) = *font_id {
        id
    } else {
        let mut font = Dictionary::new();
        font.set("Type", "Font");
        font.set("Subtype", "Type1");
        font.set("BaseFont", "Helvetica");
        font.set("Encoding", "WinAnsiEncoding");
        let id = doc.add_object(font);
        *font_id = Some(id);
        id
    };

    let page_resources_exists = doc
        .get_dictionary(page_id)
        .map(|page| page.has(b"Resources"))
        .unwrap_or(false);
    if !page_resources_exists {
        let inherited = page_resources(doc, page_id).cloned();
        let resources = inherited.unwrap_or_default();
        let page = doc
            .get_dictionary_mut(page_id)
            .map_err(|error| format!("Could not access page resources: {error}"))?;
        page.set("Resources", Object::Dictionary(resources));
    }

    let resources_id = {
        let page = doc
            .get_dictionary(page_id)
            .map_err(|error| format!("Could not access page resources: {error}"))?;
        match page.get(b"Resources").map_err(|error| error.to_string())? {
            Object::Reference(id) => Some(*id),
            Object::Dictionary(_) => None,
            _ => {
                return Err("Unsupported PDF page resources structure.".to_owned());
            }
        }
    };

    let resources = match resources_id {
        Some(id) => doc
            .get_dictionary_mut(id)
            .map_err(|error| format!("Could not access page resources: {error}"))?,
        None => doc
            .get_dictionary_mut(page_id)
            .and_then(|page| page.get_mut(b"Resources")?.as_dict_mut())
            .map_err(|error| format!("Could not access page resources: {error}"))?,
    };

    let fonts_id = match resources.get(b"Font") {
        Ok(Object::Reference(id)) => Some(*id),
        Ok(Object::Dictionary(_)) => None,
        Ok(_) => None,
        Err(_) => {
            resources.set("Font", Object::Dictionary(Dictionary::new()));
            None
        }
    };
    let fonts = match fonts_id {
        Some(id) => doc
            .get_dictionary_mut(id)
            .map_err(|error| format!("Could not access page fonts: {error}"))?,
        None => resources
            .get_mut(b"Font")
            .and_then(Object::as_dict_mut)
            .map_err(|error| format!("Could not access page fonts: {error}"))?,
    };

    let mut name = FALLBACK_FONT_NAME.to_owned();
    let mut suffix = 1u32;
    while fonts.has(name.as_bytes()) {
        suffix += 1;
        name = format!("{FALLBACK_FONT_NAME}{suffix}");
    }
    fonts.set(name.as_bytes().to_vec(), Object::Reference(id));
    Ok(name.into_bytes())
}

// ---------------------------------------------------------------------------
// Minimal structural entry used by later metadata/form helpers
// ---------------------------------------------------------------------------

#[allow(dead_code)]
fn decode_pdf_text(object: &Object) -> Option<String> {
    match object {
        Object::String(_, _) => decode_text_string(object).ok(),
        _ => None,
    }
}

#[allow(dead_code)]
fn pdf_text_string_object(text: &str) -> Object {
    let mut bytes = Vec::new();
    encode_utf16_be(text, &mut bytes);
    Object::String(bytes, StringFormat::Literal)
}

// ---------------------------------------------------------------------------
// XMP XML helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct XmlNode {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<XmlChild>,
    self_closing: bool,
}

#[derive(Debug, Clone)]
enum XmlChild {
    Element(XmlNode),
    Text(String),
}

fn parse_xml(xml: &str) -> Result<XmlNode, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut root: Option<XmlNode> = None;
    let mut stack: Vec<XmlNode> = Vec::new();

    loop {
        let event = reader
            .read_event()
            .map_err(|error| format!("malformed XML: {error}"))?;
        match event {
            Event::Start(start) => stack.push(new_xml_element(&start)?),
            Event::Empty(start) => {
                let mut node = new_xml_element(&start)?;
                node.self_closing = true;
                attach_xml_node(&mut stack, &mut root, node);
            }
            Event::End(_) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| "malformed XML: unexpected closing tag".to_owned())?;
                attach_xml_node(&mut stack, &mut root, node);
            }
            Event::Text(text) => {
                let content = text.xml10_content();
                if !content.is_empty() {
                    append_xml_text(&mut stack, &content);
                }
            }
            Event::GeneralRef(reference) => {
                let resolved = resolve_xml_reference(&reference);
                append_xml_text(&mut stack, &resolved);
            }
            Event::CData(cdata) => {
                let content = cdata.into_inner();
                if !content.is_empty() {
                    append_xml_text(&mut stack, &content);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    root.ok_or_else(|| "malformed XML: missing root element".to_owned())
}

fn new_xml_element(start: &BytesStart<'_>) -> Result<XmlNode, String> {
    let name = start.name().0.to_owned();
    let mut attributes = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| format!("invalid XML attribute: {error}"))?;
        let key = attribute.key.0.to_owned();
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|error| format!("invalid XML attribute value: {error}"))?
            .into_owned();
        attributes.push((key, value));
    }
    Ok(XmlNode {
        name,
        attributes,
        children: Vec::new(),
        self_closing: false,
    })
}

fn resolve_xml_reference(reference: &BytesRef<'_>) -> String {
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

fn attach_xml_node(stack: &mut [XmlNode], root: &mut Option<XmlNode>, node: XmlNode) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(XmlChild::Element(node));
    } else if root.is_none() {
        *root = Some(node);
    }
}

fn append_xml_text(stack: &mut [XmlNode], text: &str) {
    let Some(parent) = stack.last_mut() else {
        return;
    };
    if let Some(XmlChild::Text(existing)) = parent.children.last_mut() {
        existing.push_str(text);
    } else {
        parent.children.push(XmlChild::Text(text.to_owned()));
    }
}

fn serialize_xml(node: &XmlNode) -> String {
    let mut output = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    serialize_xml_node(node, &mut output);
    output
}

fn serialize_xml_node(node: &XmlNode, output: &mut String) {
    output.push('<');
    output.push_str(&node.name);
    for (key, value) in &node.attributes {
        output.push(' ');
        output.push_str(key);
        output.push_str("=\"");
        push_xml_attribute(value, output);
        output.push('"');
    }
    if node.children.is_empty() && node.self_closing {
        output.push_str("/>");
        return;
    }
    output.push('>');
    for child in &node.children {
        match child {
            XmlChild::Element(child_node) => serialize_xml_node(child_node, output),
            XmlChild::Text(text) => push_xml_text(text, output),
        }
    }
    output.push_str("</");
    output.push_str(&node.name);
    output.push('>');
}

fn push_xml_text(text: &str, output: &mut String) {
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            _ => output.push(character),
        }
    }
}

fn push_xml_attribute(value: &str, output: &mut String) {
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            _ => output.push(character),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::Stream;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "data_anonymizer_pdf_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    fn simple_font(doc: &mut Document) -> ObjectId {
        let mut font = Dictionary::new();
        font.set("Type", "Font");
        font.set("Subtype", "Type1");
        font.set("BaseFont", "Helvetica");
        font.set("Encoding", "WinAnsiEncoding");
        doc.add_object(font)
    }

    fn build_page_document(mut doc: Document, font_id: ObjectId, content: &str) -> Document {
        let mut fonts = Dictionary::new();
        fonts.set("F1", font_id);
        let mut resources = Dictionary::new();
        resources.set("Font", fonts);
        let resources_id = doc.add_object(resources);

        let content_id =
            doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));

        let pages_id = doc.new_object_id();
        let page_id = doc.new_object_id();
        let mut page = Dictionary::new();
        page.set("Type", "Page");
        page.set("Parent", pages_id);
        page.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]);
        page.set("Resources", resources_id);
        page.set("Contents", content_id);
        doc.objects.insert(page_id, Object::Dictionary(page));

        let mut pages = Dictionary::new();
        pages.set("Type", "Pages");
        pages.set("Kids", vec![page_id.into()]);
        pages.set("Count", 1i64);
        doc.objects.insert(pages_id, Object::Dictionary(pages));

        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", pages_id);
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", catalog_id);

        doc
    }

    fn page_document(content: &str) -> Document {
        let mut doc = Document::with_version("1.7");
        let font_id = simple_font(&mut doc);
        build_page_document(doc, font_id, content)
    }

    fn document_bytes(mut doc: Document) -> Vec<u8> {
        let mut output = Vec::new();
        doc.save_to(&mut output).unwrap();
        output
    }

    fn load_memory(bytes: Vec<u8>) -> Result<PdfDocument, String> {
        parse_pdf_bytes(Path::new("memory.pdf"), bytes)
    }

    fn block_texts(document: &PdfDocument) -> Vec<String> {
        document
            .parts
            .iter()
            .flat_map(|part| part.blocks.iter().map(|block| block.text.clone()))
            .collect()
    }

    fn page_id(doc: &Document) -> ObjectId {
        *doc.get_pages().get(&1).unwrap()
    }

    fn add_page_annotation(doc: &mut Document, annotation: Dictionary) -> ObjectId {
        let id = doc.add_object(annotation);
        let page_id = page_id(doc);
        let mut items = match doc
            .get_dictionary(page_id)
            .and_then(|page| page.get(b"Annots"))
            .and_then(|object| doc.dereference(object))
            .map(|(_, object)| object)
        {
            Ok(Object::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        items.push(id.into());
        doc.get_dictionary_mut(page_id)
            .unwrap()
            .set("Annots", items);
        id
    }

    fn add_info(doc: &mut Document, author: &str, title: &str) -> ObjectId {
        let mut info = Dictionary::new();
        info.set("Author", pdf_text_string_object(author));
        info.set("Title", pdf_text_string_object(title));
        let id = doc.add_object(info);
        doc.trailer.set("Info", id);
        id
    }

    fn add_xmp(doc: &mut Document, xmp: &str) -> ObjectId {
        let stream_id = doc.add_object(Stream::new(Dictionary::new(), xmp.as_bytes().to_vec()));
        doc.catalog_mut().unwrap().set("Metadata", stream_id);
        stream_id
    }

    fn add_text_form_field(
        doc: &mut Document,
        name: &str,
        value: &str,
        default: Option<&str>,
    ) -> ObjectId {
        let ap_stream_id = doc.add_object(Stream::new(
            Dictionary::new(),
            b"BT /Helv 12 Tf 2 5 Td (Original appearance) Tj ET".to_vec(),
        ));
        let field_id = doc.new_object_id();
        let mut field = Dictionary::new();
        field.set("Type", "Annot");
        field.set("Subtype", "Widget");
        field.set("FT", "Tx");
        field.set("T", pdf_text_string_object(name));
        field.set("V", pdf_text_string_object(value));
        if let Some(default) = default {
            field.set("DV", pdf_text_string_object(default));
        }
        field.set("Rect", vec![50.into(), 600.into(), 250.into(), 620.into()]);
        let mut ap = Dictionary::new();
        ap.set("N", ap_stream_id);
        field.set("AP", ap);
        doc.objects.insert(field_id, Object::Dictionary(field));

        let mut acroform = match doc
            .catalog()
            .and_then(|catalog| catalog.get(b"AcroForm"))
            .and_then(|object| doc.dereference(object))
            .map(|(_, object)| object)
        {
            Ok(Object::Dictionary(dict)) => dict.clone(),
            _ => Dictionary::new(),
        };
        let mut fields = match acroform
            .get(b"Fields")
            .and_then(|object| doc.dereference(object))
            .map(|(_, object)| object)
        {
            Ok(Object::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        fields.push(field_id.into());
        acroform.set("Fields", fields);
        match doc
            .catalog()
            .and_then(|catalog| catalog.get(b"AcroForm"))
            .and_then(|object| object.as_reference())
        {
            Ok(id) => {
                *doc.get_dictionary_mut(id).unwrap() = acroform;
            }
            Err(_) => {
                let id = doc.add_object(acroform);
                doc.catalog_mut().unwrap().set("AcroForm", id);
            }
        }
        let page_id = page_id(doc);
        let mut annots = match doc
            .get_dictionary(page_id)
            .and_then(|page| page.get(b"Annots"))
            .and_then(|object| doc.dereference(object))
            .map(|(_, object)| object)
        {
            Ok(Object::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        annots.push(field_id.into());
        doc.get_dictionary_mut(page_id)
            .unwrap()
            .set("Annots", annots);
        field_id
    }

    fn add_type0_font(doc: &mut Document, characters: &str) -> ObjectId {
        let chars: Vec<char> = characters.chars().collect();
        let mut cid_font = Dictionary::new();
        cid_font.set("Type", "Font");
        cid_font.set("Subtype", "CIDFontType2");
        cid_font.set("BaseFont", "TestCID");
        cid_font.set("DW", 600i64);
        let mut cid_system = Dictionary::new();
        cid_system.set("Registry", pdf_text_string_object("Adobe"));
        cid_system.set("Ordering", pdf_text_string_object("Identity"));
        cid_system.set("Supplement", 0i64);
        cid_font.set("CIDSystemInfo", cid_system);
        let cid_font_id = doc.add_object(cid_font);

        let mut cmap = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
             /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        cmap.push_str(&format!("{} beginbfchar\n", chars.len()));
        for (index, character) in chars.iter().enumerate() {
            let code = index + 1;
            let mut utf16 = [0u16; 2];
            let units = character.encode_utf16(&mut utf16);
            if units.len() == 1 {
                cmap.push_str(&format!("<{:04X}> <{:04X}>\n", code, units[0]));
            } else {
                cmap.push_str(&format!(
                    "<{:04X}> <{:04X}{:04X}>\n",
                    code, units[0], units[1]
                ));
            }
        }
        cmap.push_str(
            "endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend",
        );
        let to_unicode_id = doc.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));

        let mut font = Dictionary::new();
        font.set("Type", "Font");
        font.set("Subtype", "Type0");
        font.set("BaseFont", "TestCID");
        font.set("Encoding", "Identity-H");
        font.set("DescendantFonts", vec![cid_font_id.into()]);
        font.set("ToUnicode", to_unicode_id);
        doc.add_object(font)
    }

    fn type0_hex_string(text: &str, characters: &str) -> String {
        let chars: Vec<char> = characters.chars().collect();
        let mut hex = String::new();
        for character in text.chars() {
            let code = chars.iter().position(|c| *c == character).unwrap() + 1;
            hex.push_str(&format!("{code:04X}"));
        }
        hex
    }

    #[test]
    fn loads_text_from_simple_pdf() {
        let pdf = page_document(
            "BT /F1 12 Tf 72 720 Td (Hello John Doe!) Tj ET\n\
             BT /F1 12 Tf 72 700 Td (Call [PHONE] now.) Tj ET",
        );
        let document = load_memory(document_bytes(pdf)).unwrap();
        assert_eq!(document.parts.len(), 1);
        assert_eq!(document.parts[0].label, "Page 1");
        assert_eq!(
            block_texts(&document),
            vec!["Hello John Doe!", "Call [PHONE] now."]
        );
    }

    #[test]
    fn rejects_pdf_without_text_layer() {
        let pdf = page_document("");
        let error = load_memory(document_bytes(pdf)).unwrap_err();
        assert!(error.contains("no extractable text layer"));
        assert!(error.contains("OCR is not supported"));
    }

    #[test]
    fn rejects_pdf_with_invisible_text_layer() {
        let pdf = page_document("BT /F1 12 Tf 3 Tr 72 720 Td (Hidden John Doe) Tj ET");
        let error = load_memory(document_bytes(pdf)).unwrap_err();
        assert!(error.contains("invisible text"));
        assert!(error.contains("OCR"));
    }

    #[test]
    fn exports_redactions_and_removes_original_text() {
        let pdf = page_document(
            "BT /F1 12 Tf 72 720 Td (Hello John Doe!) Tj ET\n\
             BT /F1 12 Tf 72 700 Td (Call [PHONE] now.) Tj ET",
        );
        let input_bytes = document_bytes(pdf);
        let document = load_memory(input_bytes).unwrap();
        let terms = word::parse_word_terms("John Doe => [PERSON]\n[PHONE]");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 2);

        let output_path = temp_path("redacted.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported = load_memory(output_bytes).unwrap();
        let texts = block_texts(&exported);
        let joined = texts.join("\n");
        assert!(joined.contains("Hello [PERSON]!"), "{joined}");
        assert!(joined.contains("Call [REDACTED] now."), "{joined}");
        assert!(!joined.contains("John Doe"), "{joined}");
        assert!(!joined.contains("[PHONE]"), "{joined}");
    }

    #[test]
    fn exports_redactions_across_show_operators_and_tj_arrays() {
        let pdf = page_document(
            "BT /F1 12 Tf 72 720 Td (Hello ) Tj (John ) Tj (Doe!) Tj ET\n\
             BT /F1 12 Tf 72 700 Td [(Keep ) -20 (John ) 15 (Doe)] TJ ET",
        );
        let document = load_memory(document_bytes(pdf)).unwrap();
        let terms = word::parse_word_terms("John Doe");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 2);

        let output_path = temp_path("split_ops.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported = load_memory(output_bytes).unwrap();
        let joined = block_texts(&exported).join("\n");
        assert!(joined.contains("Hello [REDACTED]!"), "{joined}");
        assert!(joined.contains("Keep [REDACTED]"), "{joined}");
        assert!(!joined.contains("John Doe"), "{joined}");
    }

    #[test]
    fn redacts_annotation_contents() {
        let mut pdf = page_document("BT /F1 12 Tf 72 720 Td (Body text) Tj ET");
        let mut annotation = Dictionary::new();
        annotation.set("Type", "Annot");
        annotation.set("Subtype", "Text");
        annotation.set("T", pdf_text_string_object("Alice"));
        annotation.set(
            "Contents",
            pdf_text_string_object("Please call John Doe about this page."),
        );
        add_page_annotation(&mut pdf, annotation);

        let document = load_memory(document_bytes(pdf)).unwrap();
        let annotation_part = document
            .parts
            .iter()
            .find(|part| part.label == "Comments & annotations")
            .expect("annotation part");
        assert_eq!(annotation_part.blocks.len(), 1);
        assert_eq!(
            annotation_part.blocks[0].text,
            "Please call John Doe about this page."
        );
        assert_eq!(
            annotation_part.blocks[0].location,
            "Comment by Alice · Page 1"
        );

        let terms = word::parse_word_terms("John Doe");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 1);
        let output_path = temp_path("annotation.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported = load_memory(output_bytes).unwrap();
        let exported_part = exported
            .parts
            .iter()
            .find(|part| part.label == "Comments & annotations")
            .expect("annotation part");
        assert_eq!(
            exported_part.blocks[0].text,
            "Please call [REDACTED] about this page."
        );
    }

    #[test]
    fn redacts_info_dictionary_and_xmp_metadata() {
        let mut pdf = page_document("BT /F1 12 Tf 72 720 Td (Body text) Tj ET");
        add_info(&mut pdf, "John Doe", "Report for Example GmbH");
        let xmp = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/">
      <dc:creator><rdf:Seq><rdf:li>John Doe</rdf:li></rdf:Seq></dc:creator>
      <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Report for Example GmbH</rdf:li></rdf:Alt></dc:title>
      <xmp:CreatorTool>Example GmbH Writer</xmp:CreatorTool>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;
        add_xmp(&mut pdf, xmp);

        let document = load_memory(document_bytes(pdf)).unwrap();
        let metadata_part = document
            .parts
            .iter()
            .find(|part| part.label == "Document metadata")
            .expect("metadata part");
        let metadata_text = metadata_part
            .blocks
            .iter()
            .map(|block| block.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(metadata_text.contains("John Doe"), "{metadata_text}");
        assert!(
            metadata_text.contains("Report for Example GmbH"),
            "{metadata_text}"
        );
        assert!(
            metadata_part
                .blocks
                .iter()
                .any(|block| block.location.starts_with("XMP metadata")),
            "{metadata_text}"
        );

        let terms = word::parse_word_terms("John Doe\nExample GmbH");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert!(suggestions.len() >= 4);
        let output_path = temp_path("metadata.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported_doc = Document::load_mem(&output_bytes).unwrap();
        let info = exported_doc
            .get_dictionary(
                exported_doc
                    .trailer
                    .get(b"Info")
                    .unwrap()
                    .as_reference()
                    .unwrap(),
            )
            .unwrap();
        let author = decode_text_string(
            exported_doc
                .dereference(info.get(b"Author").unwrap())
                .unwrap()
                .1,
        )
        .unwrap();
        let title = decode_text_string(
            exported_doc
                .dereference(info.get(b"Title").unwrap())
                .unwrap()
                .1,
        )
        .unwrap();
        assert_eq!(author, "[REDACTED]");
        assert_eq!(title, "Report for [REDACTED]");
        let metadata_stream = exported_doc
            .catalog()
            .unwrap()
            .get(b"Metadata")
            .and_then(|object| exported_doc.dereference(object))
            .map(|(_, object)| object)
            .unwrap();
        let Object::Stream(stream) = metadata_stream else {
            panic!("metadata stream missing");
        };
        let xmp_text = String::from_utf8_lossy(&stream.get_plain_content().unwrap()).into_owned();
        parse_xml(&xmp_text).expect("exported XMP remains well-formed");
        assert!(!xmp_text.contains("John Doe"), "{xmp_text}");
        assert!(!xmp_text.contains("Example GmbH"), "{xmp_text}");
        assert!(xmp_text.contains("[REDACTED]"), "{xmp_text}");
    }

    #[test]
    fn redacts_form_field_value_and_removes_existing_appearance() {
        let mut pdf = page_document("BT /F1 12 Tf 72 720 Td (Body text) Tj ET");
        add_text_form_field(
            &mut pdf,
            "customer_name",
            "John Doe",
            Some("John Doe default"),
        );

        let document = load_memory(document_bytes(pdf)).unwrap();
        let form_part = document
            .parts
            .iter()
            .find(|part| part.label == "Form fields")
            .expect("form fields part");
        assert_eq!(form_part.blocks.len(), 2);
        assert_eq!(form_part.blocks[0].text, "John Doe");
        assert_eq!(form_part.blocks[1].text, "John Doe default");

        let terms = word::parse_word_terms("John Doe");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 2);
        let output_path = temp_path("forms.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported_doc = Document::load_mem(&output_bytes).unwrap();
        for object in exported_doc.objects.values() {
            if let Object::Stream(stream) = object
                && let Ok(data) = stream.get_plain_content()
            {
                assert!(
                    !String::from_utf8_lossy(&data).contains("Original appearance"),
                    "old form appearance stream must be removed"
                );
            }
        }
        let field_id = exported_doc
            .catalog()
            .unwrap()
            .get(b"AcroForm")
            .and_then(|object| exported_doc.dereference(object))
            .map(|(_, object)| object)
            .unwrap();
        let Object::Dictionary(acroform) = field_id else {
            panic!("AcroForm missing");
        };
        assert_eq!(
            acroform.get(b"NeedAppearances").unwrap(),
            &Object::Boolean(true)
        );
        let fields = acroform
            .get(b"Fields")
            .and_then(|object| exported_doc.dereference(object))
            .map(|(_, object)| object)
            .unwrap();
        let Object::Array(fields) = fields else {
            panic!("fields array missing");
        };
        let field_id = fields[0].as_reference().unwrap();
        let field = exported_doc.get_dictionary(field_id).unwrap();
        assert_eq!(
            decode_text_string(&field.get(b"V").unwrap().clone()).unwrap(),
            "[REDACTED]"
        );
        assert_eq!(
            decode_text_string(&field.get(b"DV").unwrap().clone()).unwrap(),
            "[REDACTED] default"
        );
        assert!(!field.has(b"AP"), "form appearance must be cleared");
    }

    #[test]
    fn redacts_text_using_type0_identity_font_with_tounicode_cmap() {
        let characters = "Hello John Doe!";
        let mut pdf = Document::with_version("1.7");
        let font_id = add_type0_font(&mut pdf, characters);
        let hex = type0_hex_string(characters, characters);
        let content = format!("BT /F1 12 Tf 72 720 Td <{hex}> Tj ET");
        let pdf = build_page_document(pdf, font_id, &content);

        let document = load_memory(document_bytes(pdf)).unwrap();
        assert_eq!(block_texts(&document), vec!["Hello John Doe!"]);
        let terms = word::parse_word_terms("John Doe");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 1);
        let output_path = temp_path("type0.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported = load_memory(output_bytes).unwrap();
        let joined = block_texts(&exported).join("\n");
        assert!(joined.contains("Hello [REDACTED]!"), "{joined}");
        assert!(!joined.contains("John Doe"), "{joined}");
    }

    #[test]
    fn rejects_pdf_with_form_xobject_text() {
        let mut pdf = Document::with_version("1.7");
        let font_id = simple_font(&mut pdf);
        let mut form_fonts = Dictionary::new();
        form_fonts.set("F1", font_id);
        let mut form_resources = Dictionary::new();
        form_resources.set("Font", form_fonts);
        let mut form_dict = Dictionary::new();
        form_dict.set("Type", "XObject");
        form_dict.set("Subtype", "Form");
        form_dict.set("BBox", vec![0.into(), 0.into(), 200.into(), 50.into()]);
        form_dict.set("Resources", form_resources);
        let form_id = pdf.add_object(Stream::new(
            form_dict,
            b"BT /F1 12 Tf 0 0 Td (Hidden form text John Doe) Tj ET".to_vec(),
        ));
        let mut pdf = build_page_document(pdf, font_id, "q 1 0 0 1 0 0 cm /Fm1 Do Q");
        let page_id = page_id(&pdf);
        let resources_id = pdf
            .get_dictionary(page_id)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_reference()
            .unwrap();
        let mut xobjects = Dictionary::new();
        xobjects.set("Fm1", form_id);
        pdf.get_dictionary_mut(resources_id)
            .unwrap()
            .set("XObject", xobjects);

        let error = load_memory(document_bytes(pdf)).unwrap_err();
        assert!(error.contains("embedded form objects"), "{error}");
    }

    #[test]
    fn rejects_xfa_forms() {
        let mut pdf = page_document("BT /F1 12 Tf 72 720 Td (Body text) Tj ET");
        let mut acroform = Dictionary::new();
        acroform.set("XFA", vec![1i64.into()]);
        let acroform_id = pdf.add_object(acroform);
        pdf.catalog_mut().unwrap().set("AcroForm", acroform_id);

        let error = load_memory(document_bytes(pdf)).unwrap_err();
        assert!(error.contains("XFA"), "{error}");
    }

    #[test]
    fn keeps_rejected_suggestions_unchanged_and_applies_manual_marks() {
        let pdf = page_document("BT /F1 12 Tf 72 720 Td (John Doe and Secret Project) Tj ET");
        let document = load_memory(document_bytes(pdf)).unwrap();
        let terms = word::parse_word_terms("John Doe");
        let mut suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 1);
        suggestions[0].accepted = false;
        suggestions.push(Suggestion {
            part_index: 0,
            block_index: 0,
            start: 13,
            end: 19,
            original: "Secret".to_owned(),
            replacement_override: None,
            accepted: true,
            manual: true,
        });

        let output_path = temp_path("manual.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported = load_memory(output_bytes).unwrap();
        let joined = block_texts(&exported).join("\n");
        assert!(
            joined.contains("John Doe and [REDACTED] Project"),
            "{joined}"
        );
        assert!(!joined.contains("Secret"), "{joined}");
    }

    #[test]
    fn exports_multiple_pages_and_replaces_old_content_streams() {
        let mut doc = Document::with_version("1.7");
        let font_id = simple_font(&mut doc);
        let mut fonts = Dictionary::new();
        fonts.set("F1", font_id);
        let mut resources = Dictionary::new();
        resources.set("Font", fonts);
        let resources_id = doc.add_object(resources);
        let stream_one = doc.add_object(Stream::new(
            Dictionary::new(),
            b"BT /F1 12 Tf 72 720 Td (Hello John ) Tj".to_vec(),
        ));
        let stream_two = doc.add_object(Stream::new(Dictionary::new(), b"(Doe!) Tj ET".to_vec()));
        let page_two_content = doc.add_object(Stream::new(
            Dictionary::new(),
            b"BT /F1 12 Tf 72 720 Td (Second page [PHONE]) Tj ET".to_vec(),
        ));

        let pages_id = doc.new_object_id();
        let page_one_id = doc.new_object_id();
        let page_two_id = doc.new_object_id();
        let mut page_one = Dictionary::new();
        page_one.set("Type", "Page");
        page_one.set("Parent", pages_id);
        page_one.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]);
        page_one.set("Resources", resources_id);
        page_one.set("Contents", vec![stream_one.into(), stream_two.into()]);
        doc.objects
            .insert(page_one_id, Object::Dictionary(page_one));
        let mut page_two = Dictionary::new();
        page_two.set("Type", "Page");
        page_two.set("Parent", pages_id);
        page_two.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]);
        page_two.set("Resources", resources_id);
        page_two.set("Contents", page_two_content);
        doc.objects
            .insert(page_two_id, Object::Dictionary(page_two));
        let mut pages = Dictionary::new();
        pages.set("Type", "Pages");
        pages.set("Kids", vec![page_one_id.into(), page_two_id.into()]);
        pages.set("Count", 2i64);
        doc.objects.insert(pages_id, Object::Dictionary(pages));
        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", pages_id);
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", catalog_id);

        let document = load_memory(document_bytes(doc)).unwrap();
        assert_eq!(document.parts.len(), 2);
        assert_eq!(document.parts[0].label, "Page 1");
        assert_eq!(document.parts[1].label, "Page 2");
        let terms = word::parse_word_terms("John Doe\n[PHONE]");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 2);

        let output_path = temp_path("multipage.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported_doc = Document::load_mem(&output_bytes).unwrap();
        assert_eq!(exported_doc.get_pages().len(), 2);
        for object in exported_doc.objects.values() {
            if let Object::Stream(stream) = object
                && let Ok(data) = stream.get_plain_content()
            {
                let text = String::from_utf8_lossy(&data);
                assert!(!text.contains("Hello John"), "{text}");
                assert!(!text.contains("Second page [PHONE]"), "{text}");
            }
        }
        let exported = load_memory(output_bytes).unwrap();
        let joined = block_texts(&exported).join("\n");
        assert!(joined.contains("Hello [REDACTED]!"), "{joined}");
        assert!(joined.contains("Second page [REDACTED]"), "{joined}");
    }

    #[test]
    fn exports_apostrophe_and_quote_text_operators() {
        let pdf = page_document(
            "BT /F1 12 Tf 14 TL 72 720 Td (First line) Tj (Second John Doe) ' 0 0 (Third [PHONE]) \" ET",
        );
        let document = load_memory(document_bytes(pdf)).unwrap();
        let texts = block_texts(&document);
        assert_eq!(
            texts,
            vec!["First line", "Second John Doe", "Third [PHONE]"]
        );

        let terms = word::parse_word_terms("John Doe\n[PHONE]");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        assert_eq!(suggestions.len(), 2);
        let output_path = temp_path("apostrophe.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported = load_memory(output_bytes).unwrap();
        let texts = block_texts(&exported);
        assert!(texts.contains(&"First line".to_owned()), "{texts:?}");
        assert!(texts.contains(&"Second [REDACTED]".to_owned()), "{texts:?}");
        assert!(texts.contains(&"Third [REDACTED]".to_owned()), "{texts:?}");
    }

    #[test]
    fn refuses_to_overwrite_original_and_uses_pdf_default_name() {
        let pdf = page_document("BT /F1 12 Tf 72 720 Td (John Doe) Tj ET");
        let document = load_memory(document_bytes(pdf)).unwrap();
        let terms = word::parse_word_terms("John Doe");
        let suggestions = word::scan_parts(&document.parts, &terms, &[]);
        let error = export_pdf(
            &document,
            &suggestions,
            "[REDACTED]",
            Path::new("memory.pdf"),
        )
        .unwrap_err();
        assert!(error.contains("different file name"));

        let mut named = document.clone();
        named.path = PathBuf::from("/tmp/Customer Report.pdf");
        named.file_name = "Customer Report.pdf".to_owned();
        assert_eq!(
            default_export_file_name(&named),
            "Customer Report_anonymized.pdf"
        );
    }

    #[test]
    fn changing_form_value_removes_default_value_and_appearance() {
        let mut pdf = page_document("BT /F1 12 Tf 72 720 Td (Body text) Tj ET");
        add_text_form_field(
            &mut pdf,
            "customer_name",
            "John Doe",
            Some("John Doe default"),
        );

        let document = load_memory(document_bytes(pdf)).unwrap();
        let form_part_index = document
            .parts
            .iter()
            .position(|part| part.label == "Form fields")
            .unwrap();
        let terms = word::parse_word_terms("John Doe");
        let mut suggestions = word::scan_parts(&document.parts, &terms, &[]);
        for suggestion in &mut suggestions {
            if suggestion.part_index == form_part_index && suggestion.block_index == 1 {
                suggestion.accepted = false;
            }
        }
        assert_eq!(
            suggestions
                .iter()
                .filter(|suggestion| suggestion.accepted)
                .count(),
            1
        );

        let output_path = temp_path("form_value_only.pdf");
        export_pdf(&document, &suggestions, "[REDACTED]", &output_path).unwrap();
        let output_bytes = fs::read(&output_path).unwrap();
        fs::remove_file(&output_path).ok();

        let exported_doc = Document::load_mem(&output_bytes).unwrap();
        let acroform = exported_doc
            .catalog()
            .unwrap()
            .get(b"AcroForm")
            .and_then(|object| exported_doc.dereference(object))
            .map(|(_, object)| object)
            .unwrap();
        let Object::Dictionary(acroform) = acroform else {
            panic!("AcroForm missing");
        };
        let Object::Array(fields) = acroform
            .get(b"Fields")
            .and_then(|object| exported_doc.dereference(object))
            .map(|(_, object)| object)
            .unwrap()
        else {
            panic!("Fields missing");
        };
        let field = exported_doc
            .get_dictionary(fields[0].as_reference().unwrap())
            .unwrap();
        assert_eq!(
            decode_text_string(field.get(b"V").unwrap()).unwrap(),
            "[REDACTED]"
        );
        assert!(
            !field.has(b"DV"),
            "unaccepted default value must be removed"
        );
        assert!(!field.has(b"AP"), "appearance must be removed");
    }
}
