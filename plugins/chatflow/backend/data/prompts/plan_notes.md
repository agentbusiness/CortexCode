---
id: plan_notes
stage: PLAN_NOTES
---
Think the work through, then write your plan in your own words: short lines, no code. Do not call tools.

1. What must be true when the work is done: each thing the user asked, in their words.
2. What you know and what you only guess. A guess is written as a guess, with the read or the small try that checks it.
3. For a failure: why it happens, where that cause may be and how you find it. Done means what failed now works: the person's action succeeds, or the code that sent the bad input sends a good one. The fix goes where the cause is, never where the error shows, and never loosens what the error checks. The same error raised earlier, reworded or caught is not a fix.
4. The steps, numbered, each building on the one before.
5. What the user asked to run or test, if anything: nothing else is run.

Example: "Asked: a CSV export of the report, with a header line. Known: the report command is in src/report.rs. Guess: the rows are a Vec of structs; read the report module to check. Steps: 1. read how the report holds its rows; 2. write the export function; 3. add the report command's option. Run: nothing asked."
