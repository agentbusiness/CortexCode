# Pictures (`image`)

Pictures made and changed on this computer, beside the language model: a person asks for a hero
picture, sees four variants appear in the conversation as they are made, keeps one (saved into the
project with its sizes for phones and its alternative text), asks for more like it, or marks a
region and says what should change there. Contract: `image@1`
(`protocol/src/contracts/image.rs`). Design: `docs/BUILDER-PLAN.md` section 9.

Rules it keeps: the graph is the only record (pictures, their versions, the project's style
references and the checked model files are nodes; each finished job goes to stream `image.jobs`); a
picture's bytes are files under `<home>/pictures/`; the model weights live in the models folder
every Cortex app shares (`~/.cortex-models`, `docs/SHARED-MODELS.md`), downloaded on first use,
one copy per computer. One thread owns the engine and takes jobs one at a time from a channel, so
the picture model is never loaded twice; jobs' states are watches written by the task that runs
each, listed by one task fed by a channel: no lock.

| Path | What |
|---|---|
| `plugin.toml` | identity, build command and output (the engine libraries in `sd/`), provides / publishes / uses, the UI package, `data/` |
| `backend/` | Cargo workspace (depends on `cc-protocol`, `cc-lang-kit`, `cortex-shared-models`, `cortex-stats-kit` by path), binary `cc-image`: category `image`, contract `image@1` |
| `backend/vendor/stable-diffusion.cpp` | the engine at the commit in `backend/vendor/REVISION` (what was left out: `PATCHES.md`) |
| `backend/native/` | the CMake project that builds it into one shared library per graphics backend, and `shim.c`, its flat C layer (`ccsd_*`) |
| `backend/build.rs` | runs that CMake project for each backend and copies the libraries into `target/<profile>/sd/` |
| `data/models.toml` | the picture models, the helper models, the named sizes, the memory kept free: data, read again for every job |
| `data/skills/` | `image-assets` and `applies.toml` |
| `ui/entry/` | `chat.entry.image@1` |

## Backend modules (`backend/src/`)

| File | What |
|---|---|
| `main.rs` | hello (`provides`, `commands`), the probe, project deletion |
| `service.rs` | `Core`: dispatch; the jobs (make, change, cut out, enlarge, trace), save, icons, the records |
| `engine/mod.rs` | the `Engine` trait (load, generate, upscale, release, stop) and its types, so an MLX engine can be added beside |
| `engine/sdcpp.rs` | stable-diffusion.cpp as an `Engine`: the library opened at run time, options as key-value pairs, progress and preview callbacks, stop |
| `worker.rs` | the engine thread: one job at a time, the model released after `idle_release_s` (300) without a job |
| `room.rs` | room beside the language model: whole, staged, or the language model's idle conversations rested (`model.hibernate`) |
| `catalog.rs` | `models.toml`, and which model this machine runs |
| `install.rs` | a model's files into the shared models folder: the download lock, resume, SHA-256, the `ModelFile` record |
| `prompting.rs` | the prompt: the model's text, the size's hint, the project's style line (`design.styles.read`) |
| `pixels.rs` | pictures as files and pixels: PNG, JPEG, WebP, ICO, resizing, a region cut and pasted back through a soft mask, the sheet |
| `cutout.rs` | cut-outs: BiRefNet lite as ONNX on the processor (`ort`) |
| `vector.rs` | tracing as SVG (`vtracer`) |
| `project.rs` | where a project keeps pictures, the files a kept picture becomes, the icon set |
| `credentials.rs` | content credentials (C2PA) on every picture made or changed |
| `jobs.rs` | the running jobs and `image.progress` |
| `lend.rs` | a member makes the pictures when this computer cannot: the job's files sent (`mesh.file.send`), the member's job read every 700 ms, its pictures read back and recorded here |
| `store.rs`, `graph.rs` | the records in the graph (`memory.graph.*`) and the jobs stream |
| `frame.rs`, `skills.rs` | calls through the frame; `image.skills` / `image.skill` |

## Methods

| Method | What it does |
|---|---|
| `image.generate.run` | `{prompt, size?, count?, references?, seed?, project_id?, session_id?, wait?}` -> `Job`. `size`: `square`, `wide`, `tall`, `banner`, `icon`; `count` 1 to 4. The project's style line and up to 3 of its reference pictures are added |
| `image.edit.run` | `{path, instruction, region?, mask_path?, mask_png?, references?, project_id?, session_id?, wait?}` -> `Job`. `path` is a picture key or a file; `region` `{x, y, w, h}` as fractions; a mask (a file, or base64 PNG from the window) changes only its white part. The result is a new version (`EDIT_OF`) |
| `image.cutout.run`, `image.upscale.run`, `image.vector.run` | `{path, project_id?, session_id?, wait?}` -> `Job`: the subject on a transparent ground; four times larger (Real-ESRGAN through the engine's upscaler); traced as SVG |
| `image.job.get` / `image.job.stop` | `{job_id}` -> `Job` |
| `image.save` | `{path, project_id, name_hint, alt}` -> `{picture, files, html, undoable}`: WebP at its size and 640, 1024, 1600 wide (smaller only), where the project's layout keeps pictures; the picture is kept, and one of the project's first three kept pictures becomes a style reference. The files are saved as one undoable step (`tools.save.many {workspace, files: [{path, content_base64}], author: "host", detail}`); only a tools plugin that answers `unknown_method` leaves them to be written directly (`undoable: false`); any other failure saves nothing |
| `image.icons.run` | `{path, project_id}` -> `{files, head, note, undoable}`: favicon.ico (16, 32, 48), apple-touch-icon (180), 192 and 512 icons with a maskable one and a web manifest, a 1200x630 social preview; a Next.js `app/` gets its file conventions and no head lines; saved as one undoable step like `image.save` |
| `image.list` / `image.get` | `{project_id?, session_id?}` -> `{pictures}`; `{key}` -> `{picture, versions}` (oldest first) |
| `image.read` | `{path, size?}` -> `{mime, data, width, height}`: a picture of this plugin as base64 (`preview`: JPEG at most 512 pixels) |
| `image.version.restore` | `{key}` -> `Picture`: that version brought back as the newest |
| `image.reference.edit` | `{key, reference}` -> `Picture` |
| `image.machine.get` | `{}` -> `{can_make, model, can_edit, installed, download_bytes, loaded, backend, reason?}` |
| `image.skills` / `image.skill` | the skills carrier (`skill://image/<name>`) |

`Job`: `{job_id, kind, state, stage, step, of, note, items: [{index, preview_path?, path?,
picture?, width, height, done}], model, prompt, sheet_path?, error?, started_ms, ended_ms?}`.
Events: `image.progress` (`{job_id, stage, step, of, index?, preview_path?, note, state}`) and
`image.changed` (`{key, kind, project_id?, session_id?}`).

## The engine and memory

- **Engine**: stable-diffusion.cpp, vendored and linked into `libccsd-<backend>` (Metal on macOS;
  CUDA and Vulkan on Linux, the first that loads wins). A machine whose graphics driver does not
  load, or that has no graphics processor, makes no pictures: `image.machine.get` says so in plain
  words, the `image` tool is not offered, and the entry says so.
- **Model**: the first in `models.toml` whose `min_memory_bytes` the machine's graphics memory
  reaches: FLUX.2 klein 4B (makes and changes, takes reference pictures), else Z-Image Turbo (makes
  only). The memory numbers there are estimates until measured (`memory_verified`).
- **Memory, per job**: the picture model runs whole when its peak fits beside what the language
  model holds now (`model.info`, `model.slots`); staged (`run_once`: the prompt is encoded and the
  encoder freed, then the picture is made, then it is decoded in tiles) when only one stage fits;
  else the language model's idle conversations are rested (`model.hibernate`, "Making room:
  resting the language model") and the room measured again. A rested conversation comes back by
  itself on its next request. The language model's weights are never pushed out.
- **Stop** works at every step: the download, the room, between pictures, and inside the engine's
  sampling (`sd_cancel_generation`).
- **A member's picture model** (`lend.rs`, 2026-11-30, standard change): when `image.machine.get`
  says `can_make: false` here and a reachable member's card lists a model tagged `image` (the mesh
  adds it from that member's `image.machine.get`), `image.generate.run`, `image.edit.run` and an
  `image.upscale.run` this computer's engine cannot run go to that member (the nearest first), under
  the member's `mesh.lend` switch. The job shows here as any other, its note says "Made on
  <computer>", the picture to change and its brushed mask travel first as streams, the pictures come
  back one per `image.read` and are recorded, signed and kept here. Cut-outs and tracing run on the
  processor and stay here. The member gets the prompt with this project's style line already in it;
  the project's style reference pictures do not travel.

## Build

```sh
cd backend && cargo build --release
cortex-pack build plugins/image --install
```

`build.rs` needs CMake (and Ninja when present); on Linux the CUDA toolkit (`nvcc`) and/or the
Vulkan shader compiler (`glslc`); `CCSD_BACKENDS=metal|cuda|vulkan|none` overrides the choice.
Nothing is downloaded while building. ONNX Runtime (the cut-outs' runtime) is opened at run time
from `ort/` beside the executable (`ort` with `load-dynamic`), shipped as an asset like the engine
libraries: `build.rs` copies it from `backend/vendor/onnxruntime/<target triple>/lib/` (unpack
Microsoft's `onnxruntime` release archive for the platform there, version 1.22 or newer; the
library is not in the repository) or from the folder `CC_ORT_LIB_DIR` names. Without it the plugin
builds with a warning and a cut-out says its runtime is missing.

The probe loads every engine library shipped (on a machine without the driver it passes and says
pictures are off), parses `models.toml`, writes, reads, cuts, pastes and encodes a picture in the
picture folder, and lists the skills.

## Wiring outside this folder

1. `protocol/src/contracts/mod.rs`: `("image", "image@1")` in `CATEGORIES` and the `image` feature
   (in place).
2. `protocol/src/contracts/skills.rs`, `CARRIERS`: `("image@1", "skills")`, so the catalog lists
   `image.skills` and reads `skill://image/<name>` with `image.skill`.
3. `plugins/tools/backend/src/image.rs`, `schemas.rs` (`image_spec`, `with_image_tool`),
   `exec.rs` and `service.rs` (`tools.schemas`): the model's `image` tool (in place).
4. The chat flow writes a `chat.entry.image@1` entry (kind `image`) from an `image` tool result's
   `display.image` (`{job_id, kind, prompt, size, count, project_id, edit_of, pictures}`).
5. `docs/GRAPH-MODEL.md`, "Pictures": the records in the head of `backend/src/store.rs`.
