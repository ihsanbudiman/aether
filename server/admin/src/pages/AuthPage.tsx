import { useState, type FormEvent } from "react";
import { ArrowLeft, Eye, EyeOff, ShieldCheck } from "lucide-react";
import * as api from "../api";
import type { Session } from "../types";

interface Props {
  session: Session;
  notice: string;
  blocked: boolean;
  onSuccess: (notice?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function AuthPage({ session, notice, blocked, onSuccess, onExpired }: Props) {
  const isSetup = session.setup_required;
  const [serverName, setServerName] = useState(session.server_name || "Aether");
  const [email, setEmail] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [mfaStep, setMfaStep] = useState(false);
  const [useRecovery, setUseRecovery] = useState(false);
  const [otp, setOtp] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (blocked || busy) return;

    const trimmedUser = email.trim();
    if (!trimmedUser) {
      setError(isSetup ? "Enter an admin email address." : "Enter your email or username.");
      return;
    }
    if (isSetup) {
      const byteLength = new TextEncoder().encode(password).length;
      if (byteLength < 8 || byteLength > 256) {
        setError(
          byteLength < 8
            ? "Use a password with at least 8 characters."
            : "Password must be 256 bytes or fewer.",
        );
        return;
      }
    }

    setBusy(true);
    setError("");
    try {
      if (isSetup) {
        await api.setup(session.csrf, {
          email: trimmedUser,
          name: displayName.trim() || undefined,
          password,
          server_name: serverName,
        });
        await onSuccess("Admin account created.");
      } else {
        const res = await api.login(
          session.csrf,
          trimmedUser,
          password,
          mfaStep ? otp : undefined,
        );
        const msg =
          typeof res.recovery_remaining === "number"
            ? `Signed in with a recovery code (${res.recovery_remaining} remaining).`
            : undefined;
        await onSuccess(msg);
      }
    } catch (err) {
      if (err instanceof api.ApiError && err.mfaRequired) {
        setMfaStep(true);
        setOtp("");
        setError("");
        return;
      }
      setShowPassword(false);
      setOtp("");
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err) && err instanceof api.ApiError && err.status === 403) {
        setError(undefined);
        await onExpired(msg);
      } else {
        setError(msg);
      }
    } finally {
      setBusy(false);
    }
  }

  const activeAlert = error ?? notice;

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
          <h1>
            {isSetup
              ? "Set up your Aether server"
              : mfaStep
                ? "Two-factor verification"
                : "Sign in"}
          </h1>
          <p>
            {isSetup
              ? "Create the administrator account for this server. You can configure everything else later."
              : mfaStep
                ? useRecovery
                  ? "Enter one of your saved recovery codes to sign in."
                  : "Enter the 6-digit code from your authenticator app."
                : "Use your Aether account email or your existing admin username."}
          </p>
        </div>

        <form className="stack" method="post" onSubmit={handleSubmit}>
          <fieldset className="stack" disabled={blocked || busy}>
            {!mfaStep ? (
              <>
                {isSetup && (
                  <label className="field">
                    <span className="field-label">Server name</span>
                    <input
                      name="server_name"
                      type="text"
                      value={serverName}
                      onChange={event => setServerName(event.target.value)}
                      placeholder="Aether"
                      maxLength={128}
                    />
                  </label>
                )}

                <label className="field">
                  <span className="field-label">{isSetup ? "Admin email" : "Email or username"}</span>
                  <input
                    name="email"
                    type={isSetup ? "email" : "text"}
                    required
                    autoComplete={isSetup ? "email" : "username"}
                    autoCapitalize="none"
                    autoFocus={!isSetup}
                    value={email}
                    onChange={event => setEmail(event.target.value)}
                    placeholder={isSetup ? "admin@example.com" : "name@example.com"}
                  />
                </label>

                {isSetup && (
                  <label className="field">
                    <span className="field-label">Display name (optional)</span>
                    <input
                      name="name"
                      type="text"
                      autoComplete="name"
                      maxLength={128}
                      value={displayName}
                      onChange={event => setDisplayName(event.target.value)}
                      placeholder="e.g. Mira Chen"
                    />
                  </label>
                )}

                <div className="field">
                  <label className="field-label" htmlFor="auth-password">
                    Password
                  </label>
                  <div className="password-wrap">
                    <input
                      id="auth-password"
                      name="password"
                      type={showPassword ? "text" : "password"}
                      required
                      autoComplete={isSetup ? "new-password" : "current-password"}
                      value={password}
                      onChange={event => setPassword(event.target.value)}
                      placeholder={isSetup ? "At least 8 characters" : "Enter your password"}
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
              </>
            ) : (
              <div className="stack">
                <div className="mfa-badge">
                  <ShieldCheck size={16} aria-hidden />
                  <span>Signing in as <strong>{email.trim()}</strong></span>
                </div>
                {useRecovery ? (
                  <label className="field">
                    <span className="field-label">Recovery code</span>
                    <input
                      name="otp"
                      type="text"
                      required
                      autoComplete="off"
                      autoFocus
                      value={otp}
                      onChange={event => setOtp(event.target.value)}
                      placeholder="xxxxxxx-xxxxxxx"
                    />
                  </label>
                ) : (
                  <label className="field">
                    <span className="field-label">Authenticator code</span>
                    <input
                      name="otp"
                      type="text"
                      required
                      autoComplete="one-time-code"
                      inputMode="numeric"
                      pattern="[0-9\s]{6,8}"
                      maxLength={8}
                      autoFocus
                      value={otp}
                      onChange={event => setOtp(event.target.value)}
                      placeholder="000000"
                    />
                  </label>
                )}
              </div>
            )}

            {activeAlert && (
              <p className="alert" role="alert">
                {activeAlert}
              </p>
            )}

            <button type="submit" className="btn btn-primary btn-block">
              {busy
                ? isSetup
                  ? "Creating account…"
                  : "Signing in…"
                : isSetup
                  ? "Create admin account"
                  : mfaStep
                    ? "Verify and sign in"
                    : "Sign in"}
            </button>

            {mfaStep && (
              <div className="auth-links">
                <button
                  type="button"
                  className="btn-link"
                  onClick={() => {
                    setMfaStep(false);
                    setUseRecovery(false);
                    setOtp("");
                    setError("");
                  }}
                >
                  <ArrowLeft size={14} aria-hidden />
                  Back
                </button>
                <button
                  type="button"
                  className="btn-link"
                  onClick={() => {
                    setUseRecovery(prev => !prev);
                    setOtp("");
                    setError("");
                  }}
                >
                  {useRecovery ? "Use authenticator code" : "Use a recovery code"}
                </button>
              </div>
            )}
          </fieldset>
        </form>
      </div>
    </div>
  );
}
