import { useEffect, useState, type FormEvent } from "react";
import { KeyRound, Plus, Search, Trash2 } from "lucide-react";
import * as api from "../api";
import { CopyButton } from "../components/CopyButton";
import { Modal } from "../components/Modal";
import type { CreatedAccountKey, MemberAccountKey, MemberState } from "../types";
import { formatRelative, formatUtc, keyStatus, shortId } from "../utils";

const PRESETS: { days: number | null; label: string }[] = [
  { days: 7, label: "7 days" },
  { days: 30, label: "30 days" },
  { days: 90, label: "90 days" },
  { days: 365, label: "1 year" },
  { days: null, label: "No expiry" },
];

type StatusFilter = "all" | "active" | "inactive";

interface Props {
  state: MemberState;
  csrf: string;
  now: number;
  onRefresh: (toast?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function MemberKeysPage({ state, csrf, now, onRefresh, onExpired }: Props) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<StatusFilter>("all");
  const [creating, setCreating] = useState(false);
  const [revoking, setRevoking] = useState<MemberAccountKey>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const search = query.trim().toLowerCase();
  const rows = state.keys.filter(key => {
    const status = keyStatus(key, now);
    if (filter === "active" && status !== "active") return false;
    if (filter === "inactive" && status === "active") return false;
    if (!search) return true;
    return (
      key.id.toLowerCase().includes(search) ||
      (key.label ?? "").toLowerCase().includes(search) ||
      (key.kind === "session" ? "desktop session" : "api key").includes(search)
    );
  });

  async function handleRevoke() {
    if (!revoking || busy) return;
    setBusy(true);
    setError("");
    try {
      await api.revokeOwnKey(csrf, revoking.id);
      setRevoking(undefined);
      await onRefresh("API key revoked.");
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setError(msg);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>API keys</h1>
          <p className="page-subtitle">
            Personal API keys and desktop sessions for your account. Keys are shown once when
            created.
          </p>
        </div>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => setCreating(true)}
        >
          <Plus size={16} aria-hidden />
          Create API key
        </button>
      </div>

      <div className="toolbar toolbar-wrap">
        <label className="search-field">
          <Search size={15} aria-hidden />
          <input
            type="search"
            aria-label="Search API keys"
            placeholder="Search by label or key ID…"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
        </label>
        <div className="segmented" role="group" aria-label="Filter keys by status">
          {(
            [
              { id: "all", label: "All" },
              { id: "active", label: "Active" },
              { id: "inactive", label: "Inactive" },
            ] as const
          ).map(tab => (
            <button
              key={tab.id}
              type="button"
              className={filter === tab.id ? "seg-btn seg-active" : "seg-btn"}
              aria-pressed={filter === tab.id}
              onClick={() => setFilter(tab.id)}
            >
              {tab.label}
            </button>
          ))}
        </div>
      </div>

      {!rows.length ? (
        <div className="empty-card" role="status">
          <KeyRound size={28} aria-hidden />
          <h2>{query || filter !== "all" ? "No matching keys" : "No API keys yet"}</h2>
          <p>
            {query || filter !== "all"
              ? "Try clearing your search or status filter."
              : "Create a personal API key to connect Aether Desktop from another device."}
          </p>
          {!query && filter === "all" && (
            <button type="button" className="btn btn-primary" onClick={() => setCreating(true)}>
              <Plus size={16} aria-hidden />
              Create API key
            </button>
          )}
        </div>
      ) : (
        <div className="table-wrap">
          <table className="data-table" aria-label="API keys">
            <thead>
              <tr>
                <th scope="col">Label</th>
                <th scope="col">Type</th>
                <th scope="col">Key ID</th>
                <th scope="col">Status</th>
                <th scope="col">Expires</th>
                <th scope="col">Last used</th>
                <th scope="col" className="col-actions">
                  Actions
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map(key => {
                const status = keyStatus(key, now);
                return (
                  <tr key={key.id}>
                    <td data-label="Label">
                      <strong>{key.label || "—"}</strong>
                    </td>
                    <td data-label="Type">
                      <span className="pill">
                        {key.kind === "session" ? "Desktop session" : "API key"}
                      </span>
                    </td>
                    <td data-label="Key ID">
                      <span className="inline-mono">
                        <code title={key.id}>{shortId(key.id)}</code>
                        <CopyButton value={key.id} label="ID" variant="ghost" />
                      </span>
                    </td>
                    <td data-label="Status">
                      <span
                        className={
                          status === "active"
                            ? "status-dot status-ok"
                            : status === "revoked"
                              ? "status-dot status-danger"
                              : "status-dot status-muted"
                        }
                      >
                        {status === "active"
                          ? "Active"
                          : status === "revoked"
                            ? "Revoked"
                            : "Expired"}
                      </span>
                    </td>
                    <td
                      data-label="Expires"
                      title={key.expires_at === null ? "Does not expire" : formatUtc(key.expires_at)}
                    >
                      {key.expires_at === null
                        ? "Never"
                        : status === "active"
                          ? formatRelative(key.expires_at, now)
                          : formatUtc(key.expires_at)}
                    </td>
                    <td data-label="Last used" title={formatUtc(key.last_used_at ?? null)}>
                      {formatRelative(key.last_used_at ?? null, now)}
                    </td>
                    <td data-label="Actions" className="col-actions">
                      {status === "active" ? (
                        <button
                          type="button"
                          className="btn btn-sm btn-danger-ghost"
                          onClick={() => {
                            setError("");
                            setRevoking(key);
                          }}
                        >
                          <Trash2 size={14} aria-hidden />
                          Revoke
                        </button>
                      ) : (
                        <span className="muted-text">—</span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {creating && (
        <CreateOwnKeyModal
          state={state}
          csrf={csrf}
          now={now}
          onClose={issued => {
            setCreating(false);
            if (issued) void onRefresh("API key created.");
          }}
          onExpired={onExpired}
        />
      )}

      {revoking && (
        <Modal title="Revoke API key" busy={busy} onClose={() => setRevoking(undefined)}>
          <div className="stack">
            <p>
              Revoke key <code>{shortId(revoking.id)}</code>
              {revoking.label ? (
                <>
                  {" "}
                  (<strong>{revoking.label}</strong>)
                </>
              ) : null}
              ? It will stop working immediately and cannot be restored.
            </p>
            {error && (
              <p className="alert" role="alert">
                {error}
              </p>
            )}
            <div className="modal-footer">
              <button
                type="button"
                className="btn"
                disabled={busy}
                onClick={() => setRevoking(undefined)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={handleRevoke}
              >
                {busy ? "Revoking…" : "Revoke API key"}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </div>
  );
}

interface CreateProps {
  state: MemberState;
  csrf: string;
  now: number;
  onClose: (issued: boolean) => void;
  onExpired: (message: string) => Promise<void>;
}

function CreateOwnKeyModal({ state, csrf, now, onClose, onExpired }: CreateProps) {
  const [label, setLabel] = useState("");
  const [noExpiry, setNoExpiry] = useState(false);
  const [days, setDays] = useState("90");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [issued, setIssued] = useState<CreatedAccountKey>();

  const activeKeys = state.keys.filter(
    k => (k.kind ?? "api_key") !== "session" && keyStatus(k, now) === "active",
  );
  const parsedDays = Number(days);
  const validDays =
    noExpiry || (Number.isInteger(parsedDays) && parsedDays >= 1 && parsedDays <= 365);
  const blocked = activeKeys.length >= 2 || !validDays;
  const serverUrl = state.server.public_url || location.origin;

  useEffect(() => {
    if (!issued) return;
    const timer = window.setTimeout(() => onClose(true), 5 * 60_000);
    return () => window.clearTimeout(timer);
  }, [issued, onClose]);

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (busy || blocked) return;
    setBusy(true);
    setError("");
    try {
      const result = await api.createOwnKey(csrf, {
        label: label.trim() || undefined,
        days: noExpiry ? null : parsedDays,
      });
      setIssued(result);
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setError(msg);
    } finally {
      setBusy(false);
    }
  }

  if (issued) {
    const shareText = `Server URL: ${serverUrl}\nAPI Key: ${issued.key}`;
    return (
      <Modal
        title="API key ready"
        subtitle="Copy this key now. You won't see it again."
        onClose={() => onClose(true)}
      >
        <div className="stack">
          <div className="copy-field">
            <span className="field-label">Server URL</span>
            <div className="copy-row">
              <code>{serverUrl}</code>
              <CopyButton value={serverUrl} />
            </div>
          </div>
          <div className="copy-field">
            <span className="field-label">Personal API key</span>
            <div className="copy-row">
              <code className="secret-value">{issued.key}</code>
              <CopyButton value={issued.key} variant="primary" />
            </div>
          </div>
          <p className="callout callout-warn">
            This key is shown only once. Copy it now — this dialog clears automatically after 5
            minutes.
          </p>
          <div className="modal-footer">
            <CopyButton value={shareText} label="Copy both" copiedLabel="Copied both" />
            <button type="button" className="btn btn-primary" onClick={() => onClose(true)}>
              Done
            </button>
          </div>
        </div>
      </Modal>
    );
  }

  return (
    <Modal
      title="Create API key"
      subtitle="Create a personal API key for your own account."
      busy={busy}
      onClose={() => onClose(false)}
    >
      <form className="stack" onSubmit={handleSubmit}>
        <label className="field">
          <span className="field-label">Label (optional)</span>
          <input
            type="text"
            autoFocus
            maxLength={128}
            disabled={busy}
            value={label}
            onChange={event => setLabel(event.target.value)}
            placeholder="e.g. Laptop"
          />
        </label>

        {activeKeys.length >= 2 && (
          <p className="callout callout-danger">
            You already have two active API keys. Revoke one before creating another.
          </p>
        )}
        {activeKeys.length === 1 && (
          <p className="callout callout-warn">
            Your existing key will remain valid for 15 minutes during handover so you can switch
            without interruption.
          </p>
        )}

        <div className="field">
          <span className="field-label">Lifetime</span>
          <div className="preset-row">
            {PRESETS.map(preset => {
              const selected =
                preset.days === null ? noExpiry : !noExpiry && parsedDays === preset.days;
              return (
                <button
                  key={preset.label}
                  type="button"
                  className={selected ? "btn btn-sm btn-selected" : "btn btn-sm"}
                  aria-pressed={selected}
                  disabled={busy}
                  onClick={() => {
                    if (preset.days === null) {
                      setNoExpiry(true);
                    } else {
                      setNoExpiry(false);
                      setDays(String(preset.days));
                    }
                  }}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
          <label className="inline-days">
            <span>Custom days (1–365)</span>
            <input
              type="number"
              required={!noExpiry}
              min={1}
              max={365}
              step={1}
              disabled={busy}
              placeholder="No expiry"
              value={noExpiry ? "" : days}
              onChange={event => {
                const value = event.target.value;
                if (!value) {
                  setNoExpiry(true);
                  setDays("");
                } else {
                  setNoExpiry(false);
                  setDays(value);
                }
              }}
            />
          </label>
          {noExpiry ? (
            <p className="hint">Never expires. You can revoke this key anytime.</p>
          ) : (
            validDays && (
              <p className="hint">Expires around {formatUtc(now + parsedDays * 86400)}</p>
            )
          )}
        </div>

        {error && (
          <p className="alert" role="alert">
            {error}
          </p>
        )}

        <div className="modal-footer">
          <button type="button" className="btn" disabled={busy} onClick={() => onClose(false)}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={busy || blocked}>
            {busy ? "Creating…" : "Create API key"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
