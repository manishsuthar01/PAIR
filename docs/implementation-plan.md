# PAIR implementation plan

**First Windows release.** A user selects OpenCode, chooses an installed Ollama model and clicks **Connect**. A fresh OpenCode session uses that model. The user can close PAIR, switch models after reopening it, and disconnect to restore their previous configuration. The UI shows that the change applies to the user's default for new sessions and identifies any observed overrides.

The user supplies the application, running inference engine and models. Model installation, intelligent routing, hardware monitoring and recommendations, shared memory, cloud accounts, skills management and advanced analytics stay in the future backlog.

## Delivery order

| Milestone | Implementation work | Exit check |
| --- | --- | --- |
| 1. Prove the integration | Run the [manual Windows experiment](opencode-ollama.md) with two local tags. Package a minimal Electron build with the selected SQLite dependency. | Reproduce selection, switch and restoration with attributable inference evidence. On clean Windows, the installed build opens, writes, closes and reopens its database. Record versions and blockers. |
| 2. Discover applications and models | Define the contracts below. Implement OpenCode and Ollama discovery plus lightweight fake application and provider adapters. Populate registries on startup and refresh. | Discovery makes no config changes. Contract tests distinguish a missing app, an unsupported version, an offline provider, an unloaded model and stale inventory. |
| 3. Make connections reversible | Build the headless engine, SQLite journal, backups, config editor and restart recovery. Run the same engine with OpenCode + Ollama, fake app + Ollama, and OpenCode + a local fake provider. | Connect, repeat, switch, disconnect, conflict and crash cases pass before UI work. Swapping either adapter requires only registration. |
| 4. Build the desktop workflow | Expose the tested engine through typed IPC. Show detected apps, eligible models by provider and exact tag, configuration scope and health. Provide Connect, Switch, Disconnect and Refresh. | A tester completes the workflow without typing endpoints or IDs. Offline, drifted and unverified selections have distinct explanations. |
| 5. Package and release the first pair | Test the Windows installer on clean and previously configured profiles. Include recovery instructions accessible after uninstall. | The installed build passes the [integration cases](opencode-ollama.md). Publish a small matrix of tested Windows, OpenCode, Ollama and adapter versions, model tags, result and limitations. |
| 6. Verify extensibility | Try OpenCode + LM Studio, then Cline + a proven provider. Establish each adapter's configuration and validation recipe. | OpenCode switches between real providers. Two applications hold independent selections and disconnect independently. |
| 7. Deliver essential bridging | Begin only when a real supported pair demonstrably requires protocol translation. Specify the required streaming, tool, cancellation and error semantics against that pair. | Real app inference, switch and restore pass. Test authenticated loopback access, port conflicts, bridge shutdown and restart before declaring support. |

## Architecture and adapter contracts

Use a TypeScript modular monolith. The Electron main process owns registries, adapters, SQLite, filesystem access and child processes. Acquire Electron's single-instance lock before opening the database for writes or recovering operations. The renderer loads bundled UI with `contextIsolation: true`, `sandbox: true` and `nodeIntegration: false`. Preload exposes one typed IPC method per user action. Main checks the sending window, top-level frame and trusted origin, validates the payload, then resolves IDs from its registries. Keep raw IPC, shell commands and caller-supplied filesystem paths outside the renderer API. Desktop management uses IPC throughout. [Electron security guidance](https://www.electronjs.org/docs/latest/tutorial/security)

Keep contracts, registries and the engine under `src/main/core`, product adapters under `src/main/adapters/{applications,providers}`, and SQLite, filesystem and process services under `src/main/infrastructure`. Main IPC handlers, preload and renderer have separate entry points. Share only IPC data types with the renderer. Create directories as their milestones need them.

The following are main-process contracts for the direct, single-config-file integration. A resource ID identifies a config resolved by trusted filesystem code. A null snapshot or replacement denotes an absent file. The app adapter owns file syntax and field ownership. The engine owns locks, backups and every write.

```ts
type App = { id: string; version: string; scope: string; resourceId: string }
type Provider = { id: string; endpoint: string; protocol: string }
type Model = { id: string; capabilities: readonly string[] }

interface ModelConnection {
  app: App
  provider: Provider
  model: Model
}

interface ConfigPlan {
  resourceId: string
  expectedHash: string | null
  replacement: Uint8Array | null
  ownedFields: readonly string[]
}

type ValidationResult =
  | { status: "verified"; sessionId: string; requestId: string;
      providerId: string; modelId: string; scope: string; checkedAt: string }
  | { status: "unverified" | "failed"; reason: string }

interface ProviderAdapter {
  id: string
  discover(): Promise<Provider[]>
  listModels(provider: Provider): Promise<Model[]>
}

interface ApplicationAdapter {
  id: string
  discover(): Promise<App[]>
  supports(target: ModelConnection): boolean
  plan(target: ModelConnection, current: Uint8Array | null): ConfigPlan
  restore(lastWrite: ConfigPlan, baseline: Uint8Array | null,
          current: Uint8Array | null): ConfigPlan | "conflict"
  validate(target: ModelConnection): Promise<ValidationResult>
}
```

Register adapters by ID. The engine passes provider endpoint, protocol, exact model ID and capabilities to the selected app adapter. Dispatch through these contracts for all pairs. For verification, the adapter must correlate the app session with local serving evidence; a request ID may be an adapter-generated correlation ID. The engine checks the returned provider, model and scope against the target before committing.

## Connection and operation lifecycle

Persist **configuration ownership** separately from observations. Each app and scope is either `disconnected` or `configured` with one committed target and its original backup. A pending switch keeps the previous committed target until the new one passes validation. Display pending or recovery status alongside that record.

| Operation | Successful transition | Retry or failure |
| --- | --- | --- |
| Connect | Disconnected → configured after verified inference | Same committed target rechecks drift and validation without a second backup. Failed first connect restores the prior file state. |
| Switch | Configured A → configured B after verified inference | Failure restores the immediate pre-switch state for A. Keep the original pre-PAIR backup through every switch. |
| Disconnect | Configured → disconnected after restoration or explicit release of ownership | Already disconnected is a no-op. Preserve external edits and surface overlapping changes for resolution. |

For each operation, persist `prepared → applied → checking → committed`; checking means inference for connect/switch and restoration checks for disconnect. A cancelled unapplied operation ends as `aborted`. After a write, failure goes through `rolling_back → rolled_back`. Ambiguous disk state enters `conflict` and blocks further writes to that resource until resolved. Resume the same operation ID after interruption. Commit the connection change and terminal journal state in one SQLite transaction. See the [write and recovery sequence](opencode-ollama.md).

Track provider reachability (reachable/offline/unknown), model presence (installed/unavailable/unknown), load state (loaded/unloaded/unknown), config drift (matches/drifted/unknown), and inference status (verified/unverified/failed) independently. Timestamp observations. Invalidate current verification on relevant config, binary or model changes and retain the last successful check for diagnosis.

## Runtime and release behavior

| Event | Expected behavior |
| --- | --- |
| PAIR closes or restarts | Direct connections continue. On startup recover the journal before accepting edits, then refresh discovery and drift. Stop only validation children or listeners PAIR owns. |
| Ollama stops, restarts or removes a model | Retain the mapping. Mark reachability or inventory stale after a failed probe. After restart, refresh before showing availability; mark a model unavailable only after a successful inventory confirms absence. |
| OpenCode closes, restarts or updates | Closing the CLI leaves the mapping intact. New sessions resolve their effective default. On version change, check adapter support and revalidate before reporting verified. |
| User changes OpenCode settings | Compare owned fields on refresh and before writes. Show drift and preserve the user's edit until resolved. |
| PAIR is uninstalled | Offer Disconnect first. Otherwise direct settings persist. Retain private recovery data and instructions for restoring the original file or merging owned fields after later edits. |
| A future bridge stops or its port is occupied | Mark dependent connections unavailable. Start an authenticated, PAIR-owned loopback listener before applying a bridged route. Verify listener identity on restart; surface bind failures and protect per-route credentials. |

Use unit tests for transitions and idempotency, shared contract tests for real and fake adapters, Windows config fixtures for filesystem behavior, and real installed applications for release evidence. Never stop externally managed applications or inference servers.
