//! Setting everything up with one command, for people who are not programmers:
//! `clivoice install`, or opening the program with a double-click.
//!
//! Use each agent's MCP and command configuration. Keep existing registrations.

use std::{
    env, fs,
    io::{ErrorKind, IsTerminal, Write, stdin},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::{log, models, talk, transcribe};

const CLAUDE_SKILL: &str = include_str!("../agents/claude-code/talk/SKILL.md");
/// One `listen` can take almost two minutes, and Codex gives up sooner.
const CODEX_TIMEOUT: &str = "tool_timeout_sec = 130";

/// Install into `folder`, or where it already is, or in the user's data folder.
pub fn install(folder: Option<&str>) -> Result<()> {
    let languages = ask_languages()?;
    let program = copy_program(folder)?;
    println!("CliVoice is in {}\n", program.parent().unwrap().display());

    let setup = Command::new(&program).arg("setup").status()?;
    ensure!(
        setup.success(),
        "The speech models could not be downloaded. Run this again to continue"
    );

    let mut agents = 0;
    if let Some(claude) = find_program("claude") {
        agents += 1;
        report("Claude Code", "/talk or /log", (|| {
            let status = connect(&claude, "-e", &program, &languages)?;
            let folder = settings_folder("CLAUDE_CONFIG_DIR", ".claude")?;
            add_skill(&folder, "skills/talk/SKILL.md", CLAUDE_SKILL)?;
            add_skill(&folder, "skills/log/SKILL.md", log::SKILL)?;
            Ok(status)
        })());
    }
    if let Some(codex) = find_program("codex") {
        agents += 1;
        report("Codex", "$talk or $log", (|| {
            let status = connect_codex(&codex, &program, &languages)?;
            let folder = home_dir()?.join(".agents/skills/talk");
            add_skill(&folder, "SKILL.md", talk::SKILL)?;
            add_command(
                &folder.join("agents/openai.yaml"),
                talk::CODEX_POLICY,
                "# Managed by CliVoice",
            )?;
            let folder = folder.with_file_name("log");
            add_skill(&folder, "SKILL.md", log::SKILL)?;
            add_command(
                &folder.join("agents/openai.yaml"),
                log::CODEX_POLICY,
                "# Managed by CliVoice",
            )?;
            Ok(status)
        })());
    }
    if find_program("gemini").is_some() {
        agents += 1;
        report("Gemini CLI", "/talk or /log", (|| {
            let folder = settings_folder("GEMINI_CLI_HOME", "")?.join(".gemini");
            register_json(
                &folder.join("settings.json"),
                &["mcpServers"],
                stdio_entry(&program, &languages),
            )
        })());
    }
    if find_program("qwen").is_some() {
        agents += 1;
        report("Qwen Code", "/talk or /log", (|| {
            let folder = settings_folder("QWEN_HOME", ".qwen")?;
            register_json(
                &folder.join("settings.json"),
                &["mcpServers"],
                stdio_entry(&program, &languages),
            )
        })());
    }
    if find_program("agy").is_some() {
        agents += 1;
        report("Antigravity CLI", "/talk or /log", (|| {
            let folder = home_dir()?.join(".gemini/config");
            let mut entry = stdio_entry(&program, &languages);
            entry["timeoutSeconds"] = json!(130);
            let status = register_json(&folder.join("mcp_config.json"), &["mcpServers"], entry)?;
            add_skill(&folder, "skills/talk/SKILL.md", talk::SKILL)?;
            add_skill(&folder, "skills/log/SKILL.md", log::SKILL)?;
            Ok(status)
        })());
    }
    if find_program("copilot").is_some() {
        agents += 1;
        report("GitHub Copilot CLI", "/talk or /log", (|| {
            let folder = settings_folder("COPILOT_HOME", ".copilot")?;
            let status = register_copilot(&folder, &program, &languages)?;
            add_skill(&folder, "skills/talk/SKILL.md", talk::SKILL)?;
            add_skill(&folder, "skills/log/SKILL.md", log::SKILL)?;
            Ok(status)
        })());
    }
    if let Some(opencode) = find_program("opencode").or_else(|| find_program("opencode-cli")) {
        agents += 1;
        report(
            "OpenCode",
            "/talk or /log",
            connect_opencode(&opencode, &program, &languages),
        );
    }
    if agents == 0 {
        println!("No supported CLI was found on PATH. Install one and run this again, or register CliVoice as an MCP server in your agent.");
    }
    println!(
        "If other people talk near you, you can teach CliVoice your voice with \"{}\" learn.",
        program.display()
    );
    Ok(())
}

fn report(what: &str, command: &str, result: Result<&str>) {
    match result {
        Ok(done) => println!("{what}: {done}. Open a new session and enter {command}."),
        Err(error) => println!("{what}: FAILED. {error:#}"),
    }
}

/// Languages keep out background noise, so ask, but any will do.
fn ask_languages() -> Result<String> {
    if !stdin().is_terminal() {
        return Ok(env::var("CLIVOICE_LANGUAGES").unwrap_or_default());
    }
    loop {
        println!(
            "Which languages do you speak? Type their codes, such as en or en,hi and press Enter.
Leave it empty for any language."
        );
        let mut answer = String::new();
        ensure!(stdin().read_line(&mut answer)? != 0, "Setup input was closed");
        let answer = answer.trim().replace(' ', "");
        match transcribe::check_languages(&answer) {
            Ok(()) => return Ok(answer),
            Err(error) => println!("{error}\n"),
        }
    }
}

fn copy_program(folder: Option<&str>) -> Result<PathBuf> {
    let current = env::current_exe()?;
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        // It has been installed before, and this is that copy.
        None if current.with_file_name("models").is_dir() => return Ok(current),
        None => models::home()?,
    };
    let models = folder.join("models");
    fs::create_dir_all(&models)
        .with_context(|| format!("Could not create {}", models.display()))?;
    let program = folder.join(format!("clivoice{}", env::consts::EXE_SUFFIX));
    if program != current {
        // A running program cannot be overwritten on Windows, but it can be
        // renamed, and removed the next time.
        let old = folder.join(format!("clivoice-previous{}", env::consts::EXE_SUFFIX));
        let _ = fs::remove_file(&old);
        if program.exists() {
            fs::rename(&program, &old).context("The old version could not be replaced")?;
        }
        fs::copy(&current, &program)
            .with_context(|| format!("Could not write {}", program.display()))?;
        let _ = fs::remove_file(&old);
    }
    Ok(program)
}

/// Find a command the way a terminal does.
fn find_program(name: &str) -> Option<PathBuf> {
    // On Windows, npm also installs a script without an extension, for other
    // shells, which cannot be started from here.
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd"]
    } else {
        &[""]
    };
    env::split_paths(&env::var_os("PATH")?)
        .flat_map(|folder| {
            endings
                .iter()
                .map(move |end| folder.join(format!("{name}{end}")))
        })
        .find(|path| path.is_file())
}

fn connect(agent: &Path, variable: &str, program: &Path, languages: &str) -> Result<&'static str> {
    let is_connected = Command::new(agent)
        .args(["mcp", "get", "clivoice"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success();
    if is_connected {
        return Ok("already connected");
    }
    let mut command = Command::new(agent);
    command.args(["mcp", "add"]);
    if variable == "-e" {
        // Claude Code would otherwise connect it in this folder only.
        command.args(["--scope", "user"]);
    }
    command.arg("clivoice");
    if !languages.is_empty() {
        command.args([variable, &format!("CLIVOICE_LANGUAGES={languages}")]);
    }
    let output = command
        .arg("--")
        .arg(program)
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok("connected")
}

fn connect_codex(codex: &Path, program: &Path, languages: &str) -> Result<&'static str> {
    let done = connect(codex, "--env", program, languages)?;
    let path = settings_folder("CODEX_HOME", ".codex")?.join("config.toml");
    let config =
        fs::read_to_string(&path).with_context(|| format!("Could not read {}", path.display()))?;
    if let Some(longer) = with_timeout(&config) {
        write_file(&path, &longer)?;
    }
    Ok(done)
}

/// `None` if there is nothing to change.
fn with_timeout(config: &str) -> Option<String> {
    let mut offset = 0;
    let mut lines = config.split_inclusive('\n');
    let header = lines.find(|line| {
        offset += line.len();
        matches!(
            line.split('#').next().unwrap_or_default().trim(),
            "[mcp_servers.clivoice]" | "[mcp_servers.\"clivoice\"]" | "[mcp_servers.'clivoice']"
        )
    })?;
    let missing = !lines
        .take_while(|line| !line.trim_start().starts_with('['))
        .any(|line| {
            line.split_once('=').is_some_and(|(key, _)| {
                matches!(
                    key.trim(),
                    "tool_timeout_sec" | "\"tool_timeout_sec\"" | "'tool_timeout_sec'"
                )
            })
        });
    let newline = if header.ends_with("\r\n") { "\r\n" } else { "\n" };
    let prefix = if header.ends_with('\n') { "" } else { newline };
    missing.then(|| {
        format!(
            "{}{prefix}{CODEX_TIMEOUT}{newline}{}",
            &config[..offset],
            &config[offset..]
        )
    })
}

fn add_skill(folder: &Path, path: &str, content: &str) -> Result<()> {
    add_command(&folder.join(path), content, "<!-- Managed by CliVoice -->")
}

fn add_command(path: &Path, content: &str, owner: &str) -> Result<()> {
    match read_file(path)? {
        Some(present) if present.lines().eq(content.lines()) => return Ok(()),
        Some(present) => ensure!(
            present.lines().any(|line| line.trim() == owner)
                || content == CLAUDE_SKILL && present.contains("mcp__clivoice__listen"),
            "There is already a different command at {}",
            path.display()
        ),
        None => {}
    }
    write_file(path, content)
}

fn stdio_entry(program: &Path, languages: &str) -> Value {
    let mut entry = json!({ "command": program, "args": [] });
    if !languages.is_empty() {
        entry["env"] = json!({ "CLIVOICE_LANGUAGES": languages });
    }
    entry
}

fn connect_opencode(opencode: &Path, program: &Path, languages: &str) -> Result<&'static str> {
    let folder = settings_folder("XDG_CONFIG_HOME", ".config")?.join("opencode");
    let output = Command::new(opencode)
        .arg("--version")
        .stdin(Stdio::null())
        .output()?;
    let version = String::from_utf8_lossy(&output.stdout);
    let major = version
        .trim()
        .split('.')
        .next()
        .and_then(|part| part.parse::<u32>().ok());
    ensure!(
        output.status.success() && matches!(major, Some(1 | 2)),
        "Could not identify a supported OpenCode version (1 or 2)"
    );
    let mut entry = json!({ "type": "local", "command": [program] });
    if !languages.is_empty() {
        entry["environment"] = json!({ "CLIVOICE_LANGUAGES": languages });
    }
    let keys: &[&str] = if major == Some(1) {
        entry["timeout"] = json!(130_000);
        &["mcp"]
    } else {
        entry["codemode"] = json!(false);
        &["mcp", "servers"]
    };
    let json = folder.join("opencode.json");
    let jsonc = folder.join("opencode.jsonc");
    let content = format!(
        "---\ndescription: {}\n---\n\nI want to start a CliVoice conversation now.\n\n{}\n",
        talk::DESCRIPTION,
        talk::instructions()
    );
    add_skill(&folder, "commands/talk.md", &content)?;
    let content = format!(
        "---\ndescription: {}\n---\n\nI want to configure the CliVoice development log.\n\nCommand arguments: $ARGUMENTS\n\n{}\n",
        log::DESCRIPTION,
        talk::skill_instructions(log::SKILL)
    );
    add_skill(&folder, "commands/log.md", &content)?;
    ensure!(
        !(json.is_file() && jsonc.is_file()),
        "Both OpenCode configuration files exist. Add CliVoice with OpenCode's MCP settings, then enter /talk"
    );
    let config = if jsonc.is_file() { jsonc } else { json };
    register_json(&config, keys, entry)
}

fn register_json(path: &Path, keys: &[&str], entry: Value) -> Result<&'static str> {
    let mut config = read_mcp_settings(path)?;
    if !insert_server(&mut config, keys, entry)? {
        return Ok("already connected");
    }
    write_file(path, &format!("{}\n", serde_json::to_string_pretty(&config)?))?;
    Ok("connected")
}

fn register_copilot(folder: &Path, program: &Path, languages: &str) -> Result<&'static str> {
    let path = folder.join("mcp-config.json");
    let mut config = read_mcp_settings(&path)?;
    let mut entry = stdio_entry(program, languages);
    entry["type"] = json!("local");
    entry["tools"] = json!(["listen", "speak", "voice_status", "voice_hook", "voice_log"]);
    entry["timeout"] = json!(130_000);
    if let Some(existing) = config.pointer_mut("/mcpServers/clivoice") {
        // Upgrade the allowlist installed by earlier builds. Other tool
        // selections and registrations may belong to the user.
        if existing["command"] == entry["command"]
            && existing["tools"] == json!(["listen", "speak", "voice_status", "voice_hook"])
        {
            existing["tools"] = entry["tools"].clone();
            write_file(&path, &format!("{}\n", serde_json::to_string_pretty(&config)?))?;
        }
        return Ok("already connected");
    }
    insert_server(&mut config, &["mcpServers"], entry)?;
    write_file(&path, &format!("{}\n", serde_json::to_string_pretty(&config)?))?;
    Ok("connected")
}

fn read_mcp_settings(path: &Path) -> Result<Value> {
    match read_file(path)? {
        Some(source) => serde_json::from_str(source.trim_start_matches('\u{feff}')).with_context(
            || format!(
                "Could not read {} as JSON. Add CliVoice with your agent's MCP settings",
                path.display()
            ),
        ),
        None => Ok(json!({})),
    }
}

fn insert_server(config: &mut Value, keys: &[&str], entry: Value) -> Result<bool> {
    let mut node = config;
    for &key in keys {
        node = node
            .as_object_mut()
            .context("Expected an object in MCP settings")?
            .entry(key)
            .or_insert_with(|| json!({}));
    }
    let servers = node
        .as_object_mut()
        .context("Expected an object for MCP servers")?;
    if servers.contains_key("clivoice") {
        return Ok(false);
    }
    servers.insert("clivoice".to_owned(), entry);
    Ok(true)
}

fn read_file(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Could not read {}", path.display())),
    }
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    let result = (|| -> std::io::Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension(format!("clivoice-{}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        let written = file.write_all(content.as_bytes());
        drop(file);
        let result = written.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    })();
    result.with_context(|| format!("Could not write {}", path.display()))
}

fn settings_folder(variable: &str, name: &str) -> Result<PathBuf> {
    if let Some(folder) = env::var_os(variable) {
        return Ok(PathBuf::from(folder));
    }
    Ok(home_dir()?.join(name))
}

fn home_dir() -> Result<PathBuf> {
    let dirs = directories::BaseDirs::new().context("This user account has no home folder")?;
    Ok(dirs.home_dir().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_waits_long_enough() {
        let config =
            "[a]\nb = 1\n\n[mcp_servers.clivoice]\ncommand = 'x'\n\n[c]\ntool_timeout_sec = 5\n";
        let longer = with_timeout(config).unwrap();
        assert_eq!(
            longer,
            "[a]\nb = 1\n\n[mcp_servers.clivoice]\ntool_timeout_sec = 130\ncommand = 'x'\n\n[c]\ntool_timeout_sec = 5\n"
        );
        assert_eq!(with_timeout(&longer), None);
        assert_eq!(with_timeout("[a]\n"), None);
    }

    #[test]
    fn codex_keeps_an_existing_timeout() {
        let config = "[mcp_servers.'clivoice']\r\n\"tool_timeout_sec\" = 150\r\n";
        assert_eq!(with_timeout(config), None);
    }

    #[test]
    fn registering_twice_preserves_the_existing_server_and_other_settings() {
        let mut config = json!({"mcp": {"servers": {"other": {"type": "remote"}}}});
        let keys = &["mcp", "servers"];
        assert!(insert_server(&mut config, keys, json!({"command": ["old"]})).unwrap());
        assert!(!insert_server(&mut config, keys, json!({"command": ["new"]})).unwrap());
        assert_eq!(
            config,
            json!({"mcp": {"servers": {"other": {"type": "remote"}, "clivoice": {"command": ["old"]}}}})
        );
    }
}
