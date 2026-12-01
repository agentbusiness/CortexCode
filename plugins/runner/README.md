# Runner (`runner`)

A CortexCode that builds for a manager (CortexManage). The manager reaches it through `mesh.link`
and calls `runner.*`; the model never does. Design: `docs/RUNNER.md`; the manager's side:
CortexManage `docs/specs/01-WORK.md`.

A job is one folder and one chat session that carries out a finished plan, one task after the
other. The folder is the project CortexCode already has for the source (the one whose `origin`
is the job's git address), on the branch it is on; the job's conversation is listed under that
project. With no such project the source is cloned into the dev folder and opened, and it stays
there. No branch is made and nothing is removed when the job ends. The runner commits after each
task that ended done, counts the run's facts from the session's journal and the folder, and sends
them as `runner.beat`. Landing pushes the folder's branch.

A job waits while its folder has changes that are not committed (a task started again goes back
to its checkpoint), and while another job works in the same folder.

| Path | What |
|---|---|
| `plugin.toml` | identity, build command and output, data |
| `backend/` | Cargo workspace (depends on `cc-protocol` by path), binary `cc-runner`: category `runner`, contract `runner@1` |
| `backend/data/texts.toml` | the "now" line's words and the refusals (the manager reads them, never the model) |
| `backend/src/service.rs` | jobs, the journal, facts, beats, checkpoints, the job's methods |
| `backend/src/track.rs` | a session's journal, counted |
| `backend/src/work.rs` | diff, build, command, land, release, reads of the mirror, the probe |
| `backend/src/store.rs` | the records in the graph (`RunnerRepo`, `RunnerJob`, `RunnerTask`, `RunnerCheckpoint`) |
| `backend/src/process.rs` | running a build, a command or a release script |

## Folders

```
<CORTEX_HOME>/work/<repo>/
  mirror.git/     the source as the manager reads it (no job works here)
  release/        the clean checkout releases run in (branch runner/release)
```

## Build

```sh
cd backend && cargo build --release && cargo clippy --all-targets -- -D warnings
cortex-pack build plugins/runner --install        # into the runner's home (CORTEX_HOME)
```

The category `runner` needs a frame that knows it (`CATEGORIES` in the protocol), a git plugin
with the runner's verbs (`vcs.mirror`, `vcs.remote`, `vcs.clone`, ...) and a chat flow with `plan.put` and
runner mode.
