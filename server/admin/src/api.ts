import type { AccessUpdate, AdminState, IssuedKey, Session } from "./types";

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly mfaRequired = false,
  ) {
    super(message);
  }
}

export function errorMessage(error: unknown): string {
  return error instanceof ApiError
    ? error.message
    : "Cannot reach the server. Check your connection and try again.";
}

export function isSessionExpired(error: unknown): boolean {
  return error instanceof ApiError && !error.mfaRequired && (error.status === 401 || error.status === 403);
}

async function request<T>(endpoint: string, write?: { csrf: string; body: object }): Promise<T> {
  if (write && !write.csrf) {
    throw new ApiError("Missing session token. Please refresh the page.", 403);
  }
  const response = await fetch("/admin/api/" + endpoint, {
    method: write ? "POST" : "GET",
    mode: "same-origin",
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    referrerPolicy: "same-origin",
    signal: AbortSignal.timeout(30_000),
    headers: write
      ? {
          Accept: "application/json",
          "Content-Type": "application/json",
          "X-CSRF-Token": write.csrf,
        }
      : { Accept: "application/json" },
    body: write ? JSON.stringify(write.body) : undefined,
  });

  if (response.status === 204 && write) return {} as T;
  const data = await response.json().catch(() => null);
  if (!response.ok) {
    const reason =
      typeof data?.error === "string" ? data.error : `Request failed (${response.status}).`;
    throw new ApiError(reason, response.status, data?.mfa_required === true);
  }
  if (!data || typeof data !== "object") {
    throw new ApiError("Unexpected response from server.", 502);
  }
  return data as T;
}

export async function getSession(): Promise<Session> {
  const result = await request<Session>("session");
  if (
    !result.csrf ||
    typeof result.authenticated !== "boolean" ||
    typeof result.setup_required !== "boolean"
  ) {
    throw new ApiError("Invalid server session response.", 502);
  }
  return {
    ...result,
    server_name: result.server_name || "Aether",
  };
}

export async function getState(): Promise<AdminState> {
  const result = await request<AdminState>("state");
  if (
    !result.server ||
    ![result.workspaces, result.members, result.memberships, result.keys, result.activity].every(
      Array.isArray,
    )
  ) {
    throw new ApiError("Invalid server state response.", 502);
  }
  return result;
}

export function setup(csrf: string, username: string, password: string, serverName?: string) {
  const body: Record<string, string> = { username, password };
  if (serverName?.trim()) body.server_name = serverName.trim();
  return request<Record<string, never>>("setup", { csrf, body });
}

export function login(csrf: string, username: string, password: string, otp?: string) {
  const body: Record<string, string> = { username, password };
  if (otp?.trim()) body.otp = otp.trim();
  return request<{ recovery_remaining?: number }>("login", { csrf, body });
}

export function logout(csrf: string) {
  return request<Record<string, never>>("logout", { csrf, body: {} });
}

export function saveWorkspace(
  csrf: string,
  payload: { id?: string; name: string; archived?: boolean },
) {
  return request<{ id: string }>("workspaces", { csrf, body: payload });
}

export function saveMember(
  csrf: string,
  payload: { id?: string; name: string; disabled?: boolean },
) {
  return request<{ id: string }>("members", { csrf, body: payload });
}

export function updateAccess(csrf: string, updates: AccessUpdate[]) {
  if (updates.length === 1) {
    return request<Record<string, never>>("access", { csrf, body: updates[0] });
  }
  return request<Record<string, never>>("access", { csrf, body: { updates } });
}

export async function issueKey(
  csrf: string,
  memberId: string,
  days: number | null,
): Promise<IssuedKey> {
  const result = await request<IssuedKey>("keys", {
    csrf,
    body: { member_id: memberId, days },
  });
  if (!result.key) {
    throw new ApiError("Server did not return the new API key.", 502);
  }
  return result;
}

export function revokeKey(csrf: string, id: string) {
  return request<Record<string, never>>("revoke", { csrf, body: { id } });
}

export function updateSettings(csrf: string, serverName: string) {
  return request<{ server_name: string }>("settings", {
    csrf,
    body: { server_name: serverName },
  });
}

export function updateAccount(
  csrf: string,
  payload: { current_password: string; username?: string; new_password?: string },
) {
  return request<{ username: string }>("account", { csrf, body: payload });
}

export async function startTwoFactor(csrf: string, currentPassword: string): Promise<string> {
  const result = await request<{ totp_secret: string }>("account/2fa/start", {
    csrf,
    body: { current_password: currentPassword },
  });
  if (!/^[A-Z2-7]{32}$/.test(result.totp_secret)) {
    throw new ApiError("Invalid authenticator key returned by server.", 502);
  }
  return result.totp_secret;
}

export async function enableTwoFactor(csrf: string, otp: string): Promise<string[]> {
  const result = await request<{ recovery_codes: string[] }>("account/2fa/enable", {
    csrf,
    body: { otp },
  });
  if (!Array.isArray(result.recovery_codes) || !result.recovery_codes.length) {
    throw new ApiError("Server did not return recovery codes.", 502);
  }
  return result.recovery_codes;
}

export function disableTwoFactor(csrf: string, currentPassword: string) {
  return request<Record<string, never>>("account/2fa/disable", {
    csrf,
    body: { current_password: currentPassword },
  });
}
