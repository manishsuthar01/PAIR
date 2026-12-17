import { useCallback, useEffect, useState } from "react";
import { connectModel, disconnectApp, refreshState, resolveConflict } from "./api";
import type {
  AppInfo,
  ConflictResolution,
  ConnectionRecord,
  EngineSnapshot,
  ObservationRecord,
} from "./types";

export function App() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [selectedAppId, setSelectedAppId] = useState<string>("");
  const [selectedModelKey, setSelectedModelKey] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [banner, setBanner] = useState<{ kind: "ok" | "err"; text: string } | null>(null);

  const load = useCallback(async () => {
    setBusy(true);
    try {
      const data = await refreshState();
      setSnapshot(data);
      if (!selectedAppId && data.apps.length > 0) {
        setSelectedAppId(data.apps[0].id);
      }
      const localModels = data.models.filter((m) => m.local);
      if (!selectedModelKey && localModels.length > 0) {
        setSelectedModelKey(`${localModels[0].provider_id}::${localModels[0].id}`);
      }
    } catch (err) {
      setBanner({ kind: "err", text: String(err) });
    } finally {
      setBusy(false);
    }
  }, [selectedAppId, selectedModelKey]);

  useEffect(() => {
    void load();
  }, [load]);

  const selectedApp: AppInfo | undefined = snapshot?.apps.find((a) => a.id === selectedAppId);
  const connection: ConnectionRecord | undefined = snapshot?.connections.find(
    (c) => c.app_id === selectedAppId && c.scope === (selectedApp?.scope ?? "user")
  );
  const observation: ObservationRecord | undefined = snapshot?.observations.find(
    (o) => o.resource_id === connection?.resource_id
  );
  const hasConflict = Boolean(
    snapshot?.recent_journal.some(
      (j) => j.resource_id === connection?.resource_id && j.phase === "conflict"
    )
  );

  const handleConnect = async () => {
    if (!selectedApp || !selectedModelKey) return;
    const [providerId, ...rest] = selectedModelKey.split("::");
    const modelId = rest.join("::");
    setBusy(true);
    setBanner(null);
    try {
      const res = await connectModel(selectedApp.id, providerId, modelId);
      setBanner({ kind: "ok", text: res.message });
      await load();
    } catch (err) {
      setBanner({ kind: "err", text: String(err) });
      await load();
    } finally {
      setBusy(false);
    }
  };

  const handleDisconnect = async () => {
    if (!selectedApp) return;
    setBusy(true);
    setBanner(null);
    try {
      const res = await disconnectApp(selectedApp.id);
      setBanner({ kind: "ok", text: res.message });
      await load();
    } catch (err) {
      setBanner({ kind: "err", text: String(err) });
      await load();
    } finally {
      setBusy(false);
    }
  };

  const handleResolveConflict = async (resolution: ConflictResolution) => {
    if (!connection) return;
    setBusy(true);
    setBanner(null);
    try {
      await resolveConflict(connection.resource_id, resolution);
      setBanner({ kind: "ok", text: "Conflict resolved." });
      await load();
    } catch (err) {
      setBanner({ kind: "err", text: String(err) });
    } finally {
      setBusy(false);
    }
  };

  const isConfigured = connection?.status === "configured";

  return (
    <div className="shell">
      <header className="topbar">
        <div>
          <h1>PAIR</h1>
          <p className="subtitle">Connect local models safely with reversible configuration ownership</p>
        </div>
        <button className="btn secondary" onClick={() => void load()} disabled={busy}>
          {busy ? "Working..." : "Refresh"}
        </button>
      </header>

      {banner && (
        <div className={`banner ${banner.kind === "ok" ? "banner-ok" : "banner-err"}`}>
          {banner.text}
        </div>
      )}

      <main className="grid">
        <section className="card">
          <h2>1. Applications</h2>
          {snapshot?.apps.length === 0 && <p className="muted">No supported applications discovered.</p>}
          <div className="list">
            {snapshot?.apps.map((app) => {
              const appConn = snapshot.connections.find((c) => c.app_id === app.id);
              const active = app.id === selectedAppId;
              return (
                <button
                  key={`${app.id}:${app.scope}`}
                  className={`item ${active ? "item-active" : ""}`}
                  onClick={() => setSelectedAppId(app.id)}
                >
                  <div className="item-row">
                    <strong>{app.name}</strong>
                    <span className={`pill ${app.supported ? "pill-ok" : "pill-warn"}`}>
                      {app.supported ? `v${app.version}` : "Unsupported"}
                    </span>
                  </div>
                  <div className="meta">
                    Scope: <code>{app.scope}</code> · Status:{" "}
                    <code>{appConn?.status ?? "disconnected"}</code>
                  </div>
                  <div className="meta truncate">{app.config_path}</div>
                  {app.support_reason && <div className="warn-text">{app.support_reason}</div>}
                </button>
              );
            })}
          </div>
        </section>

        <section className="card">
          <h2>2. Providers &amp; Local Models</h2>
          <div className="providers">
            {snapshot?.providers.map((p) => (
              <div key={p.id} className="provider-chip">
                <span>{p.name}</span>
                <span className={`pill ${p.reachability === "reachable" ? "pill-ok" : "pill-err"}`}>
                  {p.reachability}
                </span>
                <code className="meta">{p.endpoint}</code>
              </div>
            ))}
          </div>

          <div className="list">
            {snapshot?.models.length === 0 && (
              <p className="muted">
                No models found. Ensure your local provider (e.g. Ollama) is running and has models installed.
              </p>
            )}
            {snapshot?.models.map((m) => {
              const key = `${m.provider_id}::${m.id}`;
              const active = key === selectedModelKey;
              return (
                <button
                  key={key}
                  className={`item ${active ? "item-active" : ""}`}
                  disabled={!m.local}
                  onClick={() => setSelectedModelKey(key)}
                >
                  <div className="item-row">
                    <code>{m.id}</code>
                    <div className="badges">
                      <span className={`pill ${m.local ? "pill-ok" : "pill-warn"}`}>
                        {m.local ? "local" : "cloud-excluded"}
                      </span>
                      <span className="pill">{m.loaded}</span>
                    </div>
                  </div>
                  <div className="meta">
                    Provider: {m.provider_id} · Capabilities: {m.capabilities.join(", ")}
                  </div>
                </button>
              );
            })}
          </div>
        </section>

        <section className="card full">
          <h2>3. Connection &amp; Recovery</h2>
          {selectedApp ? (
            <div className="status-box">
              <div className="status-grid">
                <div>
                  <span className="label">Selected App</span>
                  <div>
                    {selectedApp.name} ({selectedApp.scope} default for new sessions)
                  </div>
                </div>
                <div>
                  <span className="label">Current Ownership</span>
                  <div>
                    {isConfigured
                      ? `Configured → ${connection?.provider_id}/${connection?.model_id}`
                      : "Disconnected (user-owned)"}
                  </div>
                </div>
                <div>
                  <span className="label">Config Drift</span>
                  <div>{observation?.config_drift ?? "unknown"}</div>
                </div>
                <div>
                  <span className="label">Inference Verification</span>
                  <div>{observation?.inference_status ?? "unverified"}</div>
                </div>
              </div>

              {observation?.last_error && (
                <p className="warn-text">Note: {observation.last_error}</p>
              )}

              <div className="actions">
                <button
                  className="btn primary"
                  disabled={busy || !selectedApp.supported || !selectedModelKey || hasConflict}
                  onClick={() => void handleConnect()}
                >
                  {isConfigured ? "Switch Model" : "Connect"}
                </button>
                <button
                  className="btn secondary"
                  disabled={busy || !isConfigured || hasConflict}
                  onClick={() => void handleDisconnect()}
                >
                  Disconnect &amp; Restore
                </button>
              </div>

              {hasConflict && (
                <div className="conflict-box">
                  <strong>Conflict detected on {connection?.resource_id}</strong>
                  <p>
                    External edits or an interrupted write prevented automatic restoration. Choose how
                    to resolve without losing your settings:
                  </p>
                  <div className="actions">
                    <button
                      className="btn secondary"
                      disabled={busy}
                      onClick={() => void handleResolveConflict("keep_current_and_release")}
                    >
                      Keep Current File &amp; Release Ownership
                    </button>
                    <button
                      className="btn danger"
                      disabled={busy}
                      onClick={() => void handleResolveConflict("restore_baseline")}
                    >
                      Restore Pre-PAIR Baseline
                    </button>
                  </div>
                </div>
              )}
            </div>
          ) : (
            <p className="muted">Select an application above.</p>
          )}
        </section>

        <section className="card full">
          <h2>4. Operation Journal</h2>
          {snapshot?.recent_journal.length === 0 ? (
            <p className="muted">No recorded operations yet.</p>
          ) : (
            <div className="journal-list">
              {snapshot?.recent_journal.map((j) => (
                <div key={j.op_id} className="journal-row">
                  <div className="journal-main">
                    <span className="pill">{j.op_type}</span>
                    <strong>{j.app_id}</strong>
                    {j.target_model_id && (
                      <code>
                        {j.target_provider_id}/{j.target_model_id}
                      </code>
                    )}
                    <span
                      className={`pill ${
                        j.phase === "committed"
                          ? "pill-ok"
                          : j.phase === "conflict"
                          ? "pill-err"
                          : "pill-warn"
                      }`}
                    >
                      {j.phase}
                    </span>
                  </div>
                  <div className="meta">
                    {new Date(j.updated_at).toLocaleString()}
                    {j.error_message ? ` · ${j.error_message}` : ""}
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>
      </main>
    </div>
  );
}
