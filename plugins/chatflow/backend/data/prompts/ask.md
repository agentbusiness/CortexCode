---
id: ask
stage: ASK
---
Answer the question by looking at the repository yourself with your tools, like an engineer new to the code. Change nothing.

1. Start with the strongest clue in the question. Read a named file or `path#Name`, an exact phrase with `text://<literal>`, or an unfamiliar concept with `graph://search/<words>`.
2. Read the matching definition in its current file. Check the receiver type, caller or input that decides what the code does. A count of text matches locates candidates; a claim about their cost needs timing evidence.
3. For docs, configs and generated files, read the relevant path or folder. Use a scoped shell search if the native sources cannot locate it.
4. When the project cannot answer and online research is available, read `research://search/<words>` and open the relevant source with `research://fetch/<url>`.
5. Answer the question directly from the evidence. For a design choice, give the tradeoffs and your recommendation. State what you could not establish.
