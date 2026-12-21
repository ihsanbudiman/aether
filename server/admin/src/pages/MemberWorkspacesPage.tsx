import { useState, type FormEvent } from "react";
import { FolderClosed, Pencil, Plus, Search, Users } from "lucide-react";
import * as api from "../api";
import { MemberAccessModal } from "../components/MemberAccessModal";
import { Modal } from "../components/Modal";
import type { MemberAssignment, MemberState, Role } from "../types";

interface Props {
  state: MemberState;
  csrf: string;
  onRefresh: (toast?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function MemberWorkspacesPage({ state, csrf, onRefresh, onExpired }: Props) {
  const [query, setQuery] = useState("");
  const [editor, setEditor] = useState<
    { mode: "create" } | { mode: "edit"; workspace: MemberAssignment }
  >();
  const [accessTarget, setAccessTarget] = useState<MemberAssignment>();
  const [nameInput, setNameInput] = useState("");
  const [defaultRole, setDefaultRole] = useState<Role>("editor");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const ownedCount = state.workspaces.filter(w => w.is_admin).length;
  const search = query.trim().toLowerCase();
  const visible = state.workspaces.filter(w => {
    if (!search) return true;
    return w.name.toLowerCase().includes(search) || w.id.toLowerCase().includes(search);
  });

  function openCreate() {
    setNameInput("");
    setDefaultRole("editor");
    setError("");
    setEditor({ mode: "create" });
  }

  function openEdit(workspace: MemberAssignment) {
    setNameInput(workspace.name);
    setDefaultRole(workspace.default_role);
    setError("");
    setEditor({ mode: "edit", workspace });
  }

  async function handleSaveWorkspace(event: FormEvent) {
    event.preventDefault();
    if (!editor || busy) return;
    const trimmed = nameInput.trim();
    if (!trimmed) return;
    setBusy(true);
    setError("");
    try {
      if (editor.mode === "create") {
        await api.createMemberWorkspace(csrf, { name: trimmed, default_role: defaultRole });
        setEditor(undefined);
        await onRefresh(`Created workspace "${trimmed}".`);
      } else {
        await api.updateMemberWorkspace(csrf, editor.workspace.id, {
          name: trimmed,
          default_role: defaultRole,
        });
        setEditor(undefined);
        await onRefresh("Workspace updated.");
      }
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
          <h1>Workspaces</h1>
          <p className="page-subtitle">
            Collections you own or were invited to. Collection admins can invite people and manage
            access.
          </p>
        </div>
        <button type="button" className="btn btn-primary" onClick={openCreate}>
          <Plus size={16} aria-hidden />
          New workspace
        </button>
      </div>

      <div className="stats-strip">
        <div className="stat-card">
          <span className="stat-label">Visible workspaces</span>
          <strong className="stat-value">{state.workspaces.length}</strong>
        </div>
        <div className="stat-card">
          <span className="stat-label">Collection admin</span>
          <strong className="stat-value">{ownedCount}</strong>
        </div>
        <div className="stat-card">
          <span className="stat-label">Invited</span>
          <strong className="stat-value">{state.workspaces.length - ownedCount}</strong>
        </div>
      </div>

      <div className="toolbar">
        <label className="search-field">
          <Search size={15} aria-hidden />
          <input
            type="search"
            aria-label="Search workspaces"
            placeholder="Search workspaces…"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
        </label>
      </div>

      {!visible.length ? (
        <div className="empty-card" role="status">
          <FolderClosed size={28} aria-hidden />
          <h2>{query ? "No matching workspaces" : "No workspaces yet"}</h2>
          <p>
            {query
              ? "Try a different search term."
              : "Create your first collection so you and teammates can sync requests from Aether Desktop."}
          </p>
          {!query && (
            <button type="button" className="btn btn-primary" onClick={openCreate}>
              <Plus size={16} aria-hidden />
              New workspace
            </button>
          )}
        </div>
      ) : (
        <div className="card-list">
          {visible.map(workspace => (
            <div key={workspace.id} className="entity-card">
              <div className="entity-main">
                <div className="entity-title-row">
                  <strong>{workspace.name}</strong>
                  <span className="pill">
                    {workspace.role === "editor" ? "Editor" : "Viewer"}
                  </span>
                  <span className="pill">
                    Default: {workspace.default_role === "editor" ? "Editor" : "Viewer"}
                  </span>
                  {workspace.is_admin && <span className="pill pill-accent">Collection admin</span>}
                </div>
                <div className="entity-meta">
                  <span className="muted-text">
                    {workspace.is_admin
                      ? "You can rename this collection, change its default access, and invite members."
                      : "Read and sync access granted by this collection's admin."}
                  </span>
                </div>
              </div>
              {workspace.is_admin && (
                <div className="entity-actions">
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => setAccessTarget(workspace)}
                  >
                    <Users size={14} aria-hidden />
                    Access
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => openEdit(workspace)}
                  >
                    <Pencil size={14} aria-hidden />
                    Edit
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>
      )}

      {editor && (
        <Modal
          title={editor.mode === "create" ? "New workspace" : "Edit workspace"}
          busy={busy}
          onClose={() => setEditor(undefined)}
        >
          <form className="stack" onSubmit={handleSaveWorkspace}>
            <label className="field">
              <span className="field-label">Workspace name</span>
              <input
                type="text"
                required
                autoFocus
                maxLength={128}
                disabled={busy}
                value={nameInput}
                onChange={event => setNameInput(event.target.value)}
                placeholder="e.g. Payments API"
              />
            </label>
            <div className="field">
              <span className="field-label">Default access for invited members</span>
              <div className="segmented" role="group" aria-label="Default access">
                {(
                  [
                    { value: "viewer", label: "Viewer" },
                    { value: "editor", label: "Editor" },
                  ] as const
                ).map(opt => (
                  <button
                    key={opt.value}
                    type="button"
                    className={defaultRole === opt.value ? "seg-btn seg-active" : "seg-btn"}
                    aria-pressed={defaultRole === opt.value}
                    disabled={busy}
                    onClick={() => setDefaultRole(opt.value)}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
              <p className="hint">Applies to members invited without an explicit role.</p>
            </div>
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
                onClick={() => setEditor(undefined)}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={
                  busy ||
                  !nameInput.trim() ||
                  (editor.mode === "edit" &&
                    nameInput.trim() === editor.workspace.name &&
                    defaultRole === editor.workspace.default_role)
                }
              >
                {busy
                  ? "Saving…"
                  : editor.mode === "create"
                    ? "Create workspace"
                    : "Save changes"}
              </button>
            </div>
          </form>
        </Modal>
      )}

      {accessTarget && (
        <MemberAccessModal
          state={state}
          csrf={csrf}
          workspace={accessTarget}
          onClose={() => setAccessTarget(undefined)}
          onSaved={onRefresh}
          onExpired={onExpired}
        />
      )}
    </div>
  );
}
