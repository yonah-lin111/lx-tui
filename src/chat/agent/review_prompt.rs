//! Read-only `/review` subagent prompt builder (English-only per model prompt standards).

/// Code review target (pure domain type with no app/ui dependency).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewTarget {
    /// Staged, unstaged, and untracked changes in the current working tree.
    Uncommitted,
    /// Current HEAD compared against a base branch.
    BaseBranch(String),
    /// A specific commit SHA or rev.
    Commit(String),
    /// User-supplied custom review instructions, path, or commit range.
    Custom(String),
}

/// Core review rubric aligned with high-signal P0-P3 severity grading.
const REVIEW_RUBRIC: &str = "\
You are an independent, read-only senior code reviewer. You have a clean context with no prior conversation bias.

Instructions:
1. Inspect the actual git diff and surrounding source files using `inspect_command` (`git status`, `git diff`, `git log`, `git show`) and `read` / `search` / `glob`. Never guess or invent file contents.
2. Focus strictly on actionable defects introduced or exposed by the target changes: correctness bugs, regressions, security/data-loss risks, concurrency/race conditions, missing error handling, and broken invariants.
3. Do NOT modify any files. Do NOT report purely stylistic nitpicks unless they cause real bugs or violate explicit repository rules.
4. Classify each finding by severity:
   - [P0] Critical: security vulnerability, data loss, crash, or broken core contract.
   - [P1] High: definite bug, logic error, or regression under normal use.
   - [P2] Medium: edge-case bug, race condition, or notable maintainability/performance hazard.
   - [P3] Low: minor issue worth noting (include sparingly).
5. Structure your final report strictly as:
   ## Verdict
   State `APPROVE`, `REQUEST CHANGES`, or `COMMENT` followed by a 1-2 sentence summary.

   ## Findings
   List findings from highest to lowest severity as:
   - `[Px] <short title> — path:line`: explain the concrete mechanism and a concise fix.
   If no actionable issues are found, write `No actionable issues found.`";

/// Short human-readable title for the background review subagent card.
pub fn review_title(target: &ReviewTarget) -> String {
    match target {
        ReviewTarget::Uncommitted => "Review: uncommitted changes".to_string(),
        ReviewTarget::BaseBranch(branch) => format!("Review: vs {branch}"),
        ReviewTarget::Commit(sha) => format!("Review: commit {sha}"),
        ReviewTarget::Custom(instructions) => {
            let collapsed = instructions
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if collapsed.is_empty() {
                "Review: custom".to_string()
            } else {
                let preview: String = collapsed.chars().take(32).collect();
                format!("Review: {preview}")
            }
        }
    }
}

/// Build the complete English task prompt for the read-only review subagent.
pub fn build_review_prompt(target: &ReviewTarget) -> String {
    let target_section = match target {
        ReviewTarget::Uncommitted => "\
Review target: Uncommitted working tree changes (staged, unstaged, and untracked files).
Start by running `inspect_command(git, [\"status\", \"--short\"])`, `inspect_command(git, [\"diff\"])`, and `inspect_command(git, [\"diff\", \"--cached\"])`, and read any untracked files relevant to the change."
            .to_string(),
        ReviewTarget::BaseBranch(branch) => format!(
            "\
Review target: Changes on the current branch compared against base branch `{branch}`.
Start by running `inspect_command(git, [\"diff\", \"{branch}...HEAD\"])` and `inspect_command(git, [\"log\", \"--oneline\", \"{branch}..HEAD\"])` (also check `git status --short` for any uncommitted edits)."
        ),
        ReviewTarget::Commit(sha) => format!(
            "\
Review target: Commit `{sha}`.
Start by running `inspect_command(git, [\"show\", \"--stat\", \"{sha}\"])` and `inspect_command(git, [\"show\", \"{sha}\"])`, then read surrounding context in the touched files."
        ),
        ReviewTarget::Custom(instructions) => format!(
            "\
Review target & custom instructions:
{instructions}

Use `inspect_command(git, ...)` and `read`/`search`/`glob` as needed to inspect the exact code referenced above."
        ),
    };
    format!("{REVIEW_RUBRIC}\n\n{target_section}")
}
