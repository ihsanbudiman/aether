export type Role = "viewer" | "editor";

export type AccessRole = "viewer" | "editor";

export type PageId = "workspaces" | "members" | "keys" | "activity" | "configuration";

export type SessionKind = "admin" | "member";

export type MemberPageId = "workspaces" | "keys" | "account";

export type ThemeChoice = "system" | "dark" | "light";

export interface Session {
  authenticated: boolean;
  setup_required: boolean;
  kind: SessionKind | null;
  is_server_admin: boolean;
  must_change_password: boolean;
  member_id: string;
  display_name: string;
  username: string;
  email?: string;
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
  email?: string;
  display_name?: string;
}

export interface Workspace {
  id: string;
  name: string;
  archived: boolean;
  owner_id: string | null;
  default_role: Role;
}

export interface Member {
  id: string;
  name: string;
  email: string | null;
  disabled: boolean;
  must_change_password: boolean;
  is_server_admin: boolean;
}

export interface Membership {
  member_id: string;
  workspace_id: string;
  role: Role | null;
}

export interface ApiKey {
  id: string;
  member_id: string;
  kind?: "api_key" | "session";
  label?: string | null;
  created_at?: number | null;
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
  role: AccessRole | null;
}

export interface IssuedKey {
  key: string;
  id: string;
  expires_at: number | null;
}

export interface BulkCreatedMember {
  id: string;
  email: string;
  name: string;
}

export interface BulkCreateResult {
  created: BulkCreatedMember[];
  skipped: string[];
}

export interface MemberAssignment {
  id: string;
  name: string;
  role: Role;
  revision: number;
  default_role: Role;
  is_admin: boolean;
  owner_id: string | null;
}

export interface WorkspaceAccessMember {
  member_id: string;
  name: string;
  email: string;
  is_owner: boolean;
  is_server_admin: boolean;
  role_override: Role | null;
  effective_role: Role;
}

export interface WorkspaceAccess {
  workspace_id: string;
  default_role: Role;
  owner_id: string | null;
  members: WorkspaceAccessMember[];
}

export interface MemberAccountKey {
  id: string;
  label?: string | null;
  created_at?: number | null;
  expires_at: number | null;
  last_used_at?: number | null;
  revoked: boolean;
  kind: string;
  current?: boolean;
}

export interface CreatedAccountKey {
  key: string;
  id: string;
  label?: string | null;
  expires_at: number | null;
  created_at?: number | null;
}

export interface MemberState {
  server: {
    name: string;
    public_url: string;
    api_version: number;
  };
  member: {
    id: string;
    name: string;
    email: string;
    is_server_admin: boolean;
    must_change_password: boolean;
  };
  workspaces: MemberAssignment[];
  keys: MemberAccountKey[];
}
