import { useState, type FormEvent } from "react";
import { Eye, EyeOff, LogOut } from "lucide-react";
import * as api from "../api";
import type { Session } from "../types";

interface Props {
  session: Session;
  busy?: boolean;
  onDone: (message?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
  onSignOut: () => Promise<void>;
}

export function ForcePasswordChangePage({
  session,
  busy = false,
  onDone,
  onExpired,
  onSignOut,
}: Props) {
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving || busy) return;
    const bytes = new TextEncoder().encode(newPassword).length;
    if (bytes < 8 || bytes > 256) {
      setError("New password must be between 8 and 256 characters.");
      return;
    }
    if (newPassword !== confirmPassword) {
      setError("New passwords do not match.");
      return;
    }
    setSaving(true);
    setError("");
    try {
      await api.changeOwnPassword(session.csrf, {
        current_password: currentPassword,
        new_password: newPassword,
      });
      setCurrentPassword("");
      setNewPassword("");
      setConfirmPassword("");
      await onDone("Password updated.");
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setError(msg);
    } finally {
      setSaving(false);
    }
  }

  const displayName = session.display_name || session.username || session.email || "your account";
  const disabled = saving || busy;

  return (
    <div className="auth-shell">
      <div className="auth-card">
        <div className="auth-brand">
          <img src="/admin/aether.svg" width={32} height={32} alt="" />
          <div>
            <strong>{session.server_name || "Aether"}</strong>
            <span className="mono-subtle">{location.host}</span>
          </div>
        </div>

        <div className="auth-heading">
          <h1>Set a new password</h1>
          <p>
            Signed in as <strong>{displayName}</strong>. Choose a new password before continuing to
            your account.
          </p>
        </div>

        <form className="stack" method="post" onSubmit={handleSubmit}>
          <fieldset className="stack" disabled={disabled}>
            <label className="field">
              <span className="field-label">Current password</span>
              <input
                name="current_password"
                type="password"
                required
                autoFocus
                autoComplete="current-password"
                value={currentPassword}
                onChange={event => setCurrentPassword(event.target.value)}
              />
            </label>

            <div className="field">
              <label className="field-label" htmlFor="forced-new-password">
                New password
              </label>
              <div className="password-wrap">
                <input
                  id="forced-new-password"
                  name="new_password"
                  type={showPassword ? "text" : "password"}
                  required
                  autoComplete="new-password"
                  value={newPassword}
                  onChange={event => setNewPassword(event.target.value)}
                  placeholder="At least 8 characters"
                />
                <button
                  type="button"
                  className="password-toggle"
                  aria-label={showPassword ? "Hide password" : "Show password"}
                  onClick={() => setShowPassword(prev => !prev)}
                >
                  {showPassword ? <EyeOff size={16} aria-hidden /> : <Eye size={16} aria-hidden />}
                </button>
              </div>
            </div>

            <label className="field">
              <span className="field-label">Confirm new password</span>
              <input
                name="confirm_password"
                type={showPassword ? "text" : "password"}
                required
                autoComplete="new-password"
                value={confirmPassword}
                onChange={event => setConfirmPassword(event.target.value)}
              />
            </label>

            {error && (
              <p className="alert" role="alert">
                {error}
              </p>
            )}

            <button type="submit" className="btn btn-primary btn-block" disabled={disabled}>
              {saving ? "Saving…" : "Set new password"}
            </button>
          </fieldset>
        </form>

        <div className="auth-links">
          <button
            type="button"
            className="btn-link"
            disabled={disabled}
            onClick={() => void onSignOut()}
          >
            <LogOut size={14} aria-hidden />
            Sign out
          </button>
        </div>
      </div>
    </div>
  );
}
