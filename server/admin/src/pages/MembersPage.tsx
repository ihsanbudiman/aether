import { useMemo, useState, type FormEvent } from "react";
import {
  Eye,
  EyeOff,
  FolderKey,
  KeyRound,
  Pencil,
  Plus,
  Search,
  UserCheck,
  UserMinus,
  Users,
  X,
} from "lucide-react";
import * as api from "../api";
import { AccessModal } from "../components/AccessModal";
import { KeyModal } from "../components/KeyModal";
import { Modal } from "../components/Modal";
import type {
  AccessRole,
  AccessUpdate,
  AdminState,
  BulkCreateResult,
  Member,
} from "../types";
import { chunkAccessUpdates, formatRelative, formatUtc, keyStatus } from "../utils";

type InitialRoleChoice = "" | "viewer" | "editor";
type AddMode = "single" | "bulk";

function normalizeEmail(input: string): string | null {
  const trimmed = input.trim();
  if (trimmed.length < 3 || trimmed.length > 254) return null;
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) return null;
  const lower = trimmed.toLowerCase();
  const parts = lower.split("@");
  if (parts.length !== 2) return null;
  const [local, domain] = parts;
  if (!local || local.length > 64 || !domain || domain.length > 253) return null;
  if (
    domain !== "localhost" &&
    (!domain.includes(".") || domain.startsWith(".") || domain.endsWith(".") || domain.includes(".."))
  ) {
    return null;
  }
  return lower;
}

interface BulkEntry {
  email: string;
  name?: string;
}

function parseBulkInput(text: string): { valid: BulkEntry[]; invalid: string[] } {
  const valid: BulkEntry[] = [];
  const invalid: string[] = [];
  const addEntry = (rawEmail: string, rawName?: string) => {
    const email = normalizeEmail(rawEmail);
    if (!email) {
      invalid.push(rawEmail.trim() || rawEmail);
      return;
    }
    const entry: BulkEntry = { email };
    const name = rawName?.trim();
    if (name) entry.name = name;
    valid.push(entry);
  };
  for (const line of text.split(/\r?\n/)) {
    const trimmedLine = line.trim();
    if (!trimmedLine) continue;
    const tokens = trimmedLine
      .split(",")
      .map(token => token.trim())
      .filter(Boolean);
    let pendingName: string | undefined;
    for (let index = 0; index < tokens.length; index += 1) {
      const token = tokens[index];
      const angle = token.match(/^(.*?)\s*<([^<>]+)>$/);
      if (angle) {
        const name = (pendingName ?? angle[1]).trim();
        pendingName = undefined;
        addEntry(angle[2], name || undefined);
        continue;
      }
      if (token.includes("@")) {
        const name = pendingName;
        pendingName = undefined;
        addEntry(token, name);
        continue;
      }
      const next = tokens.slice(index + 1).find(Boolean);
      if (next && (next.includes("@") || /<[^<>]+>$/.test(next))) {
        pendingName = pendingName ? `${pendingName} ${token}` : token;
      } else if (valid.length && !valid[valid.length - 1].name && !pendingName) {
        valid[valid.length - 1].name = token;
      } else {
        invalid.push(token);
      }
    }
  }
  return { valid, invalid };
}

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
  const [addMode, setAddMode] = useState<AddMode>("single");
  const [renaming, setRenaming] = useState<Member>();
  const [toggling, setToggling] = useState<Member>();
  const [resetting, setResetting] = useState<Member>();
  const [accessTarget, setAccessTarget] = useState<Member>();
  const [keyTarget, setKeyTarget] = useState<Member>();
  const [nameInput, setNameInput] = useState("");
  const [singleEmail, setSingleEmail] = useState("");
  const [singleName, setSingleName] = useState("");
  const [singlePassword, setSinglePassword] = useState("");
  const [singleMustChange, setSingleMustChange] = useState(true);
  const [showSinglePassword, setShowSinglePassword] = useState(false);
  const [initialRoles, setInitialRoles] = useState<Record<string, InitialRoleChoice>>({});
  const [bulkText, setBulkText] = useState("");
  const [bulkPassword, setBulkPassword] = useState("");
  const [bulkMustChange, setBulkMustChange] = useState(true);
  const [showBulkPassword, setShowBulkPassword] = useState(false);
  const [bulkResult, setBulkResult] = useState<BulkCreateResult>();
  const [resetPassword, setResetPassword] = useState("");
  const [showResetPassword, setShowResetPassword] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [pageError, setPageError] = useState<{ memberId: string; message: string } | null>(null);

  const activeWorkspaces = state.workspaces.filter(w => !w.archived);
  const disabledCount = state.members.filter(m => m.disabled).length;
  const search = query.trim().toLowerCase();
  const parsedBulk = useMemo(() => parseBulkInput(bulkText), [bulkText]);

  const visible = state.members.filter(m => {
    if (!showDisabled && m.disabled) return false;
    if (!search) return true;
    return (
      m.name.toLowerCase().includes(search) ||
      (m.email ?? "").toLowerCase().includes(search) ||
      m.id.toLowerCase().includes(search)
    );
  });

  function resetAddForm() {
    setAddMode("single");
    setSingleEmail("");
    setSingleName("");
    setSinglePassword("");
    setSingleMustChange(true);
    setShowSinglePassword(false);
    setInitialRoles({});
    setBulkText("");
    setBulkPassword("");
    setBulkMustChange(true);
    setShowBulkPassword(false);
    setBulkResult(undefined);
    setError("");
    setPageError(null);
  }

  function openAdd() {
    resetAddForm();
    setAdding(true);
  }

  function closeAdd() {
    setAdding(false);
    resetAddForm();
  }

  async function handleAddMember(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const email = singleEmail.trim();
    if (!normalizeEmail(email)) {
      setError("Enter a valid email address.");
      return;
    }
    const passwordBytes = new TextEncoder().encode(singlePassword).length;
    if (passwordBytes < 8 || passwordBytes > 256) {
      setError("Initial password must be between 8 and 256 characters.");
      return;
    }
    setBusy(true);
    setError("");
    const trimmedName = singleName.trim();
    let created: { id: string } | undefined;
    let savedUpdates = 0;
    try {
      const createdMember = await api.saveMember(csrf, {
        email,
        ...(trimmedName ? { name: trimmedName } : {}),
        password: singlePassword,
        must_change_password: singleMustChange,
      });
      created = createdMember;
      const updates: AccessUpdate[] = activeWorkspaces
        .map(workspace => ({
          workspace_id: workspace.id,
          role: initialRoles[workspace.id] ?? "editor",
        }))
        .filter(({ role }) => role !== "")
        .map(({ workspace_id, role }) => ({
          member_id: createdMember.id,
          workspace_id,
          role: role as AccessRole,
        }));
      for (const chunk of chunkAccessUpdates(updates)) {
        await api.updateAccess(csrf, chunk);
        savedUpdates += chunk.length;
      }
      closeAdd();
      await onRefresh(`Added member "${trimmedName || email}".`);
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      if (created) {
        closeAdd();
        const reason = msg.replace(/\.+$/, "");
        setPageError({
          memberId: created.id,
          message:
            savedUpdates > 0
              ? `Member "${trimmedName || email}" added, but some workspace access could not be saved: ${reason}. Use Access to retry.`
              : `Member "${trimmedName || email}" added, but workspace access could not be saved: ${reason}. Use Access to retry.`,
        });
        await onRefresh();
        return;
      }
      setError(msg);
    } finally {
      setBusy(false);
    }
  }

  async function handleBulkAdd(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    if (!parsedBulk.valid.length || parsedBulk.invalid.length) {
      setError("Fix invalid email entries before adding.");
      return;
    }
    const passwordBytes = new TextEncoder().encode(bulkPassword).length;
    if (passwordBytes < 8 || passwordBytes > 256) {
      setError("Initial password must be between 8 and 256 characters.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const result = await api.bulkCreateMembers(csrf, {
        users: parsedBulk.valid,
        initial_password: bulkPassword,
        must_change_password: bulkMustChange,
      });
      setBulkResult(result);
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

  async function finishBulkAdd() {
    const summary = bulkResult
      ? `Added ${bulkResult.created.length} member${bulkResult.created.length === 1 ? "" : "s"}${
          bulkResult.skipped.length ? ` · skipped ${bulkResult.skipped.length} existing` : ""
        }.`
      : "Members added.";
    closeAdd();
    await onRefresh(summary);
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

  async function handleResetPassword(event: FormEvent) {
    event.preventDefault();
    if (!resetting || busy) return;
    const bytes = new TextEncoder().encode(resetPassword).length;
    if (bytes < 8 || bytes > 256) {
      setError("Temporary password must be between 8 and 256 characters.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      await api.saveMember(csrf, {
        id: resetting.id,
        password: resetPassword,
        must_change_password: true,
      });
      setResetting(undefined);
      setResetPassword("");
      setShowResetPassword(false);
      await onRefresh("Password reset. The member must change it at next sign-in.");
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
            People who sign in to Aether Desktop with email and password, or connect with a personal
            API key.
          </p>
        </div>
        <button type="button" className="btn btn-primary" onClick={openAdd}>
          <Plus size={16} aria-hidden />
          Add member
        </button>
      </div>

      {pageError && (
        <div className="banner alert" role="alert">
          <span>{pageError.message}</span>
          <button
            type="button"
            className="icon-btn"
            aria-label="Dismiss"
            onClick={() => setPageError(null)}
          >
            <X size={14} aria-hidden />
          </button>
        </div>
      )}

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
              : "Add a team member, assign workspace roles, and share their initial password or issue a personal API key."}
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
            const activeKeys = memberKeys.filter(
              k => (k.kind ?? "api_key") !== "session" && keyStatus(k, now) === "active",
            );
            const lastUsed = memberKeys.reduce(
              (latest, key) => Math.max(latest, key.last_used_at ?? 0),
              0,
            );
            return (
              <div key={member.id} className="entity-card">
                <div className="entity-main">
                  <div className="entity-title-row">
                    <strong>{member.name}</strong>
                    {member.email && <span className="muted-text">{member.email}</span>}
                    {member.is_server_admin && <span className="pill">Server admin</span>}
                    {member.must_change_password && (
                      <span className="pill pill-accent">Must change password</span>
                    )}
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
                          <span key={workspace?.id ?? role ?? "default"} className="pill">
                            {workspace?.name ?? "Workspace"}
                            {workspace?.archived && " (archived)"}
                            <span className="pill-meta">
                              {role === "viewer" || role === "editor"
                                ? role === "editor"
                                  ? "Editor"
                                  : "Viewer"
                                : workspace?.default_role === "editor"
                                  ? "Editor"
                                  : "Viewer"}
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
                  {!member.is_server_admin && (
                    <button
                      type="button"
                      className="btn btn-sm btn-ghost"
                      onClick={() => {
                        setResetPassword("");
                        setShowResetPassword(false);
                        setError("");
                        setResetting(member);
                      }}
                    >
                      <KeyRound size={14} aria-hidden />
                      Reset password
                    </button>
                  )}
                  {!member.is_server_admin && (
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
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      {adding && (
        <Modal
          title="Add member"
          subtitle="Create one colleague with a shared initial password, or add several at once."
          wide={activeWorkspaces.length > 0 || addMode === "bulk"}
          busy={busy}
          onClose={closeAdd}
        >
          {bulkResult ? (
            <div className="stack">
              <h3>Members added</h3>
              <p>
                Created {bulkResult.created.length} member
                {bulkResult.created.length === 1 ? "" : "s"}
                {bulkResult.skipped.length
                  ? ` · skipped ${bulkResult.skipped.length} existing: ${bulkResult.skipped.join(", ")}`
                  : "."}
              </p>
              {bulkResult.created.length > 0 && (
                <ul>
                  {bulkResult.created.map(member => (
                    <li key={member.id}>
                      {member.name} · {member.email}
                    </li>
                  ))}
                </ul>
              )}
              {bulkResult.skipped.length > 0 && (
                <p className="hint">Skipped existing: {bulkResult.skipped.join(", ")}</p>
              )}
              <div className="modal-footer">
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void finishBulkAdd()}
                >
                  Done
                </button>
              </div>
            </div>
          ) : (
            <form
              className="stack"
              onSubmit={addMode === "single" ? handleAddMember : handleBulkAdd}
            >
              <div className="segmented" role="group" aria-label="Add mode">
                {(
                  [
                    { value: "single", label: "Single user" },
                    { value: "bulk", label: "Bulk add" },
                  ] as const
                ).map(opt => (
                  <button
                    key={opt.value}
                    type="button"
                    className={addMode === opt.value ? "seg-btn seg-active" : "seg-btn"}
                    aria-pressed={addMode === opt.value}
                    disabled={busy}
                    onClick={() => {
                      setAddMode(opt.value);
                      setError("");
                    }}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>

              {addMode === "single" ? (
                <>
                  <div className="field-grid">
                    <label className="field">
                      <span className="field-label">Email</span>
                      <input
                        type="email"
                        required
                        autoFocus
                        autoComplete="off"
                        disabled={busy}
                        value={singleEmail}
                        onChange={event => setSingleEmail(event.target.value)}
                        placeholder="colleague@example.com"
                      />
                    </label>
                    <label className="field">
                      <span className="field-label">Display name (optional)</span>
                      <input
                        type="text"
                        maxLength={128}
                        autoComplete="off"
                        disabled={busy}
                        value={singleName}
                        onChange={event => setSingleName(event.target.value)}
                        placeholder="e.g. Mira Chen"
                      />
                    </label>
                  </div>

                  <div className="field">
                    <label className="field-label" htmlFor="member-initial-password">
                      Initial password
                    </label>
                    <div className="password-wrap">
                      <input
                        id="member-initial-password"
                        type={showSinglePassword ? "text" : "password"}
                        required
                        autoComplete="new-password"
                        disabled={busy}
                        value={singlePassword}
                        onChange={event => setSinglePassword(event.target.value)}
                        placeholder="At least 8 characters"
                      />
                      <button
                        type="button"
                        className="password-toggle"
                        aria-label={showSinglePassword ? "Hide password" : "Show password"}
                        onClick={() => setShowSinglePassword(prev => !prev)}
                      >
                        {showSinglePassword ? (
                          <EyeOff size={16} aria-hidden />
                        ) : (
                          <Eye size={16} aria-hidden />
                        )}
                      </button>
                    </div>
                  </div>

                  <label className="inline-check">
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={singleMustChange}
                      onChange={event => setSingleMustChange(event.target.checked)}
                    />
                    <span>Require password change on first sign-in</span>
                  </label>

                  {activeWorkspaces.length > 0 && (
                    <div className="field">
                      <span className="field-label">Initial workspace access</span>
                      <div className="access-matrix">
                        {activeWorkspaces.map(workspace => {
                          const current = initialRoles[workspace.id] ?? "editor";
                          return (
                            <div key={workspace.id} className="access-row">
                              <span className="access-name">{workspace.name}</span>
                              <div
                                className="segmented"
                                role="group"
                                aria-label={`Role for ${workspace.name}`}
                              >
                                {(
                                  [
                                    { value: "", label: "No access" },
                                    { value: "viewer", label: "Viewer" },
                                    { value: "editor", label: "Editor" },
                                  ] as const
                                ).map(opt => (
                                  <button
                                    key={opt.value || "none"}
                                    type="button"
                                    className={current === opt.value ? "seg-btn seg-active" : "seg-btn"}
                                    aria-pressed={current === opt.value}
                                    disabled={busy}
                                    onClick={() =>
                                      setInitialRoles(prev => ({
                                        ...prev,
                                        [workspace.id]: opt.value as InitialRoleChoice,
                                      }))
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
                </>
              ) : (
                <>
                  <label className="field">
                    <span className="field-label">
                      Emails (comma or newline separated)
                    </span>
                    <textarea
                      rows={6}
                      required
                      disabled={busy}
                      value={bulkText}
                      onChange={event => setBulkText(event.target.value)}
                      placeholder={"mira@example.com, Alex <alex@example.com>\nsam@example.com"}
                    />
                  </label>

                  <div className="hint" role="status">
                    {parsedBulk.valid.length} valid · {parsedBulk.invalid.length} invalid
                  </div>
                  {parsedBulk.invalid.length > 0 && (
                    <p className="alert" role="alert">
                      Invalid entries: {parsedBulk.invalid.join(", ")}
                    </p>
                  )}
                  {parsedBulk.valid.length > 0 && (
                    <div className="pill-row">
                      {parsedBulk.valid.slice(0, 8).map(entry => (
                        <span key={entry.email} className="pill">
                          {entry.email}
                          {entry.name ? <span className="pill-meta">{entry.name}</span> : null}
                        </span>
                      ))}
                    </div>
                  )}

                  <div className="field">
                    <label className="field-label" htmlFor="member-bulk-password">
                      Initial password
                    </label>
                    <div className="password-wrap">
                      <input
                        id="member-bulk-password"
                        type={showBulkPassword ? "text" : "password"}
                        required
                        autoComplete="new-password"
                        disabled={busy}
                        value={bulkPassword}
                        onChange={event => setBulkPassword(event.target.value)}
                        placeholder="Shared by everyone in this batch (at least 8 characters)"
                      />
                      <button
                        type="button"
                        className="password-toggle"
                        aria-label={showBulkPassword ? "Hide password" : "Show password"}
                        onClick={() => setShowBulkPassword(prev => !prev)}
                      >
                        {showBulkPassword ? (
                          <EyeOff size={16} aria-hidden />
                        ) : (
                          <Eye size={16} aria-hidden />
                        )}
                      </button>
                    </div>
                  </div>

                  <label className="inline-check">
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={bulkMustChange}
                      onChange={event => setBulkMustChange(event.target.checked)}
                    />
                    <span>Require password change on first sign-in</span>
                  </label>
                </>
              )}

              {error && (
                <p className="alert" role="alert">
                  {error}
                </p>
              )}

              <div className="modal-footer">
                <button type="button" className="btn" disabled={busy} onClick={closeAdd}>
                  Cancel
                </button>
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={
                    busy ||
                    (addMode === "single"
                      ? !singleEmail.trim() || !singlePassword
                      : !parsedBulk.valid.length ||
                        parsedBulk.invalid.length > 0 ||
                        !bulkPassword)
                  }
                >
                  {busy
                    ? addMode === "single"
                      ? "Adding…"
                      : "Adding…"
                    : addMode === "single"
                      ? "Add member"
                      : `Add ${parsedBulk.valid.length || ""} members`.trim()}
                </button>
              </div>
            </form>
          )}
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

      {resetting && (
        <Modal
          title="Reset password"
          subtitle={`Set a temporary password for ${resetting.name}. They must change it at next sign-in.`}
          busy={busy}
          onClose={() => {
            setResetting(undefined);
            setResetPassword("");
            setShowResetPassword(false);
          }}
        >
          <form className="stack" onSubmit={handleResetPassword}>
            <div className="field">
              <label className="field-label" htmlFor="member-reset-password">
                Temporary password
              </label>
              <div className="password-wrap">
                <input
                  id="member-reset-password"
                  type={showResetPassword ? "text" : "password"}
                  required
                  autoFocus
                  autoComplete="new-password"
                  disabled={busy}
                  value={resetPassword}
                  onChange={event => setResetPassword(event.target.value)}
                  placeholder="At least 8 characters"
                />
                <button
                  type="button"
                  className="password-toggle"
                  aria-label={showResetPassword ? "Hide password" : "Show password"}
                  onClick={() => setShowResetPassword(prev => !prev)}
                >
                  {showResetPassword ? (
                    <EyeOff size={16} aria-hidden />
                  ) : (
                    <Eye size={16} aria-hidden />
                  )}
                </button>
              </div>
            </div>
            <p className="hint">
              Existing desktop sessions and API keys for this member are revoked.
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
                onClick={() => {
                  setResetting(undefined);
                  setResetPassword("");
                  setShowResetPassword(false);
                }}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={busy || !resetPassword}
              >
                {busy ? "Resetting…" : "Reset password"}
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
                  Enable <strong>{toggling.name}</strong>? They can sign in again with their existing
                  password or a newly issued API key.
                </>
              ) : (
                <>
                  Disable <strong>{toggling.name}</strong>? All their active sessions and API keys
                  will be revoked immediately.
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
          onSaved={async message => {
            setPageError(prev =>
              prev && accessTarget && prev.memberId === accessTarget.id ? null : prev,
            );
            await onRefresh(message);
          }}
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
