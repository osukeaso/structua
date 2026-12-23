use std::{env, fs, io::Read, path::Path, process::ExitCode};
use structua_inspector::{diagnostic_json, document::inspect_document};

const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("input must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("input exceeds diagnostic file limit".into());
    }
    Ok(bytes)
}

fn run() -> Result<ExitCode, String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        println!("structua-inspect {}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }
    if args.len() == 1 && args[0] == "--help" {
        println!("structua-inspect inspect FILE.pdf\nstructua-inspect inspect-json FILE.pdf\nRead-only local diagnostics. Full PDF/UA conformance is not determined.");
        return Ok(ExitCode::SUCCESS);
    }
    if args.len() != 2 {
        return Err("usage: structua-inspect inspect|inspect-json FILE.pdf".into());
    }
    let data = read_limited(Path::new(&args[1]))?;
    match args[0].to_str() {
        Some("inspect") => {
            let report = inspect_document(&data)?;
            print!("{}", report.as_tsv());
            Ok(if report.pages.iter().all(|p| p.syntax_issue.is_none() && p.paint_analysis_issue.is_none()) { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        Some("inspect-json") => {
            let report = diagnostic_json(&data)?;
            let findings = report["pagesWithFindings"].as_u64().unwrap_or(1);
            let unmeasured = report["pagesUnmeasured"].as_u64().unwrap_or(1);
            println!("{}", serde_json::to_string(&report).map_err(|e| e.to_string())?);
            Ok(if findings == 0 && unmeasured == 0 { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        _ => Err("usage: structua-inspect inspect|inspect-json FILE.pdf".into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => { eprintln!("{error}"); ExitCode::from(2) }
    }
}
