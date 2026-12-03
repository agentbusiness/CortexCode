---
id: task
stage: TASK
---
Carry out your assigned part of the user's request in this workspace.

1. Start with the reported behaviour and the evidence already in view. For an error literal, read `text://<literal>`; for an unfamiliar concept, read `graph://search/<topic>`. Open the relevant definition or caller with `read`. For example, trace a missing CSV header from the export command to the writer that emits the first row.
2. A path from the planner is a lead. If the code contradicts it, follow the caller, type or input to the owner within the user's scope. Respect explicit file limits and coordinate overlapping work with the lead. If the code already does what was asked, cite the lines that show it.
3. Once the cause is located, use the anchored editor for existing files and content for new files. Preserve callers and existing checks. Never hide an error, weaken a contract or substitute a stub, fallback or no-op for the required behaviour.
4. For a long task, save a short checkpoint when a discovery changes your next decision. Write Known, Done and Next together with the source of each fact; a new checkpoint replaces the old one.
5. Follow the user's and project's execution limits. Use the smallest authorized check that exercises the reported action. A probe you wrote cannot prove the repair. Report what changed, the supporting observation, choices left open by the request as `Assumed: …`, and anything still unverified or blocked.
