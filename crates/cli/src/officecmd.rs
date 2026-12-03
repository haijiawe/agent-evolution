//! `hearth office`: native DOCX/XLSX/PPTX read and write.
//!
//! The command is deliberately JSON-in/JSON-out so the `office` skill can
//! generate one spec, run one command, and read one report. It does not need
//! Python, LibreOffice, or an Office installation for native formats.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use crate::officefmt::{self, OfficeError, OfficeSummary, WriteSpec};

const USAGE: &str = "\
usage: hearth office <command> [flags]

commands:
  read <path>                 summarize a .docx, .xlsx or .pptx
  write <path> --spec <file>  write a .docx, .xlsx or .pptx from a JSON spec

flags:
  --json                      machine-readable output
  --spec <file|->             JSON write specification; - reads stdin
";

pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        let _ = stderr.write_all(USAGE.as_bytes());
        return 2;
    };
    if matches!(command, "-h" | "-help" | "--help") {
        let _ = stdout.write_all(USAGE.as_bytes());
        return 0;
    }
    match command {
        "read" => read(&args[1..], stdout, stderr),
        "write" => write(&args[1..], stdout, stderr),
        other => {
            let _ = writeln!(stderr, "hearth office: unknown command {other:?}\n");
            let _ = stderr.write_all(USAGE.as_bytes());
            2
        }
    }
}

fn read(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let mut path = None;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "-h" | "-help" | "--help" => {
                let _ = stdout.write_all(USAGE.as_bytes());
                return 0;
            }
            value if value.starts_with('-') => {
                return usage_error(stderr, &format!("unknown flag {value:?}"));
            }
            value => {
                if path.is_some() {
                    return usage_error(stderr, "read takes exactly one path");
                }
                path = Some(value);
            }
        }
    }
    let Some(path) = path else {
        return usage_error(stderr, "read needs a .docx, .xlsx or .pptx path");
    };
    match officefmt::read(Path::new(path)) {
        Ok(summary) => {
            if json {
                print_json(stdout, stderr, &summary)
            } else {
                print_human(stdout, &summary);
                0
            }
        }
        Err(error) => report_error(stderr, &error),
    }
}

fn write(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let mut path = None;
    let mut spec = None;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => json = true,
            "--spec" => {
                let Some(value) = args.get(index + 1) else {
                    return usage_error(stderr, "--spec needs a file path or -");
                };
                if value != "-" && value.starts_with('-') {
                    return usage_error(stderr, "--spec needs a file path or -");
                }
                spec = Some(value.clone());
                index += 1;
            }
            "-h" | "-help" | "--help" => {
                let _ = stdout.write_all(USAGE.as_bytes());
                return 0;
            }
            value if value.starts_with('-') => {
                return usage_error(stderr, &format!("unknown flag {value:?}"));
            }
            value => {
                if path.is_some() {
                    return usage_error(stderr, "write takes exactly one path");
                }
                path = Some(value);
            }
        }
        index += 1;
    }
    let (Some(path), Some(spec)) = (path, spec) else {
        return usage_error(stderr, "write needs a path and --spec <file|->");
    };
    let text = match read_spec(&spec) {
        Ok(text) => text,
        Err(error) => return report_error(stderr, &error),
    };
    let spec: WriteSpec = match serde_json::from_str(&text) {
        Ok(spec) => spec,
        Err(error) => {
            let _ = writeln!(stderr, "hearth office: invalid spec: {error}");
            return 1;
        }
    };
    match officefmt::write(Path::new(&path), &spec) {
        Ok(summary) => {
            if json {
                print_json(stdout, stderr, &summary)
            } else {
                let _ = writeln!(
                    stdout,
                    "wrote {} ({} bytes, {})",
                    summary.path, summary.bytes, summary.format
                );
                0
            }
        }
        Err(error) => report_error(stderr, &error),
    }
}

fn read_spec(spec: &str) -> Result<String, OfficeError> {
    if spec == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|err| OfficeError::new(officefmt::CODE_OFFICE_IO, format!("stdin: {err}")))?;
        Ok(text)
    } else {
        fs::read_to_string(spec).map_err(|err| {
            OfficeError::new(officefmt::CODE_OFFICE_IO, format!("read {spec}: {err}"))
        })
    }
}

fn print_json(stdout: &mut dyn Write, stderr: &mut dyn Write, summary: &OfficeSummary) -> i32 {
    match serde_json::to_value(summary) {
        Ok(value) => crate::write_json(stdout, stderr, "office", &value),
        Err(error) => {
            let _ = writeln!(stderr, "hearth office: encode report: {error}");
            1
        }
    }
}

fn print_human(stdout: &mut dyn Write, summary: &OfficeSummary) {
    let _ = writeln!(
        stdout,
        "{}: {} bytes, {}",
        summary.path, summary.bytes, summary.format
    );
    if !summary.paragraphs.is_empty() {
        let _ = writeln!(stdout, "paragraphs: {}", summary.paragraphs.len());
        for paragraph in &summary.paragraphs {
            let _ = writeln!(stdout, "  {paragraph}");
        }
    }
    if !summary.tables.is_empty() {
        let _ = writeln!(stdout, "tables: {}", summary.tables.len());
        for table in &summary.tables {
            let _ = writeln!(stdout, "  rows: {}", table.len());
        }
    }
    for sheet in &summary.sheets {
        let _ = writeln!(stdout, "sheet {}: {} rows", sheet.name, sheet.rows.len());
        for row in &sheet.rows {
            let _ = writeln!(stdout, "  {}", row.join("\t"));
        }
    }
    for slide in &summary.slides {
        let _ = writeln!(stdout, "slide {}: {}", slide.index, slide.text.join(" | "));
    }
}

fn usage_error(stderr: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(stderr, "hearth office: {message}\n");
    let _ = stderr.write_all(USAGE.as_bytes());
    2
}

fn report_error(stderr: &mut dyn Write, error: &OfficeError) -> i32 {
    let _ = writeln!(stderr, "hearth office: {}: {error}", error.code());
    1
}
