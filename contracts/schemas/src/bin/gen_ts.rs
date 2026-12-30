//! Deterministic TypeScript contract generator and drift verifier (`gen-ts`).

use hive_contracts::{first_diff_summary, render_ts};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

struct CliOptions {
    check: bool,
    out_path: PathBuf,
    show_help: bool,
}

fn default_output_path() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest.parent().and_then(Path::parent) {
        return root.join("product-design/app/src/lib/contracts/generated.ts");
    }
    PathBuf::from("product-design/app/src/lib/contracts/generated.ts")
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliOptions, String> {
    let mut check = false;
    let mut out_path = default_output_path();
    let mut show_help = false;
    let mut iter = args.into_iter().skip(1);

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--check" => check = true,
            "-h" | "--help" => show_help = true,
            "--out" => {
                let val = iter
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "--out requires a file path argument".to_string())?;
                out_path = PathBuf::from(val);
            }
            other if other.starts_with("--out=") => {
                let val = &other["--out=".len()..];
                if val.is_empty() {
                    return Err("--out= requires a non-empty file path".to_string());
                }
                out_path = PathBuf::from(val);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(CliOptions { check, out_path, show_help })
}

fn main() -> ExitCode {
    let opts = match parse_args(env::args()) {
        Ok(o) => o,
        Err(err) => {
            eprintln!("gen-ts error: {err}");
            eprintln!("Usage: gen-ts [--check] [--out <path>]");
            return ExitCode::from(2);
        }
    };

    if opts.show_help {
        println!("Usage: gen-ts [--check] [--out <path>]");
        println!("  --check        Verify existing generated.ts matches hive-contracts byte-for-byte");
        println!("  --out <path>   Override output path (default: product-design/app/src/lib/contracts/generated.ts)");
        return ExitCode::SUCCESS;
    }

    let generated = render_ts();

    if opts.check {
        let actual = match fs::read_to_string(&opts.out_path) {
            Ok(content) => content,
            Err(err) => {
                eprintln!("DRIFT: could not read {}: {err}", opts.out_path.display());
                eprintln!("Run `cargo run -p hive-contracts --bin gen-ts` to generate it.");
                return ExitCode::FAILURE;
            }
        };
        if let Some(diff) = first_diff_summary(&generated, &actual) {
            eprintln!("DRIFT: {} is out of sync with hive-contracts.", opts.out_path.display());
            eprintln!("{diff}");
            eprintln!("Run `cargo run -p hive-contracts --bin gen-ts` to regenerate.");
            return ExitCode::FAILURE;
        }
        println!("OK: {} matches hive-contracts ({} bytes).", opts.out_path.display(), generated.len());
        return ExitCode::SUCCESS;
    }

    if let Some(parent) = opts.out_path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("gen-ts error: failed to create {}: {err}", parent.display());
                return ExitCode::FAILURE;
            }
        }
    }
    if let Err(err) = fs::write(&opts.out_path, &generated) {
        eprintln!("gen-ts error: failed to write {}: {err}", opts.out_path.display());
        return ExitCode::FAILURE;
    }
    println!("Wrote {} ({} bytes).", opts.out_path.display(), generated.len());
    ExitCode::SUCCESS
}
