import { useState, type FormEvent } from "react";
import {
  FolderKey,
  KeyRound,
  Pencil,
  Plus,
  Search,
  UserCheck,
  UserMinus,
  Users,
} from "lucide-react";
import * as api from "../api";
import { AccessModal } from "../components/AccessModal";
import { KeyModal } from "../components/KeyModal";
import { Modal } from "../components/Modal";
import type { AccessUpdate, AdminState, Member, Role } from "../types";
import { formatRelative, formatUtc, keyStatus } from "../utils";

type RoleChoice = "" | Role;

interface Props {
  state: AdminState;
  csrf: string;
  now: number;
  onRefresh: (toast?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function MembersPage({ state, csrf, now, onRefresh, onExpired }: Props) {
  const [query, setQuery] = useState("");
  const [showDisabled, setShowDisabled] = useState(false);
  const [adding, setAdding] = useState(false);
  const [renaming, setRenaming] = useState<Member>();
  const [toggling, setToggling] = useState<Member>();
  const [accessTarget, setAccessTarget] = useState<Member>();
  const [keyTarget, setKeyTarget] = useState<Member>();
  const [nameInput, setNameInput] = useState("");
  const [initialRoles, setInitialRoles] = useState<Record<string, RoleChoice>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const activeWorkspaces = state.workspaces.filter(w => !w.archived);
  const disabledCount = state.members.filter(m => m.disabled).length;
  const search = query.trim().toLowerCase();

  const visible = state.members.filter(m => {
    if (!showDisabled && m.disabled) return false;
    if (!search) return true;
    return m.name.toLowerCase().includes(search) || m.id.toLowerCase().includes(search);
  });

  function openAdd() {
    setNameInput("");
    setInitialRoles({});
    setError("");
    setAdding(true);
  }

  async function handleAddMember(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const trimmed = nameInput.trim();
    if (!trimmed) return;
    setBusy(true);
    setError("");
    try {
      const created = await api.saveMember(csrf, { name: trimmed });
      const updates: AccessUpdate[] = Object.entries(initialRoles)
        .filter(([, role]) => role !== "")
        .map(([workspace_id, role]) => ({
          member_id: created.id,
          workspace_id,
          role: role as Role,
        }));
      if (updates.length) {
        await api.updateAccess(csrf, updates);
      }
      setAdding(false);
      await onRefresh(`Added member "${trimmed}".`);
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

  async function handleRename(event: FormEvent) {
    event.preventDefault();
    if (!renaming || busy) return;
    const trimmed = nameInput.trim();
    if (!trimmed) return;
    setBusy(true);
    setError("");
    try {
      await api.saveMember(csrf, { id: renaming.id, name: trimmed });
      setRenaming(undefined);
      await onRefresh("Member renamed.");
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

  async function handleToggleDisable() {
    if (!toggling || busy) return;
    setBusy(true);
    setError("");
    try {
      const nextDisabled = !toggling.disabled;
      await api.saveMember(csrf, {
        id: toggling.id,
        name: toggling.name,
        disabled: nextDisabled,
      });
      setToggling(undefined);
      await onRefresh(nextDisabled ? "Member disabled and keys revoked." : "Member enabled.");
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
          <h1>Members</h1>
          <p className="page-subtitle">
            People who connect to this server from Aether Desktop with a personal API key.
          </p>
        </div>
        <button type="button" className="btn btn-primary" onClick={openAdd}>
          <Plus size={16} aria-hidden />
          Add member
        </button>
      </div>

      <div className="toolbar">
        <label className="search-field">
          <Search size={15} aria-hidden />
          <input
            type="search"
            aria-label="Search members"
            placeholder="Search members…"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
        </label>
        {disabledCount > 0 && (
          <button
            type="button"
            className={showDisabled ? "btn btn-sm btn-selected" : "btn btn-sm"}
            onClick={() => setShowDisabled(prev => !prev)}
          >
            {showDisabled ? "Hide disabled" : `Show disabled (${disabledCount})`}
          </button>
        )}
      </div>

      {!visible.length ? (
        <div className="empty-card" role="status">
          <Users size={28} aria-hidden />
          <h2>{query ? "No matching members" : "No members yet"}</h2>
          <p>
            {query
              ? "Try a different search term."
              : "Add a team member, assign workspace roles, and issue their personal API key."}
          </p>
          {!query && (
            <button type="button" className="btn btn-primary" onClick={openAdd}>
              <Plus size={16} aria-hidden />
              Add member
            </button>
          )}
        </div>
      ) : (
        <div className="card-list">
          {visible.map(member => {
            const roles = state.memberships
              .filter(m => m.member_id === member.id)
              .map(m => ({
                role: m.role,
                workspace: state.workspaces.find(w => w.id === m.workspace_id),
              }));
            const memberKeys = state.keys.filter(k => k.member_id === member.id);
            const activeKeys = memberKeys.filter(k => keyStatus(k, now) === "active");
            const lastUsed = memberKeys.reduce(
              (latest, key) => Math.max(latest, key.last_used_at ?? 0),
              0,
            );
            return (
              <div key={member.id} className="entity-card">
                <div className="entity-main">
                  <div className="entity-title-row">
                    <strong>{member.name}</strong>
                    {member.disabled ? (
                      <span className="status-dot status-danger">Disabled</span>
                    ) : activeKeys.length > 0 ? (
                      <span className="status-dot status-ok">
                        {activeKeys.length === 1 ? "1 active key" : `${activeKeys.length} active keys`}
                      </span>
                    ) : (
                      <span className="status-dot status-muted">No active key</span>
                    )}
                    {lastUsed > 0 && (
                      <span className="muted-text" title={formatUtc(lastUsed)}>
                        · Last seen {formatRelative(lastUsed, now)}
                      </span>
                    )}
                  </div>
                  <div className="entity-meta">
                    {roles.length ? (
                      <div className="pill-row">
                        {roles.map(({ workspace, role }) => (
                          <span key={workspace?.id ?? role} className="pill">
                            {workspace?.name ?? "Workspace"}
                            {workspace?.archived && " (archived)"}
                            <span className="pill-meta">
                              {role === "editor" ? "Editor" : "Viewer"}
                            </span>
                          </span>
                        ))}
                      </div>
                    ) : (
                      <span className="muted-text">No workspace access</span>
                    )}
                  </div>
                </div>

                <div className="entity-actions">
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={!activeWorkspaces.length}
                    onClick={() => setAccessTarget(member)}
                  >
                    <FolderKey size={14} aria-hidden />
                    Access
                  </button>
                  {!member.disabled && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={activeKeys.length >= 2}
                      onClick={() => setKeyTarget(member)}
                    >
                      <KeyRound size={14} aria-hidden />
                      {activeKeys.length ? "Replace key" : "Issue key"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    onClick={() => {
                      setNameInput(member.name);
                      setError("");
                      setRenaming(member);
                    }}
                  >
                    <Pencil size={14} aria-hidden />
                    Rename
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    onClick={() => {
                      setError("");
                      setToggling(member);
                    }}
                  >
                    {member.disabled ? (
                      <>
                        <UserCheck size={14} aria-hidden />
                        Enable
                      </>
                    ) : (
                      <>
                        <UserMinus size={14} aria-hidden />
                        Disable
                      </>
                    )}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {adding && (
        <Modal
          title="Add member"
          subtitle="Create a team member and optionally assign their workspace roles now."
          wide={activeWorkspaces.length > 0}
          busy={busy}
          onClose={() => setAdding(false)}
        >
          <form className="stack" onSubmit={handleAddMember}>
            <label className="field">
              <span className="field-label">Display name</span>
              <input
                type="text"
                required
                autoFocus
                maxLength={128}
                disabled={busy}
                value={nameInput}
                onChange={event => setNameInput(event.target.value)}
                placeholder="e.g. Mira Chen"
              />
            </label>

            {activeWorkspaces.length > 0 && (
              <div className="field">
                <span className="field-label">Initial workspace access (optional)</span>
                <div className="access-matrix">
                  {activeWorkspaces.map(workspace => {
                    const current = initialRoles[workspace.id] ?? "";
                    return (
                      <div key={workspace.id} className="access-row">
                        <span className="access-name">{workspace.name}</span>
                        <div className="segmented" role="group" aria-label={`Role for ${workspace.name}`}>
                          {(
                            [
                              { value: "", label: "No access" },
                              { value: "viewer", label: "Viewer" },
                              { value: "editor", label: "Editor" },
                            ] as const
                          ).map(opt => (
                            <button
                              key={opt.label}
                              type="button"
                              className={current === opt.value ? "seg-btn seg-active" : "seg-btn"}
                              aria-pressed={current === opt.value}
                              disabled={busy}
                              onClick={() =>
                                setInitialRoles(prev => ({ ...prev, [workspace.id]: opt.value }))
                              }
                            >
                              {opt.label}
                            </button>
                          ))}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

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
                onClick={() => setAdding(false)}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={busy || !nameInput.trim()}
              >
                {busy ? "Adding…" : "Add member"}
              </button>
            </div>
          </form>
        </Modal>
      )}

      {renaming && (
        <Modal title="Rename member" busy={busy} onClose={() => setRenaming(undefined)}>
          <form className="stack" onSubmit={handleRename}>
            <label className="field">
              <span className="field-label">Display name</span>
              <input
                type="text"
                required
                autoFocus
                maxLength={128}
                disabled={busy}
                value={nameInput}
                onChange={event => setNameInput(event.target.value)}
              />
            </label>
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
                onClick={() => setRenaming(undefined)}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={busy || !nameInput.trim() || nameInput.trim() === renaming.name}
              >
                {busy ? "Saving…" : "Save name"}
              </button>
            </div>
          </form>
        </Modal>
      )}

      {toggling && (
        <Modal
          title={toggling.disabled ? "Enable member" : "Disable member"}
          busy={busy}
          onClose={() => setToggling(undefined)}
        >
          <div className="stack">
            <p>
              {toggling.disabled ? (
                <>
                  Enable <strong>{toggling.name}</strong>? Issue a new API key afterward to restore
                  desktop access.
                </>
              ) : (
                <>
                  Disable <strong>{toggling.name}</strong>? All their active API keys will be
                  revoked immediately.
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
                onClick={() => setToggling(undefined)}
              >
                Cancel
              </button>
              <button
                type="button"
                className={toggling.disabled ? "btn btn-primary" : "btn btn-danger"}
                disabled={busy}
                onClick={handleToggleDisable}
              >
                {busy ? "Saving…" : toggling.disabled ? "Enable member" : "Disable member"}
              </button>
            </div>
          </div>
        </Modal>
      )}

      {accessTarget && (
        <AccessModal
          state={state}
          csrf={csrf}
          member={accessTarget}
          onClose={() => setAccessTarget(undefined)}
          onSaved={onRefresh}
          onExpired={onExpired}
        />
      )}

      {keyTarget && (
        <KeyModal
          state={state}
          csrf={csrf}
          now={now}
          initialMember={keyTarget}
          onClose={issued => {
            setKeyTarget(undefined);
            if (issued) void onRefresh("API key issued.");
          }}
          onExpired={onExpired}
        />
      )}
    </div>
  );
}
