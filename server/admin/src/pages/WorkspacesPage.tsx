import { useState, type FormEvent } from "react";
import { Archive, FolderClosed, Pencil, Plus, RotateCcw, Search, Users } from "lucide-react";
import * as api from "../api";
import { AccessModal } from "../components/AccessModal";
import { Modal } from "../components/Modal";
import type { AdminState, Role, Workspace } from "../types";

interface Props {
  state: AdminState;
  csrf: string;
  onRefresh: (toast?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function WorkspacesPage({ state, csrf, onRefresh, onExpired }: Props) {
  const [query, setQuery] = useState("");
  const [showArchived, setShowArchived] = useState(false);
  const [editor, setEditor] = useState<{ mode: "create" } | { mode: "rename"; workspace: Workspace }>();
  const [archiving, setArchiving] = useState<Workspace>();
  const [accessTarget, setAccessTarget] = useState<Workspace>();
  const [nameInput, setNameInput] = useState("");
  const [defaultRole, setDefaultRole] = useState<Role>("editor");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const activeCount = state.workspaces.filter(w => !w.archived).length;
  const archivedCount = state.workspaces.length - activeCount;

  const search = query.trim().toLowerCase();
  const visible = state.workspaces.filter(w => {
    if (!showArchived && w.archived) return false;
    if (!search) return true;
    return w.name.toLowerCase().includes(search) || w.id.toLowerCase().includes(search);
  });

  function openCreate() {
    setNameInput("");
    setDefaultRole("editor");
    setError("");
    setEditor({ mode: "create" });
  }

  function openEdit(workspace: Workspace) {
    setNameInput(workspace.name);
    setDefaultRole(workspace.default_role);
    setError("");
    setEditor({ mode: "rename", workspace });
  }

  async function handleSaveWorkspace(event: FormEvent) {
    event.preventDefault();
    if (!editor || busy) return;
    const trimmed = nameInput.trim();
    if (!trimmed) return;
    setBusy(true);
    setError("");
    try {
      const id = editor.mode === "rename" ? editor.workspace.id : undefined;
      await api.saveWorkspace(csrf, { id, name: trimmed, default_role: defaultRole });
      setEditor(undefined);
      await onRefresh(id ? "Workspace updated." : `Created workspace "${trimmed}".`);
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

  async function handleToggleArchive() {
    if (!archiving || busy) return;
    setBusy(true);
    setError("");
    try {
      const nextArchived = !archiving.archived;
      await api.saveWorkspace(csrf, {
        id: archiving.id,
        name: archiving.name,
        archived: nextArchived,
      });
      setArchiving(undefined);
      await onRefresh(nextArchived ? "Workspace archived." : "Workspace restored.");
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
            Shared spaces where teammates sync collections, environments, and request history.
          </p>
        </div>
        <button type="button" className="btn btn-primary" onClick={openCreate}>
          <Plus size={16} aria-hidden />
          New workspace
        </button>
      </div>

      <div className="stats-strip">
        <div className="stat-card">
          <span className="stat-label">Active workspaces</span>
          <strong className="stat-value">{activeCount}</strong>
        </div>
        <div className="stat-card">
          <span className="stat-label">Active members</span>
          <strong className="stat-value">
            {state.members.filter(m => !m.disabled).length}
          </strong>
        </div>
        <div className="stat-card">
          <span className="stat-label">Archived</span>
          <strong className="stat-value">{archivedCount}</strong>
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
        {archivedCount > 0 && (
          <button
            type="button"
            className={showArchived ? "btn btn-sm btn-selected" : "btn btn-sm"}
            onClick={() => setShowArchived(prev => !prev)}
          >
            {showArchived ? "Hide archived" : `Show archived (${archivedCount})`}
          </button>
        )}
      </div>

      {!visible.length ? (
        <div className="empty-card" role="status">
          <FolderClosed size={28} aria-hidden />
          <h2>{query ? "No matching workspaces" : "No workspaces yet"}</h2>
          <p>
            {query
              ? "Try a different search term."
              : "Create your first shared workspace so teammates can sync requests from Aether Desktop."}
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
          {visible.map(workspace => {
            const assigned = state.memberships
              .filter(m => m.workspace_id === workspace.id)
              .map(m => ({
                role: m.role,
                member: state.members.find(person => person.id === m.member_id),
              }));
            const owner = workspace.owner_id
              ? state.members.find(person => person.id === workspace.owner_id)
              : undefined;
            return (
              <div key={workspace.id} className="entity-card">
                <div className="entity-main">
                  <div className="entity-title-row">
                    <strong>{workspace.name}</strong>
                    <span className={workspace.archived ? "status-dot status-warn" : "status-dot status-ok"}>
                      {workspace.archived ? "Archived" : "Active"}
                    </span>
                    <span className="pill">
                      Default: {workspace.default_role === "editor" ? "Editor" : "Viewer"}
                    </span>
                  </div>
                  <div className="entity-meta">
                    <div className="pill-row">
                      <span className="pill" title={owner?.email ?? undefined}>
                        {owner ? owner.name : workspace.owner_id ? "Unknown owner" : "No owner"}
                        <span className="pill-meta">Owner</span>
                      </span>
                      {assigned.slice(0, 5).map(({ member, role }) => (
                        <span
                          key={member?.id ?? "unknown"}
                          className="pill"
                          title={member?.email ?? undefined}
                        >
                          {member?.name ?? "Unknown"}
                          <span className="pill-meta">
                            {(role ?? workspace.default_role) === "editor" ? "Editor" : "Viewer"}
                          </span>
                        </span>
                      ))}
                      {assigned.length > 5 && (
                        <span className="pill">+{assigned.length - 5} more</span>
                      )}
                    </div>
                    {!assigned.length && (
                      <span className="muted-text">No members assigned yet</span>
                    )}
                  </div>
                </div>

                <div className="entity-actions">
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={!state.members.some(m => !m.disabled)}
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
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    onClick={() => {
                      setError("");
                      setArchiving(workspace);
                    }}
                  >
                    {workspace.archived ? (
                      <>
                        <RotateCcw size={14} aria-hidden />
                        Restore
                      </>
                    ) : (
                      <>
                        <Archive size={14} aria-hidden />
                        Archive
                      </>
                    )}
                  </button>
                </div>
              </div>
            );
          })}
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
                  (editor.mode === "rename" &&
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

      {archiving && (
        <Modal
          title={archiving.archived ? "Restore workspace" : "Archive workspace"}
          busy={busy}
          onClose={() => setArchiving(undefined)}
        >
          <div className="stack">
            <p>
              {archiving.archived ? (
                <>
                  Restore <strong>{archiving.name}</strong> so assigned members can sync with it
                  again.
                </>
              ) : (
                <>
                  Archive <strong>{archiving.name}</strong>? Members will stop syncing with it, but
                  all saved requests and revision history stay intact.
                </>
              )}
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
                onClick={() => setArchiving(undefined)}
              >
                Cancel
              </button>
              <button
                type="button"
                className={archiving.archived ? "btn btn-primary" : "btn btn-danger"}
                disabled={busy}
                onClick={handleToggleArchive}
              >
                {busy
                  ? "Saving…"
                  : archiving.archived
                    ? "Restore workspace"
                    : "Archive workspace"}
              </button>
            </div>
          </div>
        </Modal>
      )}

      {accessTarget && (
        <AccessModal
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
