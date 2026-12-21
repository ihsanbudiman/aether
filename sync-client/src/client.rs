use std::{collections::BTreeSet, fmt, io::Read, sync::OnceLock, time::Duration};

use reqwest::{
    Method,
    blocking::{Client as Http, RequestBuilder},
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, IF_MATCH, IF_NONE_MATCH},
    redirect::Policy,
};
use serde::de::DeserializeOwned;
use shared::{
    API_VERSION, AccountKey, Action, Assignment, AuthSession, ChangePasswordRequest,
    CreateKeyRequest, CreateWorkspaceRequest, CreatedKey, Info, InviteMemberRequest, LoginRequest,
    Memberships, Receipt, Revision, Role, SetupRequest, Snapshot, UpdateMemberRoleRequest,
    UpdateWorkspaceRequest, VersionedItem, WorkspaceAccess, WorkspaceMember,
};
use url::Url;

use crate::{Operation, check_entry, check_item, queue::check_snapshot, valid_id};

const BAD_ORIGIN: &str =
    "Enter an HTTPS server URL (or http://localhost for local development) without a path.";
const SMALL: u64 = 64 * 1024;
const ITEM: u64 = 4 * 1024 * 1024;
const SNAPSHOT: u64 = 64 * 1024 * 1024;
const PAGE: usize = 50;

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

pub fn origin(url: &str) -> Result<String, String> {
    // URL parsing alone can strip empty credentials and collapse a path like /team/.. into /.
    let url = url.trim();
    let (scheme, rest) = url.split_once("://").ok_or(BAD_ORIGIN)?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if (!scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http"))
        || authority.contains(['/', '\\', '@', '?', '#', '%'])
        || authority
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        || authority.ends_with(':')
    {
        return Err(BAD_ORIGIN.into());
    }
    let parsed = Url::parse(url).map_err(|_| BAD_ORIGIN)?;
    let host = parsed.host_str().ok_or(BAD_ORIGIN)?;
    if parsed.port() == Some(0) || (parsed.scheme() == "http" && !is_loopback(host)) {
        return Err(BAD_ORIGIN.into());
    }
    Ok(parsed.origin().ascii_serialization())
}

// Do not carry response bodies, URLs, request headers or underlying transport errors to the UI.
#[derive(Debug)]
pub struct Error(&'static str, Option<u16>, Option<&'static str>);

const INVALID: Error = Error("Invalid workspace server response.", None, None);
const OFFLINE: Error = Error(
    "Cannot reach the workspace server. Check the connection and certificate.",
    None,
    None,
);
const INVALID_ID: Error = Error("Invalid workspace or item ID.", None, None);

impl Error {
    pub fn status(&self) -> Option<u16> {
        self.1
    }

    pub fn code(&self) -> Option<&'static str> {
        self.2
    }

    fn coded(status: u16, message: &'static str, code: &'static str) -> Self {
        Error(message, Some(status), Some(code))
    }

    fn http(code: u16) -> Self {
        let message = match code {
            300..=399 => "The workspace server returned a redirect. Check the server address.",
            401 => "The server rejected the API key. Check or replace it.",
            403 => "You do not have permission to make this change.",
            404 => "The workspace or item is unavailable.",
            409 => "The server cannot apply this change. Review the item and its parent.",
            412 => "The team copy changed. Check the latest version.",
            413 => "The change is too large for the server.",
            429 => "Too many attempts. Try again later.",
            _ => "The workspace server could not complete the request.",
        };
        Error(message, Some(code), None)
    }
}

fn coded_error(response: reqwest::blocking::Response) -> Result<Option<Error>, Error> {
    let mut bytes = Vec::new();
    response
        .take(SMALL + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OFFLINE)?;
    if bytes.len() as u64 > SMALL {
        return Ok(None);
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(None);
    };
    let Some(code) = value.get("code").and_then(|code| code.as_str()) else {
        return Ok(None);
    };
    Ok(match code {
        "two_factor_required" => Some(Error::coded(
            401,
            "Enter your authenticator or recovery code.",
            "two_factor_required",
        )),
        "invalid_two_factor" => Some(Error::coded(
            401,
            "Invalid authenticator or recovery code.",
            "invalid_two_factor",
        )),
        _ => None,
    })
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Error {}

pub struct Client {
    pub info: Info,
    http: Http,
    base: String,
    auth: HeaderValue,
}

fn build_http(builder: reqwest::blocking::ClientBuilder, secure: bool) -> Result<Http, Error> {
    builder
        .https_only(secure)
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| OFFLINE)
}

fn pooled_http(secure: bool) -> Result<Http, Error> {
    // Only transport settings and sockets are shared. Discovery runs on every
    // exchange, and authorization is attached to individual workspace requests.
    static HTTPS: OnceLock<Http> = OnceLock::new();
    static LOOPBACK: OnceLock<Http> = OnceLock::new();
    let pool = if secure { &HTTPS } else { &LOOPBACK };
    if let Some(http) = pool.get() {
        return Ok(http.clone());
    }
    let http = build_http(Http::builder(), secure)?;
    Ok(pool.get_or_init(|| http).clone())
}

fn open(url: &str) -> Result<(Http, String), Error> {
    let validated = origin(url).map_err(|_| Error(BAD_ORIGIN, None, None))?;
    let base = format!("{validated}/v1");
    let http = pooled_http(validated.starts_with("https://"))?;
    Ok((http, base))
}

fn check_info(info: Info, expected_instance: Option<&str>) -> Result<Info, Error> {
    if !valid_id(&info.instance_id) {
        return Err(INVALID);
    }
    if expected_instance.is_some_and(|id| id != info.instance_id) {
        return Err(Error(
            "The server identity changed. Check with your administrator.",
            None,
            None,
        ));
    }
    if !info.versions.contains(&API_VERSION) {
        return Err(Error(
            "The server and this app need a common API version. Check for updates.",
            None,
            None,
        ));
    }
    Ok(info)
}

impl Client {
    pub fn new(url: &str, key: &str, expected_instance: Option<&str>) -> Result<Self, Error> {
        Self::connect(pooled_http, url, key, expected_instance, |request| {
            fetch(request, SMALL)
        })
    }

    /// Read public server discovery without authenticating.
    pub fn probe(url: &str, expected_instance: Option<&str>) -> Result<Info, Error> {
        let (http, base) = open(url)?;
        let info: Info = fetch(http.get(format!("{base}/info")), SMALL)?;
        check_info(info, expected_instance)
    }

    /// Complete first-run server setup and return the new session.
    pub fn setup(url: &str, req: &SetupRequest) -> Result<(Info, AuthSession), Error> {
        let (http, base) = open(url)?;
        let mut info: Info = fetch(http.get(format!("{base}/info")), SMALL)?;
        info = check_info(info, None)?;
        let body = serde_json::to_vec(req).map_err(|_| INVALID)?;
        let response = http
            .post(format!("{base}/auth/setup"))
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .map_err(|_| OFFLINE)?;
        let code = response.status().as_u16();
        if !response.status().is_success() {
            return Err(Error::http(code));
        }
        let session: AuthSession = decode(response, SMALL)?;
        info.setup_required = false;
        Ok((info, session))
    }

    /// Sign in with email and password and return the server info and session.
    pub fn login(
        url: &str,
        expected_instance: Option<&str>,
        req: &LoginRequest,
    ) -> Result<(Info, AuthSession), Error> {
        let (http, base) = open(url)?;
        let info: Info = fetch(http.get(format!("{base}/info")), SMALL)?;
        let info = check_info(info, expected_instance)?;
        let body = serde_json::to_vec(req).map_err(|_| INVALID)?;
        let response = http
            .post(format!("{base}/auth/login"))
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .map_err(|_| OFFLINE)?;
        let code = response.status().as_u16();
        if !response.status().is_success() {
            if code == 401
                && let Some(error) = coded_error(response)?
            {
                return Err(error);
            }
            return Err(if code == 401 {
                Error("Invalid email or password.", Some(401), None)
            } else {
                Error::http(code)
            });
        }
        let session: AuthSession = decode(response, SMALL)?;
        Ok((info, session))
    }

    fn connect(
        transport: impl FnOnce(bool) -> Result<Http, Error>,
        url: &str,
        key: &str,
        expected_instance: Option<&str>,
        discover: impl FnOnce(RequestBuilder) -> Result<Info, Error>,
    ) -> Result<Self, Error> {
        let validated = origin(url).map_err(|_| Error(BAD_ORIGIN, None, None))?;
        let base = format!("{validated}/v1");
        let http = transport(validated.starts_with("https://"))?;
        let info = check_info(
            discover(http.get(format!("{base}/info")))?,
            expected_instance,
        )?;
        let invalid_key = Error("Enter a valid API key.", None, None);
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err(invalid_key);
        }
        let mut auth = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| invalid_key)?;
        auth.set_sensitive(true);
        Ok(Self {
            info,
            http,
            base,
            auth,
        })
    }

    fn request_v1(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header(AUTHORIZATION, self.auth.clone())
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.request_v1(method, &format!("/workspaces{path}"))
    }

    pub fn memberships(&self) -> Result<Memberships, Error> {
        let list: Memberships = fetch(self.request(Method::GET, ""), ITEM)?;
        let mut ids = BTreeSet::new();
        if !valid_id(&list.member_id)
            || list
                .workspaces
                .iter()
                .any(|w| !valid_id(&w.id) || !ids.insert(&w.id))
        {
            return Err(INVALID);
        }
        Ok(list)
    }

    fn authenticated_empty(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<(), Error> {
        let mut request = self.request_v1(method, path);
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body);
        }
        let response = request.send().map_err(|_| OFFLINE)?;
        if !response.status().is_success() {
            return Err(Error::http(response.status().as_u16()));
        }
        Ok(())
    }

    pub fn logout(&self) -> Result<(), Error> {
        self.authenticated_empty(Method::POST, "/auth/logout", None)
    }

    pub fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
        otp: Option<&str>,
    ) -> Result<(), Error> {
        let body = serde_json::to_vec(&ChangePasswordRequest {
            current_password: current_password.to_owned(),
            new_password: new_password.to_owned(),
            otp: otp.map(str::to_owned),
        })
        .map_err(|_| INVALID)?;
        let response = self
            .request_v1(Method::POST, "/account/password")
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .map_err(|_| OFFLINE)?;
        let code = response.status().as_u16();
        if response.status().is_success() {
            return Ok(());
        }
        if code == 401
            && let Some(error) = coded_error(response)?
        {
            return Err(error);
        }
        Err(match code {
            422 => Error("Current password is incorrect.", Some(422), None),
            400 => Error(
                "Password must be between 8 and 256 characters.",
                Some(400),
                None,
            ),
            _ => Error::http(code),
        })
    }

    pub fn list_keys(&self) -> Result<Vec<AccountKey>, Error> {
        let keys: Vec<AccountKey> = fetch(self.request_v1(Method::GET, "/account/keys"), SNAPSHOT)?;
        if keys.iter().any(|key| !valid_id(&key.id)) {
            return Err(INVALID);
        }
        Ok(keys)
    }

    pub fn create_key(&self, label: Option<&str>, days: Option<i64>) -> Result<CreatedKey, Error> {
        let body = serde_json::to_vec(&CreateKeyRequest {
            label: label.map(str::to_owned),
            days,
        })
        .map_err(|_| INVALID)?;
        let created: CreatedKey = fetch(
            self.request_v1(Method::POST, "/account/keys")
                .header(CONTENT_TYPE, "application/json")
                .body(body),
            SMALL,
        )?;
        if !valid_id(&created.id)
            || created.key.len() <= created.id.len() + 1
            || !created.key.starts_with(&format!("{}.", created.id))
        {
            return Err(INVALID);
        }
        Ok(created)
    }

    pub fn revoke_key(&self, id: &str) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(INVALID_ID);
        }
        self.authenticated_empty(Method::DELETE, &format!("/account/keys/{id}"), None)
    }

    pub fn create_workspace(&self, name: &str, default_role: Role) -> Result<Assignment, Error> {
        let body = serde_json::to_vec(&CreateWorkspaceRequest {
            name: name.to_owned(),
            default_role,
        })
        .map_err(|_| INVALID)?;
        let assignment: Assignment = fetch(
            self.request_v1(Method::POST, "/workspaces")
                .header(CONTENT_TYPE, "application/json")
                .body(body),
            SMALL,
        )?;
        if !valid_id(&assignment.id) {
            return Err(INVALID);
        }
        Ok(assignment)
    }

    pub fn update_workspace(
        &self,
        workspace: &str,
        name: Option<&str>,
        default_role: Option<Role>,
    ) -> Result<Assignment, Error> {
        if !valid_id(workspace) {
            return Err(INVALID_ID);
        }
        let body = serde_json::to_vec(&UpdateWorkspaceRequest {
            name: name.map(str::to_owned),
            default_role,
        })
        .map_err(|_| INVALID)?;
        let assignment: Assignment = fetch(
            self.request_v1(Method::PATCH, &format!("/workspaces/{workspace}"))
                .header(CONTENT_TYPE, "application/json")
                .body(body),
            SMALL,
        )?;
        if assignment.id != workspace {
            return Err(INVALID);
        }
        Ok(assignment)
    }

    pub fn workspace_access(&self, workspace: &str) -> Result<WorkspaceAccess, Error> {
        if !valid_id(workspace) {
            return Err(INVALID_ID);
        }
        let access: WorkspaceAccess = fetch(
            self.request_v1(Method::GET, &format!("/workspaces/{workspace}/members")),
            SNAPSHOT,
        )?;
        if access.workspace_id != workspace {
            return Err(INVALID);
        }
        Ok(access)
    }

    pub fn invite_member(
        &self,
        workspace: &str,
        email: &str,
        role: Option<Role>,
    ) -> Result<WorkspaceMember, Error> {
        if !valid_id(workspace) {
            return Err(INVALID_ID);
        }
        let body = serde_json::to_vec(&InviteMemberRequest {
            email: email.to_owned(),
            role,
        })
        .map_err(|_| INVALID)?;
        let response = self
            .request_v1(Method::POST, &format!("/workspaces/{workspace}/members"))
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .map_err(|_| OFFLINE)?;
        let code = response.status().as_u16();
        if !response.status().is_success() {
            return Err(match code {
                404 => Error("No active user found with that email.", Some(404), None),
                409 => Error(
                    "That user already has access to this collection.",
                    Some(409),
                    None,
                ),
                _ => Error::http(code),
            });
        }
        let member: WorkspaceMember = decode(response, SMALL)?;
        if !valid_id(&member.member_id) {
            return Err(INVALID);
        }
        Ok(member)
    }

    pub fn update_member_role(
        &self,
        workspace: &str,
        member_id: &str,
        role: Option<Role>,
    ) -> Result<WorkspaceMember, Error> {
        if !valid_id(workspace) || !valid_id(member_id) {
            return Err(INVALID_ID);
        }
        let body = serde_json::to_vec(&UpdateMemberRoleRequest { role }).map_err(|_| INVALID)?;
        let member: WorkspaceMember = fetch(
            self.request_v1(
                Method::PATCH,
                &format!("/workspaces/{workspace}/members/{member_id}"),
            )
            .header(CONTENT_TYPE, "application/json")
            .body(body),
            SMALL,
        )?;
        if member.member_id != member_id {
            return Err(INVALID);
        }
        Ok(member)
    }

    pub fn remove_member(&self, workspace: &str, member_id: &str) -> Result<(), Error> {
        if !valid_id(workspace) || !valid_id(member_id) {
            return Err(INVALID_ID);
        }
        self.authenticated_empty(
            Method::DELETE,
            &format!("/workspaces/{workspace}/members/{member_id}"),
            None,
        )
    }

    fn snapshot_request(
        &self,
        workspace: &str,
        known: Option<u64>,
    ) -> Result<RequestBuilder, Error> {
        if !valid_id(workspace) {
            return Err(INVALID_ID);
        }
        let request = self.request(Method::GET, &format!("/{workspace}"));
        Ok(match known {
            Some(revision) => request.header(IF_NONE_MATCH, format!("\"workspace-{revision}\"")),
            None => request,
        })
    }

    pub fn snapshot(&self, workspace: &str) -> Result<Snapshot, Error> {
        let copy = fetch(self.snapshot_request(workspace, None)?, SNAPSHOT)?;
        check_snapshot(&copy).map_err(|_| INVALID)?;
        Ok(copy)
    }

    pub fn snapshot_if_changed(
        &self,
        workspace: &str,
        known: Option<u64>,
    ) -> Result<Option<Snapshot>, Error> {
        let request = self.snapshot_request(workspace, known)?;
        let response = request.send().map_err(|_| OFFLINE)?;
        if known.is_some() && response.status().as_u16() == 304 {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(Error::http(response.status().as_u16()));
        }
        let copy: Snapshot = decode(response, SNAPSHOT)?;
        check_snapshot(&copy).map_err(|_| INVALID)?;
        Ok(Some(copy))
    }

    pub fn item(&self, workspace: &str, id: &str) -> Result<VersionedItem, Error> {
        if !valid_id(workspace) || !valid_id(id) {
            return Err(INVALID_ID);
        }
        let entry: VersionedItem = fetch(
            self.request(Method::GET, &format!("/{workspace}/items/{id}")),
            ITEM,
        )?;
        if entry.id != id {
            return Err(INVALID);
        }
        check_entry(&entry).map_err(|_| INVALID)?;
        Ok(entry)
    }

    pub fn revisions(&self, workspace: &str, before: Option<u64>) -> Result<Vec<Revision>, Error> {
        if !valid_id(workspace) {
            return Err(INVALID_ID);
        }
        let mut path = format!("/{workspace}/revisions?limit={PAGE}");
        if let Some(id) = before {
            path.push_str(&format!("&before={id}"));
        }
        let page: Vec<Revision> = fetch(self.request(Method::GET, &path), SNAPSHOT)?;
        if page.len() > PAGE {
            return Err(INVALID);
        }
        let mut upper = before;
        for row in &page {
            if row.revision == 0
                || upper.is_some_and(|id| row.revision >= id)
                || (row.action == Action::Delete) != row.entry.item.is_none()
            {
                return Err(INVALID);
            }
            check_entry(&row.entry).map_err(|_| INVALID)?;
            upper = Some(row.revision);
        }
        Ok(page)
    }

    pub fn send(&self, workspace: &str, op: &Operation) -> Result<Receipt, Error> {
        let receipt: Receipt = fetch(self.write_request(workspace, op)?, SMALL)?;
        if receipt.revision == 0
            || receipt.version == 0
            || receipt.version < op.version.unwrap_or(0)
        {
            return Err(INVALID);
        }
        Ok(receipt)
    }

    fn write_request(&self, workspace: &str, op: &Operation) -> Result<RequestBuilder, Error> {
        let change = &op.mutation;
        if !valid_id(workspace) || !valid_id(&op.id) || !valid_id(&change.operation_id) {
            return Err(INVALID_ID);
        }
        let invalid = Error(
            "Invalid workspace change. Check the saved item.",
            None,
            None,
        );
        if let Some(item) = &change.item {
            check_item(&op.id, item)
                .map_err(|_| Error("Check the shared fields before saving.", None, None))?;
        }
        let method = match (change.action, op.version, change.item.is_some()) {
            (Action::Create, None, true) => Method::PUT,
            (Action::Update | Action::Restore, Some(1..), true) => Method::PATCH,
            (Action::Delete, Some(1..), false) => Method::DELETE,
            _ => return Err(invalid),
        };
        let request = self.request(method, &format!("/{workspace}/items/{}", op.id));
        let request = match op.version {
            None => request.header(IF_NONE_MATCH, "*"),
            Some(version) => request.header(IF_MATCH, format!("\"{version}\"")),
        };
        Ok(request
            .header(CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(change).map_err(|_| invalid)?))
    }
}

fn fetch<T: DeserializeOwned>(request: RequestBuilder, cap: u64) -> Result<T, Error> {
    let response = request.send().map_err(|_| OFFLINE)?;
    if !response.status().is_success() {
        return Err(Error::http(response.status().as_u16()));
    }
    decode(response, cap)
}

fn decode<T: DeserializeOwned>(input: impl Read, cap: u64) -> Result<T, Error> {
    let mut bytes = Vec::new();
    input
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OFFLINE)?;
    if bytes.len() as u64 > cap {
        return Err(Error(
            "The workspace server response is too large.",
            None,
            None,
        ));
    }
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}

#[cfg(test)]
mod tests;
