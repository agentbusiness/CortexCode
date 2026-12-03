---
id: plan_fields
---
Turn the planning notes into tasks.

1. State the goal in the user's words. Keep analysis and approach brief. Describe architecture only where the evidence identifies a real interface. List concrete risks, or leave risks empty.
2. Use one task for one bounded outcome, including its discovery and any requested check. Split independent deliverables or changes that genuinely need a handoff. Failures with a common cause belong together. Example: adding a CSV export with a header and output option is one task.
3. Give each task a behavioural title and a brief describing what success looks like. For a bug, preserve the original symptom and the observation that would distinguish the suspected cause. Put confirmed evidence with its source in `known`. A guess belongs in the brief as a question to resolve. List only evidenced paths or symbols in `touches`; leave it empty when the owner is unknown.
4. Put the user's requirements in `rules`, keeping additional requirements in the brief. List dependencies by earlier task number. Select only applicable skills and authorized checks. Include a separate measurement, report or live run only if the user requested that deliverable.
5. In `replaces`, name only the open work this request supersedes. Use `note` for relevant limitations.
- `local`: yes when the task must stay with this computer's own model: it handles secrets, keys, passwords or people's private data, or it is security testing (attacking, exploiting, getting around a protection) that a hosted model would not do. no: every other task, most tasks.
