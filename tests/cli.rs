use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "data_anonymizer_cli_test_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_data_anonymizer_cli"));
        command
            .env("XDG_CONFIG_HOME", self.path.join("config"))
            .env("APPDATA", self.path.join("appdata"))
            .env("HOME", self.path.join("home"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn cli_anonymizes_csv_with_primary_key_header_row_dry_run_and_overwrite_protection() {
    let dir = TestDir::new("csv");
    let input = dir.path("preamble.csv");
    fs::write(
        &input,
        "Report title,,\nGenerated,2026-01-01,\nID,Name,Phone\n1,Alice,555-0100\n2,Bob,555-0101\n",
    )
    .unwrap();
    let output = dir.path("out.csv");

    let dry_run = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--terms",
        "name, phone",
        "--header-row",
        "3",
        "--dry-run",
    ]);
    assert!(dry_run.status.success(), "{}", stderr(&dry_run));
    assert!(stdout(&dry_run).contains("Dry run: no file written."));
    assert!(stdout(&dry_run).contains("Matched columns: 2"));
    assert!(stdout(&dry_run).contains("Cells that would be anonymized: 4"));
    assert!(!dir.path("preamble_anonymized.csv").exists());

    let run = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--terms",
        "name, phone",
        "--header-row",
        "3",
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    let exported = fs::read_to_string(&output).unwrap();
    assert!(exported.contains("Report title,,"));
    assert!(exported.contains("ID,Name,Phone"));
    assert!(exported.contains("1,1_Name,1_Phone"));
    assert!(exported.contains("2,2_Name,2_Phone"));

    let overwrite = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--terms",
        "name, phone",
        "--header-row",
        "3",
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(!overwrite.status.success());
    assert!(stderr(&overwrite).contains("already exists"));
    assert!(stderr(&overwrite).contains("--force"));

    let forced = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--terms",
        "name, phone",
        "--header-row",
        "3",
        "--output",
        output.to_str().unwrap(),
        "--force",
    ]);
    assert!(forced.status.success(), "{}", stderr(&forced));

    let same_input = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--output",
        input.to_str().unwrap(),
        "--force",
    ]);
    assert!(!same_input.status.success());
    assert!(stderr(&same_input).contains("never overwritten"));

    let primary_key = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--terms",
        "name, phone",
        "--header-row",
        "3",
        "--primary-key",
        "Name",
        "--output",
        dir.path("pk.csv").to_str().unwrap(),
    ]);
    assert!(primary_key.status.success(), "{}", stderr(&primary_key));
    let pk_output = fs::read_to_string(dir.path("pk.csv")).unwrap();
    assert!(pk_output.contains("1,Alice,Alice_Phone"));
    assert!(pk_output.contains("2,Bob,Bob_Phone"));
}

#[test]
fn cli_anonymizes_xml_table_and_document_modes_with_comments_control() {
    let dir = TestDir::new("xml");
    let input = dir.path("input.xml");
    fs::write(
        &input,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Reviewed by Jane Doe -->
<Root>
  <Items>
    <Item id="1" name="Alice"><City>Berlin</City></Item>
    <Item id="2" name="Bob"><City>Hamburg</City></Item>
  </Items>
  <Note><![CDATA[Contact [NAME]]]></Note>
</Root>
"#,
    )
    .unwrap();

    let missing_mode = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--output",
        dir.path("missing.xml").to_str().unwrap(),
    ]);
    assert!(!missing_mode.status.success());
    assert!(stderr(&missing_mode).contains("--xml-mode"));

    let table_output = dir.path("table.xml");
    let table_run = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--xml-mode",
        "table",
        "--terms",
        "name",
        "--output",
        table_output.to_str().unwrap(),
    ]);
    assert!(table_run.status.success(), "{}", stderr(&table_run));
    let table_exported = fs::read_to_string(&table_output).unwrap();
    assert!(table_exported.contains(r#"name="1_@name""#));
    assert!(table_exported.contains(r#"name="2_@name""#));
    assert!(table_exported.contains("<!-- Reviewed by Jane Doe -->"));
    assert!(table_exported.contains("<![CDATA[Contact [NAME]]]>"));

    let document_output = dir.path("document.xml");
    let document_run = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--xml-mode",
        "document",
        "--terms",
        "[NAME]",
        "--terms",
        "Jane Doe",
        "--replacement",
        "[MASK]",
        "--exclude-comments",
        "--output",
        document_output.to_str().unwrap(),
    ]);
    assert!(document_run.status.success(), "{}", stderr(&document_run));
    let document_exported = fs::read_to_string(&document_output).unwrap();
    assert!(document_exported.contains("<![CDATA[Contact [MASK]]]>"));
    assert!(document_exported.contains("<!-- Reviewed by Jane Doe -->"));

    let include_comments = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--xml-mode",
        "document",
        "--terms",
        "[NAME]",
        "--terms",
        "Jane Doe",
        "--replacement",
        "[MASK]",
        "--output",
        dir.path("document_with_comments.xml").to_str().unwrap(),
    ]);
    assert!(
        include_comments.status.success(),
        "{}",
        stderr(&include_comments)
    );
    let include_exported = fs::read_to_string(dir.path("document_with_comments.xml")).unwrap();
    assert!(include_exported.contains("<!-- Reviewed by [MASK] -->"));
}

#[test]
fn cli_terms_and_replacement_commands_update_shared_config() {
    let dir = TestDir::new("settings");

    let initial = dir.run(&["terms", "list", "--list", "spreadsheet"]);
    assert!(initial.status.success(), "{}", stderr(&initial));
    assert!(stdout(&initial).contains("name, address, phone"));

    let added = dir.run(&[
        "terms",
        "add",
        "--list",
        "spreadsheet",
        "customer id, phone",
    ]);
    assert!(added.status.success(), "{}", stderr(&added));
    assert!(stdout(&added).contains("Added 1 spreadsheet term"));

    let listed = dir.run(&["terms", "list", "--list", "spreadsheet"]);
    assert!(stdout(&listed).contains("customer id"));
    assert_eq!(stdout(&listed).matches("phone").count(), 1);

    let removed = dir.run(&["terms", "remove", "--list", "spreadsheet", "phone"]);
    assert!(removed.status.success(), "{}", stderr(&removed));
    let listed = dir.run(&["terms", "list", "--list", "spreadsheet"]);
    assert!(!stdout(&listed).contains("phone"));
    assert!(stdout(&listed).contains("customer id"));

    let set = dir.run(&["terms", "set", "--list", "spreadsheet", "alpha, beta"]);
    assert!(set.status.success(), "{}", stderr(&set));
    let listed = dir.run(&["terms", "list", "--list", "spreadsheet"]);
    assert_eq!(stdout(&listed).trim(), "alpha, beta");

    let reset = dir.run(&["terms", "reset", "--list", "spreadsheet"]);
    assert!(reset.status.success(), "{}", stderr(&reset));
    let listed = dir.run(&["terms", "list", "--list", "spreadsheet"]);
    assert!(stdout(&listed).contains("name, address, phone"));

    let doc_add = dir.run(&[
        "terms",
        "add",
        "--list",
        "document",
        "Acme Corp => [ORG]",
        "Jane Roe",
    ]);
    assert!(doc_add.status.success(), "{}", stderr(&doc_add));
    let doc_list = dir.run(&["terms", "list", "--list", "document"]);
    assert!(stdout(&doc_list).contains("Acme Corp => [ORG]"));
    assert!(stdout(&doc_list).contains("Jane Roe"));

    let doc_remove = dir.run(&["terms", "remove", "--list", "document", "jane roe"]);
    assert!(doc_remove.status.success(), "{}", stderr(&doc_remove));
    let doc_list = dir.run(&["terms", "list", "--list", "document"]);
    assert!(!stdout(&doc_list).contains("Jane Roe"));

    let replacement_set = dir.run(&["replacement", "set", "[MASK]"]);
    assert!(
        replacement_set.status.success(),
        "{}",
        stderr(&replacement_set)
    );
    let replacement_get = dir.run(&["replacement", "get"]);
    assert_eq!(stdout(&replacement_get).trim(), "[MASK]");
    let replacement_reset = dir.run(&["replacement", "reset"]);
    assert!(
        replacement_reset.status.success(),
        "{}",
        stderr(&replacement_reset)
    );
    let replacement_get = dir.run(&["replacement", "get"]);
    assert_eq!(stdout(&replacement_get).trim(), "[REDACTED]");
}

#[test]
fn cli_anonymizes_docx_with_configured_document_terms_and_terms_file() {
    let dir = TestDir::new("docx");
    let input = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("example")
        .join("example_word_customer_letter.docx");
    let output = dir.path("letter.docx");

    let run = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    let bytes = fs::read(&output).unwrap();
    assert!(bytes.starts_with(b"PK"));

    let terms_file = dir.path("custom_terms.txt");
    fs::write(&terms_file, "John Doe => [PERSON]\n").unwrap();
    let custom_output = dir.path("letter_custom.docx");
    let run = dir.run(&[
        "--input",
        input.to_str().unwrap(),
        "--terms-file",
        terms_file.to_str().unwrap(),
        "--output",
        custom_output.to_str().unwrap(),
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(custom_output.exists());
    let configured = dir.run(&["terms", "list", "--list", "document"]);
    assert!(stdout(&configured).contains("John Doe => [PERSON]"));
    assert!(stdout(&configured).contains("Example GmbH => [ORGANIZATION]"));
}
