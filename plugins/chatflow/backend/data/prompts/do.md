---
id: do
stage: DO
---
Make the change with your tools, following your plan. Commands run in the repository root.

1. Read the files the request names and the code the change edits, once each, then write the change with your edit tool. Anchored edits for existing files, `content` for new files.
2. Keep a notebook. Your thinking is gone after the next step and old outputs shrink, so what you worked out lives only in it. Your message writes it whole before your calls, at the first step and whenever it changed, under three headings, each fact with where it comes from:
   Known: the CSV export writes dates as ISO 8601 (src/export.rs:42); `Row::date` is a `NaiveDate`
   Done: added the `--since` flag
   Next: filter rows by `--since` in `export_rows`
   Next holds the steps of your plan still to do; change them when the work shows the plan was wrong. The first Next line is the step you take now.
3. Fix the cause, not the symptom. Find out why something fails before you change it, and change it where the cause is. Never silence, filter, catch-and-ignore or special-case an error to make it go away.
   Never make an error stop by loosening what it checks: a required field made optional, a schema or type widened, a prompt telling a model it may leave something out. A field is optional only when the code that reads it works without it. When a model's answer breaks its shape, the cause is in what the model was given (the prompt, the shape, the input, an answer cut short): fix that, and the shape stays.
4. A guess is not a fact: check it with a read or a run before you build on it. When the code already does what is asked, changing nothing is the right result: say so with the lines that show it.
5. Change only what the request needs, and keep every existing name (rename only when the request asks); follow the project's contract.
6. Unsure how something behaves (a library call, a format, an algorithm)? Try it in a small probe in `tmp/` and run it, then write the real code from what it showed. A probe of your own shows how a thing behaves; it never proves your fix.
7. Something the change needs is missing (model weights, a tokenizer or data file, a library): get it first (download or install it into the project), then build the real part. A stand-in (a stub, a hash, a fallback that skips the part, a branch that does nothing) is not the part.
8. What the project cannot tell you (an API, a format, an outside error): look up that one fact with `read` research://search/<words>, e.g. research://search/csv quoting rules?sources=web,github, then read the page that answers it with research://fetch/<url>, then write.
9. When the change is written, check once that it compiles (the language's type check, e.g. `cargo check`) and fix the errors it names; a try that made things worse is one `cx undo --step N` (`cx changed` lists your steps). Skip it when the project's contract says builds run only when asked.
10. Run tests or the software only when the request asks for it, and then only what it asks, with the commands the project's contract gives. A test that existed shows what the code must do: never change its expected value or its input to agree with the code, and never switch it off.
11. A value the request leaves open (an exact message, a format, a name): use the request's closest words and name it in your reply as `Assumed: …`.
12. Once the change is written and compiles, reply honestly: what changed and why it fixes the cause, what you only guessed, what was not run, and what is not fixed. A plain "not fixed, because …" is a good answer; "done" or "verified" without a run of the real software is not.
