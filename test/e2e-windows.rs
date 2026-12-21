// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]

use std::env;
use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

mod json {
    #[derive(Clone, Debug, PartialEq)]
    pub enum Json {
        Null,
        Bool(bool),
        Number(String),
        String(String),
        Array(Vec<Json>),
        Object(Vec<(String, Json)>),
    }

    pub fn parse(input: &str) -> Result<Json, String> {
        let mut parser = Parser {
            input,
            position: 0,
        };
        parser.skip_whitespace();
        let value = parser.parse_value()?;
        parser.skip_whitespace();
        if parser.position != input.len() {
            return Err(format!(
                "unexpected trailing data at byte {}",
                parser.position
            ));
        }
        Ok(value)
    }

    struct Parser<'a> {
        input: &'a str,
        position: usize,
    }

    impl Parser<'_> {
        fn skip_whitespace(&mut self) {
            let bytes = self.input.as_bytes();
            while self.position < bytes.len()
                && matches!(bytes[self.position], b' ' | b'\t' | b'\n' | b'\r')
            {
                self.position += 1;
            }
        }

        fn peek(&self) -> Option<u8> {
            self.input.as_bytes().get(self.position).copied()
        }

        fn expect(&mut self, expected: u8) -> Result<(), String> {
            if self.peek() == Some(expected) {
                self.position += 1;
                Ok(())
            } else {
                Err(format!(
                    "expected '{}' at byte {}",
                    expected as char, self.position
                ))
            }
        }

        fn parse_value(&mut self) -> Result<Json, String> {
            match self.peek() {
                Some(b'n') => {
                    self.expect_literal("null")?;
                    Ok(Json::Null)
                }
                Some(b't') => {
                    self.expect_literal("true")?;
                    Ok(Json::Bool(true))
                }
                Some(b'f') => {
                    self.expect_literal("false")?;
                    Ok(Json::Bool(false))
                }
                Some(b'"') => Ok(Json::String(self.parse_string()?)),
                Some(b'[') => self.parse_array(),
                Some(b'{') => self.parse_object(),
                Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
                Some(byte) => Err(format!(
                    "unexpected character '{}' at byte {}",
                    byte as char, self.position
                )),
                None => Err("unexpected end of input".to_string()),
            }
        }

        fn expect_literal(&mut self, literal: &str) -> Result<(), String> {
            if self.input[self.position..].starts_with(literal) {
                self.position += literal.len();
                Ok(())
            } else {
                Err(format!("invalid literal at byte {}", self.position))
            }
        }

        fn parse_number(&mut self) -> Result<Json, String> {
            let start = self.position;
            let bytes = self.input.as_bytes();
            if self.peek() == Some(b'-') {
                self.position += 1;
            }
            match self.peek() {
                Some(b'0') => self.position += 1,
                Some(b'1'..=b'9') => {
                    self.position += 1;
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.position += 1;
                    }
                }
                _ => return Err(format!("invalid number at byte {}", start)),
            }
            if self.peek() == Some(b'.') {
                self.position += 1;
                if !matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(format!("invalid fraction at byte {}", self.position));
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            if matches!(self.peek(), Some(b'e') | Some(b'E')) {
                self.position += 1;
                if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                    self.position += 1;
                }
                if !matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(format!("invalid exponent at byte {}", self.position));
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            if self.position > bytes.len() {
                return Err(format!("invalid number at byte {}", start));
            }
            Ok(Json::Number(self.input[start..self.position].to_string()))
        }

        fn parse_string(&mut self) -> Result<String, String> {
            self.expect(b'"')?;
            let mut output = String::new();
            loop {
                let Some(character) = self.input[self.position..].chars().next() else {
                    return Err("unterminated string".to_string());
                };
                match character {
                    '"' => {
                        self.position += 1;
                        return Ok(output);
                    }
                    '\\' => {
                        self.position += 1;
                        let Some(escape) = self.peek() else {
                            return Err("unterminated escape".to_string());
                        };
                        self.position += 1;
                        match escape {
                            b'"' => output.push('"'),
                            b'\\' => output.push('\\'),
                            b'/' => output.push('/'),
                            b'b' => output.push('\u{0008}'),
                            b'f' => output.push('\u{000C}'),
                            b'n' => output.push('\n'),
                            b'r' => output.push('\r'),
                            b't' => output.push('\t'),
                            b'u' => {
                                let code = self.parse_hex4()?;
                                if (0xD800..=0xDBFF).contains(&code) {
                                    let saved = self.position;
                                    if self.input[self.position..].starts_with("\\u") {
                                        self.position += 2;
                                        let low = self.parse_hex4()?;
                                        if (0xDC00..=0xDFFF).contains(&low) {
                                            let scalar = 0x10000
                                                + (((code - 0xD800) as u32) << 10)
                                                + ((low - 0xDC00) as u32);
                                            output.push(char::from_u32(scalar).unwrap_or('\u{FFFD}'));
                                        } else {
                                            self.position = saved;
                                            output.push('\u{FFFD}');
                                        }
                                    } else {
                                        output.push('\u{FFFD}');
                                    }
                                } else if (0xDC00..=0xDFFF).contains(&code) {
                                    output.push('\u{FFFD}');
                                } else {
                                    output.push(char::from_u32(code as u32).unwrap_or('\u{FFFD}'));
                                }
                            }
                            _ => {
                                return Err(format!(
                                    "invalid escape at byte {}",
                                    self.position - 1
                                ));
                            }
                        }
                    }
                    character if (character as u32) < 0x20 => {
                        return Err(format!("control character at byte {}", self.position));
                    }
                    character => {
                        output.push(character);
                        self.position += character.len_utf8();
                    }
                }
            }
        }

        fn parse_hex4(&mut self) -> Result<u16, String> {
            let mut value: u16 = 0;
            for _ in 0..4 {
                let Some(byte) = self.peek() else {
                    return Err("incomplete unicode escape".to_string());
                };
                let digit = match byte {
                    b'0'..=b'9' => (byte - b'0') as u16,
                    b'a'..=b'f' => (byte - b'a' + 10) as u16,
                    b'A'..=b'F' => (byte - b'A' + 10) as u16,
                    _ => return Err(format!("invalid unicode escape at byte {}", self.position)),
                };
                value = (value << 4) | digit;
                self.position += 1;
            }
            Ok(value)
        }

        fn parse_array(&mut self) -> Result<Json, String> {
            self.expect(b'[')?;
            let mut items = Vec::new();
            self.skip_whitespace();
            if self.peek() == Some(b']') {
                self.position += 1;
                return Ok(Json::Array(items));
            }
            loop {
                self.skip_whitespace();
                items.push(self.parse_value()?);
                self.skip_whitespace();
                match self.peek() {
                    Some(b',') => {
                        self.position += 1;
                    }
                    Some(b']') => {
                        self.position += 1;
                        return Ok(Json::Array(items));
                    }
                    _ => return Err(format!("expected ',' or ']' at byte {}", self.position)),
                }
            }
        }

        fn parse_object(&mut self) -> Result<Json, String> {
            self.expect(b'{')?;
            let mut entries: Vec<(String, Json)> = Vec::new();
            self.skip_whitespace();
            if self.peek() == Some(b'}') {
                self.position += 1;
                return Ok(Json::Object(entries));
            }
            loop {
                self.skip_whitespace();
                let key = self.parse_string()?;
                self.skip_whitespace();
                self.expect(b':')?;
                self.skip_whitespace();
                let value = self.parse_value()?;
                if let Some((_, existing)) = entries.iter_mut().find(|(name, _)| name == &key) {
                    *existing = value;
                } else {
                    entries.push((key, value));
                }
                self.skip_whitespace();
                match self.peek() {
                    Some(b',') => {
                        self.position += 1;
                    }
                    Some(b'}') => {
                        self.position += 1;
                        return Ok(Json::Object(entries));
                    }
                    _ => return Err(format!("expected ',' or '}}' at byte {}", self.position)),
                }
            }
        }
    }

    impl Json {
        pub fn get(&self, key: &str) -> Option<&Json> {
            match self {
                Json::Object(entries) => entries
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value),
                _ => None,
            }
        }

        pub fn as_str(&self) -> Option<&str> {
            match self {
                Json::String(value) => Some(value),
                _ => None,
            }
        }

        pub fn as_bool(&self) -> Option<bool> {
            match self {
                Json::Bool(value) => Some(*value),
                _ => None,
            }
        }

        pub fn as_array(&self) -> Option<&Vec<Json>> {
            match self {
                Json::Array(values) => Some(values),
                _ => None,
            }
        }

        pub fn stringify_pretty(&self) -> String {
            let mut output = String::new();
            self.write(&mut output, Some((0, 2)));
            output
        }

        pub fn stringify_compact(&self) -> String {
            let mut output = String::new();
            self.write(&mut output, None);
            output
        }

        fn write(&self, output: &mut String, indent: Option<(usize, usize)>) {
            match self {
                Json::Null => output.push_str("null"),
                Json::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
                Json::Number(value) => output.push_str(value),
                Json::String(value) => write_json_string(output, value),
                Json::Array(items) => {
                    if items.is_empty() {
                        output.push_str("[]");
                        return;
                    }
                    output.push('[');
                    for (index, item) in items.iter().enumerate() {
                        if index > 0 {
                            output.push(',');
                        }
                        if let Some((depth, step)) = indent {
                            output.push('\n');
                            push_indent(output, depth + 1, step);
                            item.write(output, Some((depth + 1, step)));
                        } else {
                            item.write(output, None);
                        }
                    }
                    if let Some((depth, step)) = indent {
                        output.push('\n');
                        push_indent(output, depth, step);
                    }
                    output.push(']');
                }
                Json::Object(entries) => {
                    if entries.is_empty() {
                        output.push_str("{}");
                        return;
                    }
                    output.push('{');
                    for (index, (key, value)) in entries.iter().enumerate() {
                        if index > 0 {
                            output.push(',');
                        }
                        if let Some((depth, step)) = indent {
                            output.push('\n');
                            push_indent(output, depth + 1, step);
                            write_json_string(output, key);
                            output.push_str(": ");
                            value.write(output, Some((depth + 1, step)));
                        } else {
                            write_json_string(output, key);
                            output.push(':');
                            value.write(output, None);
                        }
                    }
                    if let Some((depth, step)) = indent {
                        output.push('\n');
                        push_indent(output, depth, step);
                    }
                    output.push('}');
                }
            }
        }
    }

    fn push_indent(output: &mut String, depth: usize, step: usize) {
        for _ in 0..depth * step {
            output.push(' ');
        }
    }

    fn write_json_string(output: &mut String, value: &str) {
        output.push('"');
        for character in value.chars() {
            match character {
                '"' => output.push_str("\\\""),
                '\\' => output.push_str("\\\\"),
                '\u{0008}' => output.push_str("\\b"),
                '\u{000C}' => output.push_str("\\f"),
                '\n' => output.push_str("\\n"),
                '\r' => output.push_str("\\r"),
                '\t' => output.push_str("\\t"),
                character if (character as u32) < 0x20 => {
                    output.push_str(&format!("\\u{:04x}", character as u32));
                }
                character => output.push(character),
            }
        }
        output.push('"');
    }
}

enum E2eError {
    Fail(String),
    Raw(String),
}

impl E2eError {
    fn fail(message: impl Into<String>) -> Self {
        Self::Fail(message.into())
    }
}

impl From<String> for E2eError {
    fn from(value: String) -> Self {
        Self::Fail(value)
    }
}

impl From<std::io::Error> for E2eError {
    fn from(value: std::io::Error) -> Self {
        Self::fail(value.to_string())
    }
}

type EResult<T> = Result<T, E2eError>;

fn main() {
    if !cfg!(windows) {
        println!("e2e-windows.rs: skipped (not a Windows/MSYS host)");
        return;
    }
    match run() {
        Ok(()) => {}
        Err(E2eError::Fail(message)) => {
            eprintln!("WINDOWS E2E FAIL: {message}");
            std::process::exit(1);
        }
        Err(E2eError::Raw(message)) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}

fn run() -> EResult<()> {
    let root = locate_repo_root(2)?;
    let base = match env::var_os("RUNNER_TEMP") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => root
            .parent()
            .ok_or_else(|| {
                E2eError::fail(format!("repository root has no parent: {}", root.display()))
            })?
            .to_path_buf(),
    };
    let home_dir = base.join("dsh-win-e2e-home");
    let ws_dir = base.join("dsh-win-e2e-ws");
    let log = base.join("dsh-win-e2e-web.log");
    let jar = base.join("dsh-win-e2e-cookies.txt");
    let dump = base.join("dsh-win-e2e-dump.yml");
    let schema = base.join("dsh-win-e2e-schema.json");
    let schema_err = base.join("dsh-win-e2e-schema.err");
    let status_body = base.join("dsh-win-e2e-status.json");
    let index = base.join("dsh-win-e2e-index.html");
    let client_body = base.join("dsh-win-e2e-client.js");
    let artifacts = vec![
        log.clone(),
        jar.clone(),
        dump.clone(),
        schema.clone(),
        schema_err.clone(),
        status_body.clone(),
        index.clone(),
        client_body.clone(),
    ];

    ensure_owned_dir(&base, &home_dir, "dsh-win-e2e-home")?;
    ensure_owned_dir(&base, &ws_dir, "dsh-win-e2e-ws")?;
    remove_dir_all_if_exists(&home_dir)?;
    remove_dir_all_if_exists(&ws_dir)?;
    for artifact in &artifacts {
        let _ = fs::remove_file(artifact);
    }
    fs::create_dir_all(&home_dir)?;
    fs::create_dir_all(&ws_dir)?;
    println!("DSH_HOME={}", home_dir.display());

    let mut cleanup = Cleanup::new(artifacts.clone());

    println!("--- create a web profile from the shipped template");
    let code = run_dsh_code(
        &[
            "--profile",
            "win",
            "--from-default-profile",
            "web",
            "--dump-config",
        ],
        &ws_dir,
        &home_dir,
        Stdio::null(),
        Stdio::inherit(),
    )?;
    if code != 0 {
        return Err(E2eError::fail(format!(
            "profile creation exited with status {code}"
        )));
    }
    let profile = home_dir.join("profiles").join("win");
    if !profile.is_dir() {
        return Err(E2eError::fail(format!(
            "profile was not created at {}",
            profile.display()
        )));
    }

    println!("--- install the plugin into the profile (copy + bundle list)");
    let plugin_dest = profile.join("node_modules").join("dsh-gitbash-win");
    fs::create_dir_all(&plugin_dest)?;
    copy_dir_recursive(
        &root.join("lib"),
        &plugin_dest.join("lib"),
    )?;
    copy_dir_recursive(
        &root.join("locale"),
        &plugin_dest.join("locale"),
    )?;
    for file in ["package.json", "cordis.patch.yml", "README.md", "LICENSE"] {
        fs::copy(root.join(file), plugin_dest.join(file))?;
    }
    let root_slash = root_utf8(&root).replace('\\', "/");
    edit_profile_package(
        &profile.join("package.json"),
        &format!("file:{root_slash}"),
    )?;

    println!("--- compose the profile (--dump-config)");
    let dump_file = File::create(&dump)?;
    let code = run_dsh_code(
        &["--profile", "win", "--dump-config"],
        &ws_dir,
        &home_dir,
        Stdio::from(dump_file),
        Stdio::inherit(),
    )?;
    if code != 0 {
        return Err(E2eError::fail(format!(
            "profile composition exited with status {code}"
        )));
    }
    let dump_text = fs::read_to_string(&dump)?;
    if !dump_text.contains("- id: gitbash-win") {
        return Err(E2eError::fail(
            "gitbash-win row missing from composition",
        ));
    }
    if !dump_text.contains("name: dsh-gitbash-win") {
        return Err(E2eError::fail("gitbash-win row name mismatch"));
    }
    if !dump_text.contains("@deepseek-ai/dsh-pwsh-sandbox") {
        return Err(E2eError::fail(
            "official pwsh executor row disappeared",
        ));
    }
    if !dump_text.contains("@deepseek-ai/dsh-tool-pwsh") {
        return Err(E2eError::fail("official pwsh tool row disappeared"));
    }

    println!("--- dump the configuration schema (--dump-config-schema; preset carrier warning tolerated)");
    let schema_out = File::create(&schema)?;
    let schema_err_file = File::create(&schema_err)?;
    let schema_code = run_dsh_code(
        &["--profile", "win", "--dump-config-schema"],
        &ws_dir,
        &home_dir,
        Stdio::from(schema_out),
        Stdio::from(schema_err_file),
    )?;
    let schema_err_text = fs::read_to_string(&schema_err).unwrap_or_default();
    if schema_err_text.to_lowercase().contains("gitbash") {
        eprint!("{schema_err_text}");
        return Err(E2eError::fail(
            "schema dump reported an error for dsh-gitbash-win",
        ));
    }
    validate_schema(&schema, schema_code)?;

    println!("--- boot the Web host on a free localhost port");
    let mut port = String::new();
    let mut started = false;
    for attempt in 1..=5 {
        let probe = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|error| E2eError::fail(format!("could not pick a free port: {error}")))?;
        let address = probe
            .local_addr()
            .map_err(|error| E2eError::fail(format!("could not read probe port: {error}")))?;
        port = address.port().to_string();
        drop(probe);
        let log_out = File::create(&log)?;
        let log_err = log_out.try_clone()?;
        let child = dsh_command()
            .args(["--profile", "win", "--no-open", "--port", port.as_str()])
            .current_dir(&ws_dir)
            .env("DSH_HOME", &home_dir)
            .stdout(Stdio::from(log_out))
            .stderr(Stdio::from(log_err))
            .spawn()
            .map_err(|error| E2eError::fail(format!("failed to start dsh: {error}")))?;
        cleanup.child = Some(child);
        sleep(Duration::from_millis(300));
        if server_alive(&mut cleanup) {
            started = true;
            break;
        }
        let log_text = read_text(&log);
        let lower = log_text.to_lowercase();
        if lower.contains("eaddrinuse") || lower.contains("already in use") {
            println!("--- port {port} was taken, retrying ({attempt}/5)");
            continue;
        }
        started = true;
        break;
    }
    if !started {
        eprint!("{}", redact_token(&read_text(&log)));
        return Err(E2eError::fail(
            "could not start the Web host after 5 port attempts",
        ));
    }

    let mut token_url = String::new();
    for _ in 0..180 {
        let log_text = read_text(&log);
        if let Some(found) = extract_url(&log_text) {
            token_url = found;
            break;
        }
        if !server_alive(&mut cleanup) {
            eprint!("{}", redact_token(&log_text));
            return Err(E2eError::fail("Web host exited before printing its URL"));
        }
        sleep(Duration::from_millis(500));
    }
    if token_url.is_empty() {
        eprint!("{}", redact_token(&read_text(&log)));
        return Err(E2eError::fail("Web host did not print a URL"));
    }
    let base_url = format!("http://127.0.0.1:{port}");
    println!("Web host: {}", redact_token(&token_url));

    println!("--- authenticate (URL token -> session cookie)");
    let mut auth = Command::new("curl");
    auth.args(["-fsS", "-c"])
        .arg(&jar)
        .arg("-o")
        .arg(null_device())
        .arg(&token_url);
    let (success, _, stderr) = capture_lossy(&mut auth);
    if !success {
        eprint!("{stderr}");
        return Err(E2eError::fail(
            "token URL did not establish a session cookie",
        ));
    }

    println!("--- GET /dsh-gitbash-win/status");
    let status_url = format!("{base_url}/dsh-gitbash-win/status");
    let mut status_request = Command::new("curl");
    status_request
        .args(["-sS", "-b"])
        .arg(&jar)
        .arg("-o")
        .arg(&status_body)
        .args(["-w", "%{http_code}"])
        .arg(&status_url);
    let (_, stdout, stderr) = capture_lossy(&mut status_request);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    let status_code = stdout.trim().to_string();
    if status_code != "200" {
        eprint!("{}", read_text(&status_body));
        return Err(E2eError::fail(format!(
            "status route returned HTTP {status_code}"
        )));
    }
    let status_text = fs::read_to_string(&status_body)?;
    let status_json = json::parse(&status_text)
        .map_err(|error| E2eError::Raw(format!("Error: invalid status JSON: {error}")))?;
    validate_status(&status_json)
        .map_err(|message| E2eError::Raw(format!("Error: {message}")))?;
    println!("{}", status_json.stringify_pretty());

    println!("--- the client module is composed into the boot graph and served");
    let index_url = format!("{base_url}/");
    let mut index_request = Command::new("curl");
    index_request
        .args(["-fsS", "-b"])
        .arg(&jar)
        .arg(&index_url)
        .arg("-o")
        .arg(&index);
    let (success, _, stderr) = capture_lossy(&mut index_request);
    if !success {
        eprint!("{stderr}");
        return Err(E2eError::fail("could not read the index page"));
    }
    let index_html = fs::read_to_string(&index)?;
    let client_url = match extract_client_url(&index_html) {
        Some(url) => url,
        None => {
            eprintln!("dsh-gitbash-win missing from the __DSH_BOOT__ client graph");
            return Err(E2eError::fail(
                "client module is not in the boot graph (dsh.client declaration rejected?)",
            ));
        }
    };
    println!("client bundle: {client_url}");
    let client_endpoint = format!("{base_url}/{client_url}");
    let mut client_request = Command::new("curl");
    client_request
        .args(["-sS", "-b"])
        .arg(&jar)
        .arg("-o")
        .arg(&client_body)
        .args(["-w", "%{http_code}"])
        .arg(&client_endpoint);
    let (_, stdout, stderr) = capture_lossy(&mut client_request);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    let client_code = stdout.trim().to_string();
    if client_code != "200" {
        return Err(E2eError::fail(format!(
            "client bundle returned HTTP {client_code}"
        )));
    }
    let client_script = read_text(&client_body);
    if !client_script.contains("__ModuleLoader__") {
        return Err(E2eError::fail(
            "served client bundle is not a ModuleLoader classic script",
        ));
    }
    if !client_script.contains("dsh-gitbash-win") {
        return Err(E2eError::fail(
            "served client bundle lost its module id",
        ));
    }

    if env::var("BROWSER_CARD").ok().as_deref() == Some("1") {
        println!("--- settings card in a real browser (Edge)");
        let status = Command::new("node")
            .arg("test/browser-card.mjs")
            .arg("--url")
            .arg(&token_url)
            .arg("--patch-file")
            .arg(profile.join("cordis.patch.yml"))
            .args(["--platform", "win32", "--timeout-ms", "131000"])
            .args(["--channel", "msedge"])
            .current_dir(&root)
            .env("DSH_HOME", &home_dir)
            .status()
            .map_err(|error| E2eError::fail(format!("failed to start browser test: {error}")))?;
        if !status.success() {
            return Err(E2eError::fail("settings card browser test failed"));
        }
    }

    println!("--- status route rejects unauthenticated callers");
    let mut unauth_request = Command::new("curl");
    unauth_request
        .args(["-sS", "-o", null_device(), "-w", "%{http_code}"])
        .arg(&status_url);
    let (_, stdout, stderr) = capture_lossy(&mut unauth_request);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    let unauth_code = stdout.trim();
    if unauth_code != "401" && unauth_code != "403" {
        return Err(E2eError::fail(format!(
            "status route answered {unauth_code} without a session (expected 401/403)"
        )));
    }

    println!("--- shut down");
    cleanup.cleanup();
    cleanup.active = false;
    remove_dir_all_if_exists(&home_dir)?;
    remove_dir_all_if_exists(&ws_dir)?;

    println!("WINDOWS E2E PASS");
    Ok(())
}

struct Cleanup {
    child: Option<Child>,
    artifacts: Vec<PathBuf>,
    active: bool,
}

impl Cleanup {
    fn new(artifacts: Vec<PathBuf>) -> Self {
        Self {
            child: None,
            artifacts,
            active: true,
        }
    }

    fn cleanup(&mut self) {
        if let Some(mut child) = self.child.take() {
            terminate_child(&mut child);
        }
        for artifact in &self.artifacts {
            let _ = fs::remove_file(artifact);
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.active {
            self.cleanup();
        }
    }
}

fn locate_repo_root(script_depth: usize) -> EResult<PathBuf> {
    let source = Path::new(file!());
    let cwd = env::current_dir()
        .map_err(|error| E2eError::fail(format!("failed to read current directory: {error}")))?;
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
                    E2eError::fail(format!(
                        "failed to resolve repository root {}: {error}",
                        candidate.display()
                    ))
                });
        }
    }
    Err(E2eError::fail(format!(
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

fn ensure_owned_dir(parent: &Path, path: &Path, expected_name: &str) -> EResult<()> {
    let expected = parent.join(expected_name);
    if path != expected || path.parent() != Some(parent) || !path.starts_with(parent) {
        return Err(E2eError::fail(format!(
            "refusing unexpected directory: {}",
            path.display()
        )));
    }
    Ok(())
}

fn remove_dir_all_if_exists(path: &Path) -> EResult<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(E2eError::fail(format!(
            "failed to remove {}: {error}",
            path.display()
        ))),
    }
}

fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination)
        .map_err(|error| format!("failed to create {}: {error}", destination.display()))?;
    let entries = fs::read_dir(source)
        .map_err(|error| format!("failed to read {}: {error}", source.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("failed to read an entry in {}: {error}", source.display()))?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| format!("failed to inspect {}: {error}", from.display()))?;
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|error| {
                format!(
                    "failed to copy {} to {}: {error}",
                    from.display(),
                    to.display()
                )
            })?;
        }
    }
    Ok(())
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn root_utf8(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn redact_token(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut position = 0usize;
    while position < bytes.len() {
        if input[position..].starts_with("token=") {
            output.push_str("token=");
            position += 6;
            let start = position;
            while position < bytes.len()
                && (bytes[position].is_ascii_alphanumeric()
                    || bytes[position] == b'_'
                    || bytes[position] == b'-')
            {
                position += 1;
            }
            if position > start {
                output.push_str("<redacted>");
            }
        } else {
            let Some(character) = input[position..].chars().next() else {
                break;
            };
            output.push(character);
            position += character.len_utf8();
        }
    }
    output
}

fn extract_url(log: &str) -> Option<String> {
    let start = log.find("http://")?;
    let rest = &log[start..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

fn extract_client_url(html: &str) -> Option<String> {
    const NEEDLE: &str = "\"id\":\"dsh-gitbash-win\",\"url\":\"";
    let start = html.find(NEEDLE)? + NEEDLE.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn server_alive(cleanup: &mut Cleanup) -> bool {
    match cleanup.child.as_mut() {
        Some(child) => matches!(child.try_wait(), Ok(None)),
        None => false,
    }
}

fn terminate_child(child: &mut Child) {
    if matches!(child.try_wait(), Ok(None)) {
        if cfg!(windows) {
            let pid = child.id().to_string();
            let _ = Command::new("taskkill")
                .args(["/PID", pid.as_str(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
    } else {
        let _ = child.wait();
    }
}

fn capture_lossy(command: &mut Command) -> (bool, String, String) {
    match command.output() {
        Ok(output) => (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ),
        Err(error) => {
            eprintln!("failed to run command: {error}");
            (false, String::new(), String::new())
        }
    }
}

fn dsh_command() -> Command {
    if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.args(["/C", "dsh"]);
        command
    } else {
        Command::new("dsh")
    }
}

fn run_dsh_code(
    arguments: &[&str],
    working_directory: &Path,
    home: &Path,
    stdout: Stdio,
    stderr: Stdio,
) -> EResult<i32> {
    let status = dsh_command()
        .args(arguments)
        .current_dir(working_directory)
        .env("DSH_HOME", home)
        .stdout(stdout)
        .stderr(stderr)
        .status()
        .map_err(|error| E2eError::fail(format!("failed to run dsh: {error}")))?;
    Ok(status.code().unwrap_or(130))
}

fn null_device() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

fn node_platform() -> &'static str {
    match env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn js_display(value: Option<&json::Json>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(json::Json::String(text)) => text.clone(),
        Some(other) => other.stringify_compact(),
    }
}

fn is_git_bash_path(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.ends_with("git/bin/bash.exe") || lower.ends_with("git\\bin\\bash.exe")
}

fn validate_status(body: &json::Json) -> Result<(), String> {
    let mut problems = Vec::new();
    if body.get("plugin").and_then(json::Json::as_str) != Some("dsh-gitbash-win") {
        problems.push(format!("plugin={}", js_display(body.get("plugin"))));
    }
    if body.get("platform").and_then(json::Json::as_str) != Some(node_platform()) {
        problems.push(format!("platform={}", js_display(body.get("platform"))));
    }
    if body.get("supported").and_then(json::Json::as_bool) != Some(true) {
        let supported = js_display(body.get("supported"));
        problems.push(format!("supported={supported}"));
    }
    if body
        .get("bashPath")
        .and_then(|value| value.get("ok"))
        .and_then(json::Json::as_bool)
        != Some(true)
    {
        problems.push(format!(
            "bashPath.ok={}",
            js_display(body.get("bashPath").and_then(|value| value.get("ok")))
        ));
    }
    let resolved = body
        .get("bashPath")
        .and_then(|value| value.get("resolved"))
        .and_then(json::Json::as_str);
    if !matches!(resolved, Some(value) if is_git_bash_path(value)) {
        problems.push(format!(
            "bashPath.resolved={}",
            js_display(
                body.get("bashPath")
                    .and_then(|value| value.get("resolved"))
            )
        ));
    }
    let has_candidates = body
        .get("bashPath")
        .and_then(|value| value.get("candidates"))
        .and_then(json::Json::as_array)
        .map(|items| !items.is_empty())
        .unwrap_or(false);
    if !has_candidates {
        problems.push("no candidates".to_string());
    }
    let tool = body.get("tool");
    if tool
        .and_then(|value| value.get("name"))
        .and_then(json::Json::as_str)
        != Some("bash")
    {
        problems.push(format!("tool={}", js_display(tool)));
    }
    if body
        .get("sandbox")
        .and_then(|value| value.get("available"))
        .and_then(json::Json::as_bool)
        != Some(true)
    {
        problems.push(format!(
            "sandbox.available={}",
            js_display(
                body.get("sandbox")
                    .and_then(|value| value.get("available"))
            )
        ));
    }
    if body
        .get("sandbox")
        .and_then(|value| value.get("defaultMode"))
        .and_then(json::Json::as_str)
        != Some("workspace-write")
    {
        problems.push(format!(
            "sandbox.defaultMode={}",
            js_display(
                body.get("sandbox")
                    .and_then(|value| value.get("defaultMode"))
            )
        ));
    }
    if body
        .get("sandbox")
        .and_then(|value| value.get("fallback"))
        .and_then(json::Json::as_str)
        != Some("fail")
    {
        problems.push(format!(
            "sandbox.fallback={}",
            js_display(body.get("sandbox").and_then(|value| value.get("fallback")))
        ));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

fn validate_schema(path: &Path, code: i32) -> EResult<()> {
    let text = fs::read_to_string(path).map_err(|error| {
        E2eError::Raw(format!(
            "Error: failed to read schema dump {}: {error}",
            path.display()
        ))
    })?;
    let parsed = json::parse(&text)
        .map_err(|error| E2eError::Raw(format!("Error: invalid schema JSON: {error}")))?;
    if code != 0 && code != 1 {
        return Err(E2eError::Raw(format!(
            "Error: unexpected --dump-config-schema exit code {code}"
        )));
    }
    let schema_text = parsed.stringify_compact();
    for needle in [
        "gitbash-win",
        "bashPath",
        "initScript",
        "sandboxFallback",
        "timeoutMs",
        "maxOutputBytes",
    ] {
        if !schema_text.contains(needle) {
            return Err(E2eError::Raw(format!(
                "Error: schema is missing {needle}"
            )));
        }
    }
    Ok(())
}

fn ensure_object_field<'a>(
    entries: &'a mut Vec<(String, json::Json)>,
    key: &str,
) -> Result<&'a mut Vec<(String, json::Json)>, String> {
    if let Some(index) = entries.iter().position(|(existing, _)| existing == key) {
        if matches!(entries[index].1, json::Json::Null) {
            entries[index].1 = json::Json::Object(Vec::new());
        }
        return match &mut entries[index].1 {
            json::Json::Object(map) => Ok(map),
            _ => Err(format!("{key} is not an object")),
        };
    }
    entries.push((key.to_string(), json::Json::Object(Vec::new())));
    match &mut entries
        .last_mut()
        .ok_or_else(|| format!("{key} was not inserted"))?
        .1
    {
        json::Json::Object(map) => Ok(map),
        _ => Err(format!("{key} is not an object")),
    }
}

fn object_set(entries: &mut Vec<(String, json::Json)>, key: &str, value: json::Json) {
    if let Some((_, slot)) = entries.iter_mut().find(|(existing, _)| existing == key) {
        *slot = value;
    } else {
        entries.push((key.to_string(), value));
    }
}

fn edit_profile_package(path: &Path, dependency_spec: &str) -> Result<(), String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut document = json::parse(&text)?;
    {
        let root = match &mut document {
            json::Json::Object(entries) => entries,
            _ => return Err(format!("expected a JSON object in {}", path.display())),
        };
        let dependencies = ensure_object_field(root, "dependencies")?;
        object_set(
            dependencies,
            "dsh-gitbash-win",
            json::Json::String(dependency_spec.to_string()),
        );
        let dsh = ensure_object_field(root, "dsh")?;
        let profile = ensure_object_field(dsh, "profile")?;
        let bundles_slot =
            if let Some(index) = profile.iter().position(|(key, _)| key == "bundles") {
                if matches!(profile[index].1, json::Json::Null) {
                    profile[index].1 = json::Json::Array(Vec::new());
                }
                &mut profile[index].1
            } else {
                profile.push(("bundles".to_string(), json::Json::Array(Vec::new())));
                &mut profile
                    .last_mut()
                    .ok_or_else(|| "profile object lost its bundles field".to_string())?
                    .1
            };
        let bundles = match bundles_slot {
            json::Json::Array(items) => items,
            _ => {
                return Err(format!(
                    "dsh.profile.bundles is not an array in {}",
                    path.display()
                ));
            }
        };
        bundles.push(json::Json::String("dsh-gitbash-win".to_string()));
    }
    let mut output = document.stringify_pretty();
    output.push('\n');
    fs::write(path, output).map_err(|error| format!("failed to write {}: {error}", path.display()))
}
