// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const HELP: &str = "\nRuns the local verification loop for this repository.\n\n  syntax -> unit tests -> Linux Web E2E -> (optional) secret scan\n\nThe GitHub workflows remain the authority (linux-tests / windows-smoke /\ngitleaks); this script reproduces the Linux-runnable half locally so a change\ncan be checked before pushing.\n\nUsage:\n  check-rs              # full loop\n  check-rs --fast       # skip the E2E (unit tests only)\n  SKIP_E2E=1 check-rs   # same as --fast\n";

struct Fatal {
    code: i32,
    message: Option<String>,
}

impl Fatal {
    fn message(text: String) -> Self {
        Self {
            code: 1,
            message: Some(text),
        }
    }

    fn code(code: i32) -> Self {
        Self {
            code,
            message: None,
        }
    }
}

type Result<T> = std::result::Result<T, Fatal>;

fn main() {
    match run() {
        Ok(()) => {}
        Err(fatal) => {
            if let Some(message) = fatal.message {
                eprintln!("{message}");
            }
            std::process::exit(fatal.code);
        }
    }
}

fn run() -> Result<()> {
    let root = locate_repo_root(2)?;
    env::set_current_dir(&root)
        .map_err(|error| Fatal::message(format!("failed to enter {}: {error}", root.display())))?;

    let mut fast = false;
    for argument in env::args().skip(1) {
        match argument.as_str() {
            "--fast" => fast = true,
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(());
            }
            other => {
                eprintln!("error: unknown argument: {other}");
                return Err(Fatal::code(2));
            }
        }
    }
    if env::var("SKIP_E2E").ok().as_deref() == Some("1") {
        fast = true;
    }

    println!("==> bash -n (shell scripts)");
    let mut shell_scripts = collect_files("scripts", |name| has_extension(name, "sh"))?;
    shell_scripts.extend(collect_files("test", |name| has_extension(name, "sh"))?);
    shell_scripts.sort();
    for script in shell_scripts {
        run_command("bash", ["-n".into(), script])?;
    }

    println!("==> node --check (module syntax)");
    let mut modules = collect_files("lib", |name| has_extension(name, "js"))?;
    modules.extend(collect_files("test", |name| has_extension(name, "mjs"))?);
    modules.sort();
    for module in modules {
        run_command("node", ["--check".into(), module])?;
    }

    println!("==> node --test test/*.test.mjs");
    let tests = collect_files("test", |name| {
        name.to_string_lossy().ends_with(".test.mjs")
    })?;
    let mut test_args = vec!["--test".to_string()];
    test_args.extend(tests);
    run_command("node", test_args)?;

    if fast {
        println!("==> skipping the Linux Web E2E (--fast / SKIP_E2E=1)");
    } else {
        println!("==> bash test/e2e.sh (Linux Web host E2E)");
        run_command("bash", ["test/e2e.sh".to_string()])?;
    }

    if command_exists("betterleaks") {
        println!("==> betterleaks git (full history)");
        run_command(
            "betterleaks",
            ["git", "--no-banner", "--redact", "."].map(String::from),
        )?;
    } else {
        println!("betterleaks is not installed; skipping the primary secret scan (CI scans on push).");
    }

    if command_exists("gitleaks") {
        println!("==> gitleaks git (full history, auxiliary)");
        run_command(
            "gitleaks",
            ["git", "--no-banner", "--redact", "."].map(String::from),
        )?;
        println!("==> gitleaks dir (working tree, auxiliary)");
        run_command(
            "gitleaks",
            ["dir", "--no-banner", "--redact", "."].map(String::from),
        )?;
    }

    println!("All checks passed.");
    Ok(())
}

fn locate_repo_root(script_depth: usize) -> Result<PathBuf> {
    let source = Path::new(file!());
    let cwd = env::current_dir()
        .map_err(|error| Fatal::message(format!("failed to read current directory: {error}")))?;
    let mut candidates: Vec<PathBuf> = Vec::new();

    if source.is_absolute() {
        if let Some(root) = script_root(source, script_depth) {
            candidates.push(root);
        }
    } else {
        if let Some(pwd) = option_env!("PWD") {
            if let Some(root) = script_root(&PathBuf::from(pwd).join(source), script_depth) {
                candidates.push(root);
            }
        }
        if let Some(root) = script_root(&cwd.join(source), script_depth) {
            candidates.push(root);
        }
    }

    for ancestor in cwd.ancestors() {
        if is_repo_root(ancestor) {
            candidates.push(ancestor.to_path_buf());
            break;
        }
    }
    if let Ok(executable) = env::current_exe() {
        for ancestor in executable.ancestors().skip(1) {
            if is_repo_root(ancestor) {
                candidates.push(ancestor.to_path_buf());
                break;
            }
        }
    }

    for candidate in candidates {
        if is_repo_root(&candidate) {
            return fs::canonicalize(&candidate)
                .map(strip_verbatim_prefix)
                .map_err(|error| {
                    Fatal::message(format!(
                        "failed to resolve repository root {}: {error}",
                        candidate.display()
                    ))
                });
        }
    }
    Err(Fatal::message(format!(
        "could not locate the repository root from {}",
        cwd.display()
    )))
}

fn script_root(source: &Path, script_depth: usize) -> Option<PathBuf> {
    source.ancestors().nth(script_depth).map(Path::to_path_buf)
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn is_repo_root(candidate: &Path) -> bool {
    candidate.join("package.json").is_file()
        && candidate.join("cordis.patch.yml").is_file()
        && candidate.join("scripts").is_dir()
        && candidate.join("test").is_dir()
}

fn has_extension(name: &OsStr, extension: &str) -> bool {
    Path::new(name).extension().and_then(OsStr::to_str) == Some(extension)
}

fn collect_files(
    directory: &str,
    accept: impl Fn(&OsStr) -> bool,
) -> Result<Vec<String>> {
    let directory_path = Path::new(directory);
    let entries = fs::read_dir(directory_path).map_err(|error| {
        Fatal::message(format!(
            "failed to read {}: {error}",
            directory_path.display()
        ))
    })?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            Fatal::message(format!(
                "failed to read an entry in {}: {error}",
                directory_path.display()
            ))
        })?;
        let file_type = entry.file_type().map_err(|error| {
            Fatal::message(format!(
                "failed to inspect {}: {error}",
                entry.path().display()
            ))
        })?;
        if file_type.is_file() && accept(&entry.file_name()) {
            files.push(directory_path.join(entry.file_name()).to_string_lossy().into_owned());
        }
    }
    files.sort();
    Ok(files)
}

fn run_command<I, S>(program: &str, arguments: I) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let status = Command::new(program)
        .args(arguments)
        .status()
        .map_err(|error| Fatal::message(format!("failed to start {program}: {error}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(Fatal::code(status.code().unwrap_or(1)))
    }
}

fn command_exists(name: &str) -> bool {
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|directory| candidate_executable(&directory, name))
}

#[cfg(unix)]
fn candidate_executable(directory: &Path, name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = directory.join(name);
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata.permissions().mode() & 0o111 != 0,
        _ => false,
    }
}

#[cfg(windows)]
fn candidate_executable(directory: &Path, name: &str) -> bool {
    if directory.join(name).is_file() {
        return true;
    }
    let extensions = env::var_os("PATHEXT")
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_string());
    extensions
        .split(';')
        .filter(|extension| !extension.is_empty())
        .any(|extension| directory.join(format!("{name}{extension}")).is_file())
}
