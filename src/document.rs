use std::path::Path;

use crate::import::{self, LoadedFile};
use crate::pdf::{self, PdfDocument};
use crate::word::{self, WordDocument};
use crate::xml::{self, XmlDocument};

pub enum LoadedContent {
    Spreadsheet(LoadedFile),
    Word(WordDocument),
    Pdf(PdfDocument),
    Xml(XmlDocument),
}

pub fn load_content(path: &Path) -> Result<LoadedContent, String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);

    match extension.as_deref() {
        Some("docx") => word::load_docx(path).map(LoadedContent::Word),
        Some("pdf") => pdf::load_pdf(path).map(LoadedContent::Pdf),
        Some("xml") => xml::load_xml(path).map(LoadedContent::Xml),
        Some("doc") => Err(
            "Legacy Word documents (.doc) are not supported. Open the file in Word or LibreOffice and save it as .docx, then try again."
                .to_owned(),
        ),
        _ => import::load_file(path).map(LoadedContent::Spreadsheet),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "data_anonymizer_document_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    #[test]
    fn rejects_legacy_doc_files_with_clear_message() {
        let path = temp_path("legacy.doc");
        fs::write(&path, b"not a real doc").unwrap();

        let error = match load_content(&path) {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        };
        fs::remove_file(&path).ok();

        assert!(error.contains("Legacy Word documents (.doc) are not supported"));
        assert!(error.contains(".docx"));
    }

    #[test]
    fn routes_docx_to_word_loader_and_reports_invalid_packages() {
        let path = temp_path("broken.docx");
        fs::write(&path, b"not a zip").unwrap();

        let error = match load_content(&path) {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        };
        fs::remove_file(&path).ok();

        assert!(error.contains("Not a valid .docx file"));
    }

    #[test]
    fn routes_pdf_to_pdf_loader_and_reports_invalid_files() {
        let path = temp_path("broken.pdf");
        fs::write(&path, b"not a pdf").unwrap();

        let error = match load_content(&path) {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        };
        fs::remove_file(&path).ok();

        assert!(error.contains("Not a valid PDF file"));
    }

    #[test]
    fn routes_xml_to_xml_loader_and_reports_invalid_files() {
        let path = temp_path("valid.xml");
        fs::write(&path, b"<Root><Name>Alice</Name></Root>").unwrap();

        let result = load_content(&path);
        fs::remove_file(&path).ok();
        assert!(matches!(result, Ok(LoadedContent::Xml(_))));

        let path = temp_path("broken.xml");
        fs::write(&path, b"<Root><Name>Alice</Root>").unwrap();
        let error = match load_content(&path) {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        };
        fs::remove_file(&path).ok();
        assert!(error.contains("Malformed XML") || error.contains("mismatched"));
    }
}
