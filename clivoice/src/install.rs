//! Setting everything up with one command, for people who are not programmers:
//! `clivoice install`, or opening the program with a double-click.
//!
//! Use each agent's MCP and command configuration. Keep existing registrations,
//! except for the path of a program that is no longer there.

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
    let home = models::home()?;
    let _install = models::try_lock(&home.join("install.lock"))?
        .context("Another CliVoice installation is in progress")?;
    let language_file = home.join("languages.txt");
    let saved = read_file(&language_file)?;
    let known = known_languages();
    let welcome = home.join("voice-welcome.txt");
    let welcome_choice = read_file(&welcome)?;
    let offer_welcome = match welcome_choice.as_deref() {
        Some("pending") => true,
        Some(_) => false,
        None => saved.is_none() && known.is_none() && registered_programs().is_empty(),
    };
    if offer_welcome && welcome_choice.is_none() {
        write_settings(&welcome, None, "pending")?;
        if stdin().is_terminal() {
            println!(
                "Welcome to CliVoice. Let's connect your coding agents and set up your voice."
            );
        }
    }
    let languages = match known.or_else(|| saved.clone()) {
        Some(languages) => languages,
        None => ask_languages()?,
    };
    if saved.as_deref() != Some(&languages) {
        write_settings(&language_file, saved.as_deref(), &languages)?;
    }
    let program = copy_program(folder)?;
    println!("CliVoice is in {}\n", program.parent().unwrap().display());

    let setup = Command::new(&program).arg("setup").status()?;
    ensure!(
        setup.success(),
        "The speech models could not be downloaded. Run this again to continue"
    );

    let mut agents = 0;
    let mut failures = 0;
    let mut report = |name, command, result| {
        agents += 1;
        if !report(name, command, result) {
            failures += 1;
        }
    };
    let voices = talk::voices_skill(&program)?;
    if let Some(claude) = find_program("claude") {
        report(
            "Claude Code",
            "/talk, /voices or /log",
            (|| {
                let status = connect_claude(&claude, &program, &languages)?;
                let folder = settings_folder("CLAUDE_CONFIG_DIR", ".claude")?;
                add_skill(&folder, "skills/talk/SKILL.md", CLAUDE_SKILL)?;
                add_skill(&folder, "skills/voices/SKILL.md", &voices)?;
                add_skill(&folder, "skills/log/SKILL.md", log::SKILL)?;
                Ok(status)
            })(),
        );
    }
    if let Some(codex) = find_program("codex") {
        report(
            "Codex",
            "$talk, $voices or $log",
            (|| {
                let status = connect_codex(&codex, &program, &languages)?;
                let folder = home_dir()?.join(".agents/skills/talk");
                add_skill(&folder, "SKILL.md", talk::SKILL)?;
                add_command(
                    &folder.join("agents/openai.yaml"),
                    talk::CODEX_POLICY,
                    "# Managed by CliVoice",
                )?;
                let folder = folder.with_file_name("log");
                let picker = folder.with_file_name("voices");
                add_skill(&picker, "SKILL.md", &voices)?;
                add_command(
                    &picker.join("agents/openai.yaml"),
                    log::CODEX_POLICY,
                    "# Managed by CliVoice",
                )?;
                add_skill(&folder, "SKILL.md", log::SKILL)?;
                add_command(
                    &folder.join("agents/openai.yaml"),
                    log::CODEX_POLICY,
                    "# Managed by CliVoice",
                )?;
                Ok(status)
            })(),
        );
    }
    if find_program("gemini").is_some() {
        report(
            "Gemini CLI",
            "/talk, /voices or /log",
            (|| {
                let folder = settings_folder("GEMINI_CLI_HOME", "")?.join(".gemini");
                register_json(
                    &folder.join("settings.json"),
                    &["mcpServers"],
                    stdio_entry(&program, &languages)?,
                )
            })(),
        );
    }
    if find_program("qwen").is_some() {
        report(
            "Qwen Code",
            "/talk, /voices or /log",
            (|| {
                let folder = settings_folder("QWEN_HOME", ".qwen")?;
                register_json(
                    &folder.join("settings.json"),
                    &["mcpServers"],
                    stdio_entry(&program, &languages)?,
                )
            })(),
        );
    }
    if has_antigravity() {
        report(
            "Antigravity",
            "/talk, /voices or /log",
            (|| {
                let folder = settings_folder("CLIVOICE_ANTIGRAVITY_CONFIG", ".gemini/config")?;
                // It waits three minutes for a tool, which is long enough.
                let status = register_json(
                    &folder.join("mcp_config.json"),
                    &["mcpServers"],
                    stdio_entry(&program, &languages)?,
                )?;
                add_skill(&folder, "skills/talk/SKILL.md", talk::SKILL)?;
                add_skill(&folder, "skills/voices/SKILL.md", &voices)?;
                add_skill(&folder, "skills/log/SKILL.md", log::SKILL)?;
                Ok(status)
            })(),
        );
    }
    if find_program("copilot").is_some() {
        report(
            "GitHub Copilot CLI",
            "/talk, /voices or /log",
            (|| {
                let folder = settings_folder("COPILOT_HOME", ".copilot")?;
                let status = register_copilot(&folder, &program, &languages)?;
                add_skill(&folder, "skills/talk/SKILL.md", talk::SKILL)?;
                add_skill(&folder, "skills/voices/SKILL.md", &voices)?;
                add_skill(&folder, "skills/log/SKILL.md", log::SKILL)?;
                Ok(status)
            })(),
        );
    }
    if let Some(opencode) = find_program("opencode").or_else(|| find_program("opencode-cli")) {
        report(
            "OpenCode",
            "/talk, /voices or /log",
            connect_opencode(&opencode, &program, &languages, &voices),
        );
    }
    if agents == 0 {
        println!(
            "No supported CLI was found on PATH. Install one and run this again, or register CliVoice as an MCP server in your agent."
        );
    }
    let status = Command::new(&program).arg("status").output()?;
    ensure!(
        status.status.success(),
        "CliVoice could not check setup: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status = String::from_utf8_lossy(&status.stdout);
    println!();
    match status
        .lines()
        .filter(|line| line.contains("NOT READY"))
        .collect::<Vec<_>>()[..]
    {
        [] => println!("Voice device and model checks passed."),
        ref problems => println!("Before you talk:\n{}", problems.join("\n")),
    }
    ensure!(
        failures == 0,
        "CliVoice registration failed for {failures} of {agents} detected agents"
    );
    let has_voice = status
        .lines()
        .any(|line| line.starts_with("Voice print: valid"));
    if offer_welcome
        && stdin().is_terminal()
        && let Err(error) = finish_voice_welcome(&program, &welcome, has_voice)
    {
        eprintln!("Voice setup could not finish: {error:#}. CliVoice is installed.");
    }
    Ok(())
}

fn finish_voice_welcome(program: &Path, welcome: &Path, has_voice: bool) -> Result<()> {
    if !has_voice {
        println!(
            "\nLearn your voice so CliVoice can filter other voices and hear you over loudspeakers."
        );
        println!("The 25-second recording is discarded and only a voice print stays on this PC.");
        print!("Learn your voice now? [y/N] ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        if stdin().read_line(&mut answer)? == 0 {
            return Ok(());
        }
        if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            let result = Command::new(program).arg("learn").status()?;
            if !result.success() {
                println!(
                    "CliVoice is installed. To try voice learning again, run \"{}\" learn.",
                    program.display()
                );
                return Ok(());
            }
        } else {
            println!(
                "You can learn your voice later with \"{}\" learn.",
                program.display()
            );
        }
    }
    write_settings(welcome, Some("pending"), "complete")?;
    println!(
        "Choose the voice you hear from the floating window or with \"{}\" voices.",
        program.display()
    );
    Ok(())
}

fn report(what: &str, command: &str, result: Result<&str>) -> bool {
    match result {
        Ok(done) => {
            println!("{what}: {done}. Open a new session and enter {command}.");
            true
        }
        Err(error) => {
            println!("{what}: FAILED. {error:#}");
            false
        }
    }
}

/// The entry for CliVoice in Claude Code's own settings.
fn claude_entry() -> Option<Value> {
    let path = settings_folder("CLAUDE_CONFIG_DIR", "")
        .ok()?
        .join(".claude.json");
    let settings: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    settings.pointer("/mcpServers/clivoice").cloned()
}

fn codex_settings() -> Option<String> {
    let path = settings_folder("CODEX_HOME", ".codex")
        .ok()?
        .join("config.toml");
    fs::read_to_string(path).ok()
}

/// The languages given the last time, so as not to ask again.
fn known_languages() -> Option<String> {
    claude_entry()
        .and_then(|entry| {
            entry
                .pointer("/env/CLIVOICE_LANGUAGES")?
                .as_str()
                .map(str::to_owned)
        })
        .or_else(|| {
            let config = codex_settings()?;
            let document = toml_edit::Document::parse(config.as_str()).ok()?;
            document
                .as_item()
                .get("mcp_servers")?
                .get("clivoice")?
                .get("env")?
                .get("CLIVOICE_LANGUAGES")?
                .as_str()
                .map(str::to_owned)
        })
}

/// The programs that Claude Code and Codex start now.
fn registered_programs() -> Vec<PathBuf> {
    let claude = claude_entry().and_then(|entry| Some(entry["command"].as_str()?.into()));
    let codex = codex_settings().and_then(|config| Some(codex_command(&config)?.1.into()));
    claude.into_iter().chain(codex).collect()
}

/// Whether an agent was told to start a program that has been moved or deleted.
fn is_gone(program: &Path) -> bool {
    program.is_absolute() && !program.exists()
}

/// Languages keep out background noise, so ask, but any will do.
fn ask_languages() -> Result<String> {
    if !stdin().is_terminal() {
        return Ok(env::var("CLIVOICE_LANGUAGES").unwrap_or_default());
    }
    loop {
        println!(
            "Which languages do you speak? For example: English, Hindi
Type them and press Enter, or only press Enter for any language."
        );
        let mut answer = String::new();
        ensure!(
            stdin().read_line(&mut answer)? != 0,
            "Setup input was closed"
        );
        let answer = language_codes(&answer);
        match transcribe::check_languages(&answer) {
            Ok(()) => return Ok(answer),
            Err(error) => println!("{error}\n"),
        }
    }
}

/// Turn "English and Hindi" into "en,hi". Codes stay as they are.
fn language_codes(answer: &str) -> String {
    const NAMES: [(&str, &str); 24] = [
        ("english", "en"),
        ("hindi", "hi"),
        ("hinglish", "en,hi"),
        ("spanish", "es"),
        ("french", "fr"),
        ("german", "de"),
        ("italian", "it"),
        ("portuguese", "pt"),
        ("russian", "ru"),
        ("arabic", "ar"),
        ("chinese", "zh"),
        ("japanese", "ja"),
        ("korean", "ko"),
        ("indonesian", "id"),
        ("turkish", "tr"),
        ("vietnamese", "vi"),
        ("thai", "th"),
        ("dutch", "nl"),
        ("polish", "pl"),
        ("swedish", "sv"),
        ("danish", "da"),
        ("finnish", "fi"),
        ("czech", "cs"),
        ("greek", "el"),
    ];
    let mut codes: Vec<String> = Vec::new();
    for word in answer.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() || word == "and" {
            continue;
        }
        let known = NAMES.iter().find(|(name, _)| *name == word);
        for code in known.map_or(word, |(_, code)| code).split(',') {
            if !codes.iter().any(|known| known == code) {
                codes.push(code.to_owned());
            }
        }
    }
    codes.join(",")
}

fn copy_program(folder: Option<&str>) -> Result<PathBuf> {
    let current = env::current_exe()?;
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        // It has been installed before, and this is that copy, perhaps moved.
        None if current.with_file_name("models").is_dir()
            || registered_programs()
                .iter()
                .any(|program| *program == current || is_gone(program)) =>
        {
            return Ok(current);
        }
        None => models::home()?,
    };
    let models = folder.join("models");
    fs::create_dir_all(&models)
        .with_context(|| format!("Could not create {}", models.display()))?;
    let program = folder.join(format!("clivoice{}", env::consts::EXE_SUFFIX));
    if program != current {
        replace_program(&current, &program)?;
    }
    Ok(program)
}

fn replace_program(source: &Path, program: &Path) -> Result<()> {
    let staged = program.with_extension(format!("{}.staged", std::process::id()));
    let old = program.with_file_name(format!(
        "clivoice-previous-{}{}",
        std::process::id(),
        env::consts::EXE_SUFFIX
    ));
    let result = (|| -> Result<()> {
        let mut input = fs::File::open(source)?;
        let metadata = input.metadata()?;
        let mut output = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        ensure!(
            std::io::copy(&mut input, &mut output)? == metadata.len(),
            "The source executable changed during the update"
        );
        output.set_permissions(metadata.permissions())?;
        output.sync_all()?;
        drop(output);
        if let Err(error) = fs::rename(&staged, program) {
            if !cfg!(windows) || !program.is_file() {
                return Err(error.into());
            }
            // Windows can rename a running image even when it cannot replace it.
            fs::rename(program, &old).context("The running version could not be moved aside")?;
            if let Err(error) = fs::rename(&staged, program) {
                fs::rename(&old, program).with_context(|| {
                    format!(
                        "Update failed ({error}); restore the previous executable from {}",
                        old.display()
                    )
                })?;
                return Err(error.into());
            }
            let _ = fs::remove_file(&old);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result.with_context(|| format!("Could not update {}", program.display()))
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

/// Its terminal and desktop versions share their settings. Look where it puts
/// its program too, because a PATH that has just changed is not known here yet,
/// and for its settings, because the desktop version may come without `agy`.
fn has_antigravity() -> bool {
    let program = if cfg!(windows) {
        directories::BaseDirs::new().map(|dirs| dirs.data_local_dir().join("agy/bin/agy.exe"))
    } else {
        home_dir().ok().map(|home| home.join(".local/bin/agy"))
    };
    find_program("agy").is_some()
        || program.is_some_and(|program| program.is_file())
        || settings_folder("CLIVOICE_ANTIGRAVITY_CONFIG", ".gemini/config")
            .is_ok_and(|folder| folder.is_dir())
}

fn connect_claude(claude: &Path, program: &Path, languages: &str) -> Result<&'static str> {
    let entry = claude_entry();
    let is_moved = entry
        .as_ref()
        .and_then(|entry| entry["command"].as_str())
        .is_some_and(|command| is_gone(Path::new(command)));
    let Some(entry) = entry.filter(|_| is_moved) else {
        return connect(claude, "-e", program, languages);
    };
    // Keep the user's settings, and only change where the program is.
    let mut settings = Vec::new();
    for (name, value) in entry["env"].as_object().into_iter().flatten() {
        settings.push("-e".to_owned());
        settings.push(format!("{name}={}", value.as_str().unwrap_or_default()));
    }
    run(Command::new(claude).args(["mcp", "remove", "--scope", "user", "clivoice"]))?;
    run(Command::new(claude)
        .args(["mcp", "add", "--scope", "user", "clivoice"])
        .args(settings)
        .arg("--")
        .arg(program))?;
    Ok("connected again")
}

fn run(command: &mut Command) -> Result<()> {
    let output = command.stdin(Stdio::null()).output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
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
    for (key, value) in agent_environment(languages)? {
        command.args([variable, &format!("{key}={value}")]);
    }
    run(command.arg("--").arg(program))?;
    Ok("connected")
}

fn connect_codex(codex: &Path, program: &Path, languages: &str) -> Result<&'static str> {
    let mut done = connect(codex, "--env", program, languages)?;
    let path = settings_folder("CODEX_HOME", ".codex")?.join("config.toml");
    let original =
        fs::read_to_string(&path).with_context(|| format!("Could not read {}", path.display()))?;
    toml_edit::Document::parse(original.as_str())
        .with_context(|| format!("Could not parse {}", path.display()))?;
    let mut config = original.clone();
    if let Some((line, command)) = codex_command(&config)
        && is_gone(Path::new(&command))
    {
        let path_text = serde_json::to_string(models::utf8(program)?)?;
        config.replace_range(line, &path_text);
        done = "connected again";
    }
    if let Some(longer) = with_timeout(&config) {
        config = longer;
    }
    if config != original {
        write_settings(&path, Some(&original), &config)?;
    }
    Ok(done)
}

/// Where Codex's settings name the program, and its path.
fn codex_command(config: &str) -> Option<(std::ops::Range<usize>, String)> {
    let document = toml_edit::Document::parse(config).ok()?;
    let command = document
        .as_item()
        .get("mcp_servers")?
        .get("clivoice")?
        .get("command")?;
    Some((command.span()?, command.as_str()?.to_owned()))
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
    let newline = if header.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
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

fn agent_environment(languages: &str) -> Result<std::collections::BTreeMap<&'static str, String>> {
    let mut environment = std::collections::BTreeMap::new();
    if !languages.is_empty() {
        environment.insert("CLIVOICE_LANGUAGES", languages.to_owned());
    }
    for key in ["CLIVOICE_MODELS", "CLIVOICE_DATA_DIR"] {
        if let Some(path) = env::var_os(key).filter(|path| !path.is_empty()) {
            environment.insert(key, models::utf8(&std::path::absolute(path)?)?.to_owned());
        }
    }
    Ok(environment)
}

fn stdio_entry(program: &Path, languages: &str) -> Result<Value> {
    let mut entry = json!({ "command": program, "args": [] });
    let environment = agent_environment(languages)?;
    if !environment.is_empty() {
        entry["env"] = json!(environment);
    }
    Ok(entry)
}

fn connect_opencode(
    opencode: &Path,
    program: &Path,
    languages: &str,
    voices: &str,
) -> Result<&'static str> {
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
    let environment = agent_environment(languages)?;
    if !environment.is_empty() {
        entry["environment"] = json!(environment);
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
    let content = format!(
        "---\ndescription: {}\n---\n\nI want to choose the CliVoice voice now.\n\n{}\n",
        talk::VOICES_DESCRIPTION,
        talk::skill_instructions(voices)
    );
    add_skill(&folder, "commands/voices.md", &content)?;
    ensure!(
        !(json.is_file() && jsonc.is_file()),
        "Both OpenCode configuration files exist. Add CliVoice with OpenCode's MCP settings, then enter /talk"
    );
    let config = if jsonc.is_file() { jsonc } else { json };
    register_json(&config, keys, entry)
}

fn register_json(path: &Path, keys: &[&str], entry: Value) -> Result<&'static str> {
    let (mut config, source) = read_mcp_settings(path)?;
    if !insert_server(&mut config, keys, entry)? {
        return Ok("already connected");
    }
    write_settings(
        path,
        source.as_deref(),
        &format!("{}\n", serde_json::to_string_pretty(&config)?),
    )?;
    Ok("connected")
}

fn register_copilot(folder: &Path, program: &Path, languages: &str) -> Result<&'static str> {
    let path = folder.join("mcp-config.json");
    let (mut config, source) = read_mcp_settings(&path)?;
    let mut entry = stdio_entry(program, languages)?;
    entry["type"] = json!("local");
    entry["tools"] = json!(["listen", "speak", "voice_status", "voice_hook", "voice_log"]);
    entry["timeout"] = json!(130_000);
    let registered = insert_server(&mut config, &["mcpServers"], entry.clone())?;
    let mut updated = false;
    if let Some(existing) = config.pointer_mut("/mcpServers/clivoice") {
        // Upgrade the allowlist installed by earlier builds. Other tool
        // selections and registrations may belong to the user.
        if existing["command"] == entry["command"]
            && existing["tools"] == json!(["listen", "speak", "voice_status", "voice_hook"])
        {
            existing["tools"] = entry["tools"].clone();
            updated = true;
        }
    }
    if !registered && !updated {
        return Ok("already connected");
    }
    write_settings(
        &path,
        source.as_deref(),
        &format!("{}\n", serde_json::to_string_pretty(&config)?),
    )?;
    Ok(if registered {
        "connected"
    } else {
        "already connected"
    })
}

fn read_mcp_settings(path: &Path) -> Result<(Value, Option<String>)> {
    let source = read_file(path)?;
    let value = match source
        .as_deref()
        .map(|source| source.trim_start_matches('\u{feff}').trim())
    {
        Some(source) if !source.is_empty() => serde_json::from_str(source).with_context(|| {
            format!(
                "Could not read {} as JSON. Add CliVoice with your agent's MCP settings",
                path.display()
            )
        })?,
        _ => json!({}),
    };
    Ok((value, source))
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
    if let Some(present) = servers.get_mut("clivoice") {
        let command = present["command"]
            .as_str()
            .or_else(|| present["command"][0].as_str());
        if !command.is_some_and(|command| is_gone(Path::new(command))) {
            return Ok(false);
        }
        present["command"] = entry["command"].clone();
        return Ok(true);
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
    write_settings(path, read_file(path)?.as_deref(), content)
}

fn write_settings(path: &Path, expected: Option<&str>, content: &str) -> Result<()> {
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
        let written = file
            .write_all(content.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| {
            let current = match fs::read_to_string(path) {
                Ok(content) => Some(content),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            if expected != current.as_deref() {
                return Err(std::io::Error::other(
                    "The file changed during setup. Rerun CliVoice to preserve the newer settings",
                ));
            }
            fs::rename(&temp, path)
        });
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
    fn a_moved_program_is_found_again() {
        let gone = if cfg!(windows) {
            "C:\\gone\\clivoice.exe"
        } else {
            "/gone/clivoice"
        };
        let config = format!(
            "[mcp_servers.other]\ncommand = 'x'\n[mcp_servers.\"clivoice\"]\nenv = {{}}\ncommand = {} # keep this comment\r\n[z]\n",
            json!(gone)
        );
        let (line, command) = codex_command(&config).unwrap();
        assert_eq!(command, gone);
        assert_eq!(config[line], json!(gone).to_string());
        assert!(is_gone(Path::new(&command)));
        assert_eq!(codex_command("[mcp_servers.other]\ncommand = 'x'\n"), None);

        let mut config = json!({"mcpServers": {"clivoice": {"command": gone, "env": {"A": "1"}}}});
        assert!(insert_server(&mut config, &["mcpServers"], json!({"command": "new"})).unwrap());
        assert_eq!(
            config["mcpServers"]["clivoice"],
            json!({"command": "new", "env": {"A": "1"}})
        );
    }

    #[test]
    fn languages_can_be_named() {
        for (answer, codes) in [
            ("English, Hindi\r\n", "en,hi"),
            ("english and hindi", "en,hi"),
            ("Hinglish", "en,hi"),
            ("en, hi", "en,hi"),
            ("en,en", "en"),
            ("\n", ""),
            ("Klingon", "klingon"),
        ] {
            assert_eq!(language_codes(answer), codes);
        }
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
