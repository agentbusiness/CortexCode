# CortexCode local changes

The tree is upstream's at the commit in REVISION, with these left out (nothing inside a kept file
is changed):

- `.git`, `assets/`, `docs/`, `examples/`, `scripts/`, `docker/`, `dgl/` (example scripts),
  `start-server.*`, `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING.md`;
- the submodules `examples/server/frontend`, `thirdparty/libwebp`, `thirdparty/libwebm` and
  `thirdparty/cutlass` (WebP and WebM input/output are off: `SD_WEBP` and `SD_WEBM` default to
  off without them; CUTLASS kernels are off: `SD_CUDA_CUTLASS_PATH` is empty);
- in `ggml/`: `tests/`, `examples/`, `ci/`, `docs/`, `scripts/`, `requirements.txt`,
  `CONTRIBUTING.md` (none is built when ggml is not the top-level project).

The engine is built by `backend/build.rs` through `backend/native/CMakeLists.txt`; no native build
or runtime check was made when it was vendored.
