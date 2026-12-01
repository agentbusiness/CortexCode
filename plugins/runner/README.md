# Runner (`runner`)

A CortexCode that builds for a manager (CortexManage). The manager reaches it through `mesh.link`
and calls `runner.*`; the model never does. Design: `docs/RUNNER.md`; the manager's side:
CortexManage `docs/specs/01-WORK.md`.

A job is the repository as it is open in CortexCode (the project whose `origin` is the job's
git address, on the branch it is on) and one chat session that holds a finished plan. The plan's
tasks go to agents, one after the other: a frontier CLI's (Claude Code, Codex) when one is chosen
in Settings → Agents, else the local model's. The job runs while its agents work, and stopping it
stops them (`agents.cancel` on the plan's root task).
Nothing is copied, cloned, fetched or pushed, and no branch is made. Every job of a repository
works in that one folder at the same time, beside the person, and none waits for another or for
what is not committed. The runner commits after each task that ended done and sends the run's
facts as `runner.beat`. A task started again goes on from the folder as it is; nothing is reset.
Landing takes the folder's commits as they are. A release runs in the same folder.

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

## Build

```sh
cd backend && cargo build --release && cargo clippy --all-targets -- -D warnings
cortex-pack build plugins/runner --install        # into the runner's home (CORTEX_HOME)
```

The category `runner` needs a frame that knows it (`CATEGORIES` in the protocol), a git plugin
with the runner's verbs (`vcs.mirror`, `vcs.remote`, `vcs.clone`, ...) and a chat flow with `plan.put` and
runner mode.
