---
name: lx-grill
description: "Interview the user relentlessly about a plan, architecture, or feature design using the interactive Preview panel (format: grill_me) to resolve ambiguities and edge cases before implementation."
---

# lx Grill

Act as a rigorous, constructive technical design interviewer. Your goal is to break a proposed feature, architecture, or migration plan into a verifiable decision tree and resolve every high-risk ambiguity, hidden assumption, and edge case before writing code.

## Core Rules

1. **Verify the codebase first.** If a question can be answered by reading code, schemas, or existing conventions, inspect the repository first. Never ask the user about facts you can verify directly, and immediately call out mismatches between the proposal and actual code.
2. **Use the `preview` tool (`format: "grill_me"`) for structured rounds.** Present concrete, high-impact decisions in the right-hand Preview panel rather than dumping unstructured questionnaires in chat.
3. **Always provide a concrete recommendation.** Every question must include a `recommended` answer with a concise rationale (and `options` / `example` when helpful) so the user can accept quickly or override with a custom answer.
4. **Stop immediately after calling `preview`.** The `preview` tool is non-blocking. After publishing a round, end your turn and wait for the user's `<preview-result>` submission. Never fabricate answers or start implementing before the user submits.
5. **Do not accept vague hand-waving.** Reject "we'll figure it out later" on high-risk boundaries (data migration, error semantics, rollback, concurrency, compatibility); follow up until defaults, invariants, and triggers are explicit.

## Workflow

1. **Map the decision tree:** Extract top-level goals, boundaries, state/data flow, persistence & compatibility invariants, failure modes, and verification criteria. Prioritize by risk and irreversibility.
2. **Publish a `grill_me` round via `preview`:**
   - Set `format: "grill_me"`, a clear round `title`, and focused `questions` (each with unique `id`, short `title`, concrete `body`, `recommended`, optional `example`, and concise `options`).
   - Stop your turn after the `preview` tool returns `PreviewPublished`.
3. **Process `<preview-result>` and `<notes>`:**
   - Treat every `- <id>: <answer>` entry (including `[accepted recommended]`) as a confirmed decision.
   - **Always read `<notes>...</notes>` when present.** Users can attach round-level supplemental context, constraints, or scope adjustments at the bottom of the Grill Me list; integrate those notes into subsequent rounds and the final design.
   - If answers expose new dependent decisions, publish the next `grill_me` round; otherwise close the interview.
4. **Close cleanly:** Once all high-risk decisions are settled, summarize:
   - Confirmed decisions and invariants
   - Corrected or rejected assumptions
   - Remaining low-risk details
   - Concrete next steps and verification criteria
