// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const HELP: &str = "\nRuns the local verification loop for this repository.\n\n  rustc -> node --check -> unit tests -> host E2E -> dist/matrix checks -> secret scan\n\nThe GitHub workflows remain the authority (linux-tests / windows-smoke /\ndist-integrity / gitleaks); this script reproduces the locally runnable\nverification loop so a change can be checked before pushing.\n\nUsage:\n  rustc --edition 2021 -D warnings scripts/check.rs -o /tmp/check-rs\n  /tmp/check-rs              # full loop\n  /tmp/check-rs --fast       # skip the E2E (unit tests only)\n  /tmp/check-rs --skip-dist  # skip npm pack / SHA256SUMS verification\n  SKIP_E2E=1 /tmp/check-rs   # same as --fast\n  SKIP_DIST=1 /tmp/check-rs  # same as --skip-dist\n";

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
    let mut skip_dist = false;
    for argument in env::args().skip(1) {
        match argument.as_str() {
            "--fast" => fast = true,
            "--skip-dist" => skip_dist = true,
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
    if env::var("SKIP_DIST").ok().as_deref() == Some("1") {
        skip_dist = true;
    }

    let temp_dir = TempDirGuard::create()?;
    println!("==> rustc --edition 2021 -D warnings (Rust scripts)");
    let mut rust_scripts = collect_files("scripts", |name| has_extension(name, "rs"))?;
    rust_scripts.extend(collect_files("test", |name| has_extension(name, "rs"))?);
    rust_scripts.sort();
    let mut e2e_binary: Option<PathBuf> = None;
    let e2e_script = if cfg!(windows) {
        Path::new("test/e2e-windows.rs")
    } else {
        Path::new("test/e2e.rs")
    };
    for script in &rust_scripts {
        let output_name = format!(
            "{}{}",
            script.replace(['/', '\\', '.'], "_"),
            env::consts::EXE_SUFFIX
        );
        let output_path = temp_dir.path().join(output_name);
        let output_str = output_path.to_string_lossy().into_owned();
        run_command(
            "rustc",
            [
                "--edition".to_string(),
                "2021".to_string(),
                "-D".to_string(),
                "warnings".to_string(),
                script.clone(),
                "-o".to_string(),
                output_str,
            ],
        )?;
        if Path::new(script) == e2e_script {
            e2e_binary = Some(output_path);
        }
    }

    println!("==> node --check (module syntax)");
    let mut modules = collect_files("lib", |name| has_extension(name, "js"))?;
    modules.extend(collect_files("scripts", |name| has_extension(name, "mjs"))?);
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
        println!("==> skipping the host E2E (--fast / SKIP_E2E=1)");
    } else {
        let label = if cfg!(windows) {
            "test/e2e-windows.rs (Windows host E2E)"
        } else {
            "test/e2e.rs (Linux Web host E2E)"
        };
        let binary = e2e_binary.as_ref().ok_or_else(|| {
            Fatal::message(format!("{} was not found", e2e_script.display()))
        })?;
        println!("==> {label}");
        run_command(binary, std::iter::empty::<&str>())?;
    }

    println!("==> node scripts/dsh-matrix.mjs --check");
    run_command("node", ["scripts/dsh-matrix.mjs".to_string(), "--check".to_string()])?;

    if skip_dist {
        println!("==> skipping dist integrity (--skip-dist / SKIP_DIST=1)");
    } else {
        println!("==> npm pack + SHA256SUMS verification");
        run_dist_integrity(temp_dir.path())?;
    }

    if command_exists("betterleaks") {
        println!("==> betterleaks git (full history)");
        run_command(
            "betterleaks",
            ["git", "--no-banner", "--redact", "."].map(String::from),
        )?;
    } else if env::var("SKIP_BETTERLEAKS").ok().as_deref() == Some("1") {
        println!("warning: betterleaks not installed; skipping the secret scan because SKIP_BETTERLEAKS=1 (CI still scans on push).");
    } else {
        return Err(Fatal::message(
            "betterleaks is not installed; blocking (fail-closed). Install betterleaks or re-run with SKIP_BETTERLEAKS=1 to explicitly opt out.".to_string(),
        ));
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

fn run_dist_integrity(temp_dir: &Path) -> Result<()> {
    let dist_dir = temp_dir.join("dist");
    fs::create_dir_all(&dist_dir).map_err(|error| {
        Fatal::message(format!("failed to create {}: {error}", dist_dir.display()))
    })?;
    let dist_dir_str = dist_dir.to_string_lossy().into_owned();
    let npm_args = vec![
        "pack".to_string(),
        "--pack-destination".to_string(),
        dist_dir_str.clone(),
    ];
    if cfg!(windows) {
        let mut cmd_args = vec!["/C".to_string(), "npm".to_string()];
        cmd_args.extend(npm_args);
        run_command("cmd", cmd_args)?;
    } else {
        run_command("npm", npm_args)?;
    }

    let mut tgzs: Vec<PathBuf> = fs::read_dir(&dist_dir)
        .map_err(|error| Fatal::message(format!("failed to read {}: {error}", dist_dir.display())))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(OsStr::to_str) == Some("tgz"))
        .collect();
    tgzs.sort();
    if tgzs.len() != 1 {
        return Err(Fatal::message(format!(
            "expected exactly one packed tarball in {}, found {}",
            dist_dir.display(),
            tgzs.len()
        )));
    }
    let tarball = &tgzs[0];
    let tarball_name = tarball
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| Fatal::message("packed tarball name is not valid UTF-8".to_string()))?
        .to_string();
    let tarball_str = tarball.to_string_lossy().into_owned();

    let js = r#"
const fs = require('fs');
const crypto = require('crypto');
const tarball = process.argv[1];
const sumsPath = process.argv[2];
const expectedName = process.argv[3];
const sums = fs.readFileSync(sumsPath, 'utf8').trim().split(/\n/).filter(Boolean);
const line = sums.find(l => l.trim().endsWith(' ' + expectedName) || l.trim().endsWith('*' + expectedName));
if (!line) { console.error('SHA256SUMS has no entry for ' + expectedName); process.exit(2); }
const expected = line.trim().split(/\s+/)[0].toLowerCase();
const actual = crypto.createHash('sha256').update(fs.readFileSync(tarball)).digest('hex');
if (actual !== expected) {
  console.error('SHA256SUMS mismatch for ' + expectedName);
  console.error('expected: ' + expected);
  console.error('actual:   ' + actual);
  process.exit(1);
}
console.log('SHA256SUMS OK: ' + expectedName);
"#;
    run_command(
        "node",
        [
            "-e".to_string(),
            js.to_string(),
            tarball_str,
            "SHA256SUMS".to_string(),
            tarball_name,
        ],
    )?;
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

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create() -> Result<Self> {
        let base = env::temp_dir();
        let pid = std::process::id();
        for attempt in 0..100u32 {
            let candidate = base.join(format!("dsh-gitbash-win-check-{pid}-{attempt}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(Fatal::message(format!(
                        "failed to create temp dir {}: {error}",
                        candidate.display()
                    )));
                }
            }
        }
        Err(Fatal::message(
            "failed to allocate a unique temporary directory".to_string(),
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_command<P, I, S>(program: P, arguments: I) -> Result<()>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let program_ref = program.as_ref();
    let status = Command::new(program_ref)
        .args(arguments)
        .status()
        .map_err(|error| {
            Fatal::message(format!(
                "failed to start {}: {error}",
                Path::new(program_ref).display()
            ))
        })?;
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
