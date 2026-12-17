# First integration: OpenCode with Ollama

## Milestone 1 — establish the supported recipe

Use a disposable Windows profile, two installed local model tags and a known OpenCode executable. Record Windows, OpenCode and Ollama versions, the effective default in a fresh session, contributing config sources, and whether the user config originally existed. Repeat with an existing default and with no explicit default.

OpenCode documents native Ollama discovery. First test changing only the user-level `model` to the exact provider-qualified ID OpenCode exposes. Add provider settings only when required by the pinned build. Resolve JSON/JSONC paths, managed settings, environment overrides, project settings, agent defaults and session selection for that build. Report the scope actually tested. [OpenCode providers](https://opencode.ai/docs/providers/) · [Configuration locations](https://opencode.ai/docs/config/) · [Model selection](https://opencode.ai/docs/models/) · [Ollama integration guide](https://docs.ollama.com/integrations/opencode)

Apply A, run the verification below, switch to B, repeat, then restore the initial settings. Record sanitized input/output fixtures and evidence for both requests. For an initially unconfigured profile, check file absence and fresh-session behavior separately. Use disposable session data to exercise last-used-model and resumed-session behavior. If OpenCode chooses a different fallback after restoration, document it in the version matrix. Preserve user history.

## Discovery and preflight

| Check | Adapter behavior |
| --- | --- |
| OpenCode installation | Locate candidate installations and verify executable identity and version before use. Resolve a supported native executable behind a launcher when needed. Spawn by absolute path with fixed argument arrays, a bounded timeout and shell execution disabled. Treat an unsupported launcher as unsupported. |
| Ollama inventory | Probe the default loopback endpoint. Read exact installed tags from `GET /api/tags`, loaded models from `GET /api/ps`, and capabilities from `POST /api/show`. A failed running-model query yields unknown load state. Recheck stale results before applying. [Installed models](https://docs.ollama.com/api/tags) · [Running models](https://docs.ollama.com/api/ps) · [OpenCode discovery](https://opencode.ai/docs/providers/#ollama) |
| Compatibility | Require positive evidence of local inference and the completion, context and tool capabilities needed by the supported workflow. Exclude cloud-backed models. An unknown capability stays unknown until tested. |
| Config scope | Resolve and display the user default and owned fields. Honor only supported config paths. Reject malformed JSONC, ambiguous config sources or an unresolvable destination before writing. Leave higher-priority settings under user control. |

## Verify an application request

1. **Establish the boundary before prompting.** Inspect the effective selection and its sources without running user extensions. Use a private OpenCode process/server, disposable session state and an empty scratch project. Apply enforced network restrictions to the full validation path, including OpenCode children and Ollama upstream access. Permit only the required local endpoints and confirmed local model. Exclude cloud credentials, inherited proxies and unrelated local services. Never change a running user's server or its permissions to enable a probe. [OpenCode CLI and private server mode](https://opencode.ai/docs/cli/)
2. **Preserve selection semantics.** Carry the effective selection inputs for the tested scope into the isolated session. Disable global/project plugins, hooks, MCP servers, tools and auto-approval before startup; block writes outside scratch storage. Check that isolation has not removed a model-affecting override or supplied a replacement default. If these controls or equivalent selection cannot be demonstrated on the pinned build, skip the prompt and return **unverified**.
3. **Attribute one request.** Start a new CLI session without a model argument, environment model override added by PAIR, resumed session or interactive picker selection. Send a fixed short prompt with a unique correlation marker. Investigate structured CLI events and session metadata for that build. Correlate the session to a completed Ollama-side request that identifies the exact tag and endpoint, using a request ID or an instrumented local observation established in milestone 1. Distinguish concurrent requests and auxiliary calls. Timing, a plausible reply and a loaded-model list cannot establish attribution.
4. **Decide the result.** Return **verified** only when the observed OpenCode request and local serving evidence agree on the expected provider and model, with confinement intact. An observed wrong model or failed inference is **failed**. Missing attribution, uncertain containment or an unrepresentative test scope is **unverified**. Neither result commits a new mapping. Retain only sanitized IDs, scope, versions and timestamps. Prove the negative path with a cloud override that is blocked before any external inference.

## Configuration writes and recovery

1. **Lock and inspect.** Under the single-instance lock, serialize every operation by canonical config resource, including aliases and case variations. Check the resolved parent and existing file against supported roots; for a missing file resolve its nearest existing ancestor. Reject unverified junctions, symlinks or changes of identity. Capture the file's existence, exact bytes, permissions and hash.
2. **Persist before replacing.** Durably store the original pre-PAIR snapshot on first connect and the immediate before-image for each operation, including disconnect. Represent absence explicitly. Protect the backup directory, SQLite database and journal with current-user ACLs. Commit a durable prepared record referencing flushed snapshots, resource identity, operation ID, owned fields and expected before/after hashes. If persistence fails, leave the target untouched.
3. **Apply and check.** Build a JSONC-preserving edit in a sibling temporary file with protected permissions. Flush it, recheck identity, ACLs and source hash, then use the tested Windows replace/create primitive. For expected absence, require exclusive creation or a no-overwrite rename. Verify final bytes and permissions, advance the journal, then check inference or restoration. Atomic replacement protects a single replacement. A noncooperating external writer can still race the final check or overwrite the result. Preserve evidence and surface detected conflicts.
4. **Restore safely.** On failed connect or switch, reverse the attempted edit using its immediate before-image. On disconnect, use the original baseline. Restore exact bytes when untouched, merge only owned fields when unrelated edits exist, and stop for a user decision if an owned value changed. Remove a PAIR-created file only while its remaining contents are wholly PAIR-owned. Offer to keep the user's value and release ownership. Retire recovery data only after restoration or explicit resolution.
5. **Recover idempotently.** Before new operations, compare the actual resource with the pending operation's **immediate** before/after states, including absence. A before-match allows abort or completion of rollback; an after-match resumes the pending check or rollback according to its journal phase. If both match, resolve the no-op from the requested action and committed record. Any other state remains in conflict until reviewed. Never replay a stale replacement blindly.

## Windows integration cases

| Fixture or event | Passing observation |
| --- | --- |
| Existing JSONC with comments, another provider and restrictive ACLs | Connect changes only owned fields. Without intervening edits, disconnect restores exact bytes and permissions. |
| Missing, malformed, locked or read-only config | Missing-file connect and restore are reversible. Malformed input and rejected writes preserve the original and yield an actionable status. |
| Two PAIR launches, repeated clicks, case aliases or junction swaps | One writer operates per resolved resource. A changed or unsupported destination receives no write. |
| External edit before replace, after replace or during disconnect | Detect observable conflicts. Preserve unrelated edits, surface overlapping edits and exercise the documented residual race on Windows. |
| Process killed before/after replacement, during rollback or during recovery | Inject interruption at each durable boundary, including creation and deletion. Repeated startup converges or reports conflict with backups intact. |
| Project override, last-used model, global plugin or unsafe permissions | Fresh and resumed scopes are distinguished. No cloud request, tool execution or project edit occurs; insufficient isolation or evidence leaves verification unverified. |
| Similar tags, unrelated concurrent Ollama traffic, failed switch to B | Only the correlated request for the exact tag passes. Failed switch restores A and later disconnect still restores the original baseline. |
| Offline/restarted provider, removed model, updated OpenCode | The saved mapping persists while reachability, inventory, compatibility and validation status update independently. |

Use disposable fixtures for deterministic failures. Repeat the successful connect, switch and disconnect sequence with the installed Windows build and real applications before adding a passing entry to the [release matrix described in the roadmap](implementation-plan.md).
