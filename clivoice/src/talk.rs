pub const DESCRIPTION: &str = "Start a CliVoice conversation";
pub const SKILL: &str = include_str!("../agents/talk/SKILL.md");
pub const CODEX_POLICY: &str = include_str!("../agents/talk/agents/openai.yaml");

pub const VOICES_DESCRIPTION: &str = "Choose the CliVoice voice in its floating window";

/// The voice picker's instructions, which name the program to run.
pub fn voices_skill(program: &std::path::Path) -> anyhow::Result<String> {
    let skill = include_str!("../agents/voices/SKILL.md");
    Ok(skill.replace("{{PROGRAM}}", crate::models::utf8(program)?))
}

pub fn instructions() -> &'static str {
    skill_instructions(SKILL)
}

pub fn skill_instructions(skill: &str) -> &str {
    // The same instructions are used by the skill, custom commands and MCP prompt.
    skill
        .split_once("\n---\n")
        .or_else(|| skill.split_once("\r\n---\r\n"))
        .expect("Bundled skills have frontmatter")
        .1
        .trim()
}
