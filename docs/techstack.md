# PAIR technology stack

**Preferred stack for evaluation:** Rust, Tauri 2, React, TypeScript, Vite and SQLite. PAIR is a Windows-first, open-source application for connecting existing AI apps to local models. The deciding test is whether a user can connect OpenCode, switch its Ollama model and restore the previous configuration reliably on Windows.

## Why try Rust

PAIR shares a machine with memory-intensive inference workloads. A native core and the Windows system webview give us a reason to investigate a smaller desktop footprint. Measure startup and idle memory for the whole installed app, including WebView2. Model inference speed belongs to the provider.

Rust's ownership and borrowing rules give safe Rust compile-time protection against memory errors and data races. That is valuable in an engine that manages files, child processes and concurrent requests. Filesystem races and crash recovery still need explicit design and Windows tests. Rust also gives the maintainer a concrete way to learn systems programming while building the UI in familiar tools.

## Proposed architecture

| Layer | Technology and responsibility |
| --- | --- |
| Desktop UI | React + TypeScript, built with Vite. Display discovered apps, models, connection state and recovery actions. |
| Desktop shell | Tauri 2 hosts the window and exposes typed frontend wrappers around narrow IPC commands such as refresh, connect and disconnect. Validate inputs in Rust and restrict commands to the bundled UI through the app manifest and window capabilities. [Tauri capabilities](https://v2.tauri.app/security/capabilities/) |
| Connectivity engine | An independent Rust library owns the registries, connection lifecycle and recovery. Define Rust traits for application and provider adapters. Keep filesystem access, process execution, provider HTTP and persistence inside this library. It can run headless in tests and later serve a CLI or background service. |
| Storage | SQLite stores mappings and the durable operation journal. Private per-user files preserve original configuration bytes. Keep existing backup ordering, conflict detection and rollback requirements. |

Ship one modular monolith. In a direct connection, OpenCode sends inference requests to Ollama and continues working after PAIR exits. Add a protocol bridge only when a supported pair requires translation.

**Candidate Rust crates.** Introduce each dependency when a milestone needs it.

| Crate | Use in PAIR |
| --- | --- |
| `reqwest`, `serde` | Query local providers and deserialize their model inventories. |
| `tokio` | Run asynchronous discovery, timeouts and cancellation. |
| `rusqlite` | Persist connection state and journal transactions. |
| `thiserror`, `tracing` | Distinguish actionable failure types and record structured diagnostics with credentials and config contents excluded. |
| `windows` | Access native file replacement, permissions or process APIs where the standard library is insufficient. |
| `axum` | Host a future protocol bridge if milestone 7 establishes a need. |

## Alternatives for PAIR

| Decision factor | Rust + Tauri 2 | Go + Wails | TypeScript + Electron |
| --- | --- | --- | --- |
| Resource use | Native core and system webview. Measure WebView2 children as well as the Rust process. | Native Go core and system webview. Include garbage-collected heap and webview processes in measurements. | Ships Chromium and Node.js. Measure the main, renderer and helper processes together. |
| Windows and packaging | MSI or NSIS installer. Choose how to supply WebView2 on a clean machine. | Windows packaging also handles WebView2; NSIS is an available installer path. | Bundled browser runtime gives a consistent renderer. Verify the packaged SQLite binding against the chosen Electron build. |
| Config editing | Rust can preserve bytes and call native Windows APIs. Prove the JSONC editor preserves comments, formatting and unrelated settings. | Go's filesystem and process APIs fit the engine. A lossless JSONC editor and Windows replacement tests are still needed. | Existing TypeScript JSONC tooling is a practical starting point. Node filesystem operations need the same Windows recovery tests. |
| Security boundary | Grant narrow Tauri commands to the intended window; resolve resources and enforce policy in Rust. | Bind only the required Go methods; validate every frontend request in Go. | Use sandboxed renderers, context isolation, restricted preload APIs and IPC sender validation. |
| Development effort | Steepest initial learning investment here. Ownership, traits and native integration align with the maintainer's goals. | Also a new language for the maintainer. Goroutines and standard networking libraries suit concurrent provider work. | Shortest path using existing TypeScript experience. Retain as the fallback if the Rust experiment exposes a delivery blocker. |

Packaging references: [Tauri Windows installer](https://v2.tauri.app/distribute/windows-installer/) · [Wails Windows packaging](https://wails.io/guides/build/windows/) · [Electron process model](https://www.electronjs.org/docs/latest/tutorial/process-model) · [Electron security](https://www.electronjs.org/docs/latest/tutorial/security)

## Milestone 1 decision

Run the existing [OpenCode–Ollama experiment](opencode-ollama.md) in a disposable Windows profile. Use a small Rust discovery executable for the first coding exercise and a minimal Tauri window for the packaging check. The production UI comes later.

| Check | Evidence to record |
| --- | --- |
| Ollama discovery | A proposed `pair models` command lists exact local tags from `/api/tags`, identifies loaded models from `/api/ps`, and distinguishes an empty inventory from an offline server. Example output: `qwen2.5-coder:7b  Available` and `llama3.1:8b  Loaded`. |
| OpenCode execution | Start the verified executable by absolute path with fixed arguments and bounded execution. Verify fresh-session inference for A and B using the integration plan's containment and serving-evidence checks. An unattributed response leaves the check open. |
| Config restoration | Exercise existing JSONC, an absent file and an external edit. Preserve comments, unrelated settings and permissions. Restore original bytes when untouched; preserve later user edits on disconnect. |
| SQLite persistence | From the packaged build, commit a test mapping and journal entry, close the app, reopen it and read both back. Verify an interrupted transaction leaves a consistent state. |
| Windows installer | Install and launch on a clean Windows profile without development tools. Test the chosen installer strategy with WebView2 present and missing; record any download or offline prerequisite. |
| Startup and idle memory | On the target machine, agree on acceptable budgets before measuring. Time process launch to an interactive window. Record cold and repeated warm launches and the median idle private working set across PAIR and its WebView2 children after discovery settles. Record hardware, Windows/WebView2 versions and model load state. Account for Ollama separately. |

**Adoption rule.** When the functional checks pass and measured overhead fits the agreed budgets, update the [implementation plan](implementation-plan.md) and [first integration specification](opencode-ollama.md) to use Rust traits, Tauri IPC and Windows packaging. Preserve all seven milestones and their acceptance criteria. The feasibility result is currently pending.

## Learn Rust through the build

1. Model provider responses and errors with structs, enums, borrowing, `Option` and `Result`.
2. Build the read-only `pair models` exercise. Learn HTTP, Serde and async I/O against real Ollama responses.
3. Discover OpenCode and read its version. Practice path handling, environment inspection and bounded child processes.
4. Design the adapter traits and headless engine. Use fake adapters to exercise connect, switch and failure behavior.
5. Implement persistence and recovery. Explain what survives a crash at each file and database write.
6. Connect the tested engine to React through Tauri commands.
7. Release small working versions publicly. Publish reproducible integration results, explain engineering decisions and give contributors a tested example for adding an adapter.

Use AI to explain compiler errors, review designs and find race conditions or overlooked tests. Sketch the traits and attempt the core logic first. Merge a configuration or recovery change when you can explain its invariants and reproduce its failure cases. UI boilerplate and repetitive test fixtures are good places for more extensive assistance.
