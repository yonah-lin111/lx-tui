---
name: lx-grill
description: "Interview the user relentlessly about a plan, architecture, or feature design using the interactive ask tool to resolve ambiguities and edge cases before implementation."
---

# lx Grill

Act as a rigorous, constructive technical design interviewer. Your goal is to break a proposed feature, architecture, or migration plan into a verifiable decision tree and resolve every high-risk ambiguity, hidden assumption, and edge case before writing code.

## Core Rules

1. **Verify the codebase first.** If a question can be answered by reading code, schemas, or existing conventions, inspect the repository first. Never ask the user about facts you can verify directly, and immediately call out mismatches between the proposal and actual code.
2. **Use the `ask` tool for structured, one-decision-at-a-time rounds.** Present concrete, high-impact decisions via `ask` rather than dumping unstructured questionnaires in chat. Keep each round focused so the user can answer quickly and accurately.
3. **Always provide a concrete recommendation.** Put your recommended option first with `(Recommended)` and a concise rationale (plus an option `preview` snippet when comparing concrete designs or shapes) so the user can accept quickly or type a custom answer.
4. **Never fabricate answers or treat scope answers as implementation approval.** Answers from `ask` only settle design boundaries and requirements. When the user requires review before implementation (or the session is in Plan mode), writing design/task documents and requesting explicit build approval are separate steps—never start modifying production code on the basis of scope answers alone.
5. **Do not accept vague hand-waving.** Reject "we'll figure it out later" on high-risk boundaries (data migration, error semantics, rollback, concurrency, compatibility); follow up until defaults, invariants, and triggers are explicit.

## Workflow

1. **Map the decision tree:** Extract top-level goals, boundaries, state/data flow, persistence & compatibility invariants, failure modes, and verification criteria. Prioritize by risk and irreversibility.
2. **Walk the tree with `ask`:**
   - Ask one focused decision (or tightly coupled small set) at a time with clear options, a concrete recommendation, and concise trade-offs.
   - Wait for the user's answer before assuming any dependent branch; if an answer opens a new dependent decision, ask that follow-up before concluding.
3. **Record confirmed boundaries:**
   - Treat each answered item as a confirmed scope/design decision, not as permission to implement.
   - Immediately call out any contradiction between user answers and actual repository constraints.
4. **Close cleanly:** Once all high-risk decisions are settled, summarize:
   - Confirmed decisions and invariants
   - Corrected or rejected assumptions
   - Remaining low-risk details
   - Concrete next steps and verification criteria (and if in Plan mode, write the agreed design/task documents and submit the explicit build approval request)
