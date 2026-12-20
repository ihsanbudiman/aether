export type Role = "viewer" | "editor";

export type PageId = "workspaces" | "members" | "keys" | "activity" | "configuration";

export type ThemeChoice = "system" | "dark" | "light";

export interface Session {
  authenticated: boolean;
  setup_required: boolean;
  username: string;
  server_name: string;
  csrf: string;
}

export interface ServerInfo {
  name: string;
  instance_id: string;
  public_url: string;
  api_version: number;
  two_factor_enabled: boolean;
  recovery_codes_remaining: number;
  username: string;
}

export interface Workspace {
  id: string;
  name: string;
  archived: boolean;
}

export interface Member {
  id: string;
  name: string;
  disabled: boolean;
}

export interface Membership {
  member_id: string;
  workspace_id: string;
  role: Role;
}

export interface ApiKey {
  id: string;
  member_id: string;
  expires_at: number | null;
  last_used_at: number | null;
  revoked: boolean;
}

export interface ActivityEvent {
  at: number;
  actor: string;
  action: string;
  target: string;
  result: string;
}

export interface AdminState {
  server: ServerInfo;
  workspaces: Workspace[];
  members: Member[];
  memberships: Membership[];
  keys: ApiKey[];
  activity: ActivityEvent[];
}

export interface AccessUpdate {
  member_id: string;
  workspace_id: string;
  role: Role | null;
}

export interface IssuedKey {
  key: string;
  id: string;
  expires_at: number | null;
}
