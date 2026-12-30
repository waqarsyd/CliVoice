pub const DESCRIPTION: &str = "Start a CliVoice conversation";
pub const SKILL: &str = include_str!("../agents/talk/SKILL.md");
pub const CODEX_POLICY: &str = include_str!("../agents/talk/agents/openai.yaml");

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
