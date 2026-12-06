//! ac-worker: proceso nativo aislado de AgentCompanion (OCR, PDF y traducción offline).
//!
//! ```text
//! ac-worker --role ocr|mt [--resources <dir>] [--bin-dir <dir>] [--models-dir <dir>]
//!     Servidor JSONL por stdin/stdout (ver `server`). stdout lleva solo JSON.
//! ac-worker selftest [--resources <dir>] [--out <dir>]
//!     Prueba de humo de ORT + PP-OCRv6 Small, pdfium y CTranslate2; informe JSON; código != 0 si falla.
//! ac-worker convert <rutas...> -o <dir>
//!     (fase 4; en la fase 1 responde "not_implemented").
//! ac-worker --version
//! ```
//!
//! Recursos: ver [`resources`]. Por defecto, la carpeta del exe (layout instalado).

mod imaging;
mod mt;
mod ocr;
mod pdf;
mod protocol;
mod resources;
mod selftest;
mod server;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};

use crate::resources::Resources;
use crate::server::Role;

#[derive(Debug, Default, PartialEq)]
struct Cli {
    command: Command,
    resources: Option<PathBuf>,
    bin_dir: Option<PathBuf>,
    models_dir: Option<PathBuf>,
    out: Option<PathBuf>,
    inputs: Vec<PathBuf>,
}

#[derive(Debug, Default, PartialEq)]
enum Command {
    #[default]
    Help,
    Version,
    Serve(Role),
    Selftest,
    Convert,
}

fn parse_args(args: &[String]) -> Result<Cli> {
    let mut cli = Cli::default();
    let mut it = args.iter();
    let value = |it: &mut std::slice::Iter<String>, flag: &str| -> Result<PathBuf> {
        match it.next() {
            Some(v) => Ok(PathBuf::from(v)),
            None => bail!("falta el valor de {flag}"),
        }
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--role" => {
                let r = it.next().map(String::as_str).unwrap_or("");
                match Role::parse(r) {
                    Some(role) => cli.command = Command::Serve(role),
                    None => bail!("rol inválido '{r}' (ocr|mt)"),
                }
            }
            "--resources" => cli.resources = Some(value(&mut it, a)?),
            "--bin-dir" => cli.bin_dir = Some(value(&mut it, a)?),
            "--models-dir" => cli.models_dir = Some(value(&mut it, a)?),
            "-o" | "--out" => cli.out = Some(value(&mut it, a)?),
            "--version" | "-V" => cli.command = Command::Version,
            "--help" | "-h" | "help" => cli.command = Command::Help,
            "selftest" if cli.command == Command::Help => cli.command = Command::Selftest,
            "convert" if cli.command == Command::Help => cli.command = Command::Convert,
            s if s.starts_with('-') => bail!("opción desconocida: {s}"),
            s if cli.command == Command::Convert => cli.inputs.push(PathBuf::from(s)),
            s => bail!("argumento inesperado: {s}"),
        }
    }
    Ok(cli)
}

const USAGE: &str = "uso:\n  ac-worker --role ocr|mt [--resources <dir>] [--bin-dir <dir>] [--models-dir <dir>]\n  ac-worker selftest [--resources <dir>] [--out <dir>]\n  ac-worker convert <rutas...> -o <dir>\n  ac-worker --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ac-worker: {e:#}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let prefix = match &cli.command {
        Command::Serve(r) => format!("worker-{}", r.as_str()),
        Command::Selftest => "worker-selftest".into(),
        Command::Convert => "worker-convert".into(),
        _ => String::new(),
    };
    let _guard = if prefix.is_empty() {
        None
    } else {
        ac_core::paths::AppPaths::resolve()
            .and_then(|p| ac_core::logging::init(&p.logs_dir(), &prefix))
            .map_err(|e| eprintln!("ac-worker: logging deshabilitado: {e:#}"))
            .ok()
    };
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            tracing::error!("{e:#}");
            eprintln!("ac-worker: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let res = || {
        Resources::from_exe(
            cli.resources.as_deref(),
            cli.bin_dir.as_deref(),
            cli.models_dir.as_deref(),
        )
    };
    match cli.command {
        Command::Help => {
            eprintln!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Command::Version => {
            println!("ac-worker {} (mt-ct2: {})", ac_core::VERSION, mt::AVAILABLE);
            Ok(ExitCode::SUCCESS)
        }
        Command::Serve(role) => {
            server::run(role, res()?)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Selftest => {
            let ok = selftest::run(&res()?, cli.out.as_deref())?;
            Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Command::Convert => {
            // Fase 4. Se deja la firma del CLI para el gestor de workers y la regresión de corpus.
            let msg = serde_json::json!({
                "ok": false,
                "error": {"code": "not_implemented", "message": "convert llega en la fase 4"},
                "inputs": cli.inputs, "out": cli.out,
            });
            println!("{msg}");
            Ok(ExitCode::from(3))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Cli> {
        let v: Vec<String> = s.split_whitespace().map(String::from).collect();
        parse_args(&v)
    }

    #[test]
    fn parses_roles_and_resources() {
        let c = p("--role ocr --resources C:\\app").unwrap();
        assert_eq!(c.command, Command::Serve(Role::Ocr));
        assert_eq!(c.resources, Some(PathBuf::from("C:\\app")));
        assert_eq!(p("--role mt").unwrap().command, Command::Serve(Role::Mt));
        assert!(p("--role gpu").is_err());
        assert!(p("--role").is_err());
    }

    #[test]
    fn parses_selftest_and_convert() {
        let c = p("selftest --resources vendor --out tmp").unwrap();
        assert_eq!(c.command, Command::Selftest);
        assert_eq!(c.out, Some(PathBuf::from("tmp")));
        let c = p("convert a.pdf b.docx -o out").unwrap();
        assert_eq!(c.command, Command::Convert);
        assert_eq!(c.inputs, vec![PathBuf::from("a.pdf"), PathBuf::from("b.docx")]);
        assert_eq!(c.out, Some(PathBuf::from("out")));
    }

    #[test]
    fn rejects_unknown() {
        assert!(p("--frobnicate").is_err());
        assert!(p("selftest extra").is_err());
        assert_eq!(p("").unwrap().command, Command::Help);
    }
}
