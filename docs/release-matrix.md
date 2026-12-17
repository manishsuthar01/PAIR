# PAIR Windows Verification & Release Matrix

## Tested Environment & Build Measurements

| Component | Version / Observation |
| --- | --- |
| Host OS | Windows (x86_64 MSVC) |
| Rust Toolchain | `rustc 1.100.1`, `cargo 1.100.1` |
| Desktop Shell | Tauri 2 (`pair-desktop`) + React 19 + TypeScript + Vite 6 |
| Storage | Bundled SQLite (`rusqlite 0.44.0`, WAL mode) |
| Release Artifacts | `pair-desktop.exe` (`14.93 MiB`), `PAIR_0.1.0_x64-setup.exe` (`4.15 MiB` NSIS), `PAIR_0.1.0_x64_en-US.msi` (`5.73 MiB` MSI) |

## Adapter & Integration Status

| Application | Provider | Tested Mode | Result | Notes |
| --- | --- | --- | --- | --- |
| Claude Code (`2.1.296`) | Local Mock Ollama (`127.0.0.1:11434`) | Real `claude.exe` isolated `-p --output-format json` probe against `PAIR_CLAUDE_CONFIG` | Verified | Real `/v1/messages` request & marker round-trip confirmed; exact config restore verified. |
| OpenCode | Ollama / LM Studio | Contract & JSONC preservation tests (`tests/engine_tests.rs`) | Pending real binary run | `opencode.exe` and real `ollama` binary are not installed on this dev machine yet. |
| Cline (`saoudrizwan.claude-dev`) | Ollama / LM Studio | Multi-app independence & provider switch contract test | Passed (contract) | Interactive VS Code session verification remains `unverified` by design. |
