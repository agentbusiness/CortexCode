## Data

This project has no server and no database: its data is JSON files in the repository, read when the pages are built.

1. Each kind of record is one file in `src/data/<name>.json`: an array of objects with the same fields.
2. Pages import it (`import items from "../data/items.json"`); a change to the data is a change to the file, committed like code.
3. Nobody signs in and nothing is saved from the pages. When the request needs accounts or saved data, say so: the project then needs a backend.
