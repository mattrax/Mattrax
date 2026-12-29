//! Typed error responses for each endpoint.
//!
//! A server error is an RFC 9457 `application/problem+json` body. Each endpoint
//! has its own enum so the CLI matches the codes that endpoint can return, and
//! every enum includes the shared `CommonError` cases and an `Unrecognised`
//! variant for a newer server. All errors decode by their `code` field.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AuditQueryIssue, Issue};
use mttx_domain::TenantId;

const PROBLEM_JSON: &str = "application/problem+json";

const INTERNAL_ERROR_DESCRIPTION: &str = "The server failed unexpectedly. The detail says what failed; retry later, and report it if it keeps happening.";

/// The status a ruse endpoint's undecodable request gets when the endpoint declares no response for it.
pub(crate) const DECODE_ERROR_DEFAULT: &str = "The request could not be decoded.";

/// What a `400` means for an endpoint whose path, query, headers or body are decoded.
pub(crate) const DECODE_ERROR_DESCRIPTION: &str = "The request is malformed: a path parameter, query parameter, header or body could not be decoded. The body is a `DecodeError` with a `message` and the `location` that failed (`path`, `query`, `headers` or `body`). Fix that part and retry.";

/// One error an endpoint can send: its wire code, the status it is sent with and when it happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorInfo {
    /// The `code` the problem carries.
    pub code: &'static str,
    /// The HTTP status the error is sent with.
    pub status: u16,
    /// When the error happens, what it means and what the caller should do.
    pub description: &'static str,
}

/// A typed error response, decoded by its `code`. Every endpoint's error enum implements it.
pub trait EndpointError: Sized {
    /// Every error the endpoint can send, in declaration order, including the shared classes and `internal-error`.
    const ERRORS: &'static [ErrorInfo];
    /// The media type the error body is sent as.
    const MEDIA_TYPE: &'static str = PROBLEM_JSON;
    /// The wire code, empty when this version doesn't recognise it.
    fn code(&self) -> &'static str;
    /// The human-readable detail from the problem, when there is one.
    fn detail(&self) -> &str;
    /// The issue list on a validation or warning error, when present.
    fn issues(&self) -> &[Issue];
    /// A failure whose body isn't one of this endpoint's errors, with the body as its detail.
    fn http_error(detail: String) -> Self;
    /// Whether the server needs the caller to sign in again.
    fn is_session_expired(&self) -> bool {
        self.code() == "session-expired"
    }
}

trait FieldIssues {
    fn field_issues(&self) -> Option<&[Issue]>;
}

impl FieldIssues for Vec<Issue> {
    fn field_issues(&self) -> Option<&[Issue]> {
        Some(self)
    }
}

impl<T> FieldIssues for Option<T> {
    fn field_issues(&self) -> Option<&[Issue]> {
        None
    }
}

impl FieldIssues for AuditQueryIssue {
    fn field_issues(&self) -> Option<&[Issue]> {
        None
    }
}

macro_rules! endpoint_error {
    (@classes $name:ident [] [$($entries:tt)*]) => {
        endpoint_error!(@define $name [$($entries)*]);
    };
    (@classes $name:ident [session $($rest:ident)*] [$($entries:tt)*]) => {
        endpoint_error!(@classes $name [$($rest)*] [
            $($entries)*
            "unauthorized" => Unauthorized {} @ 401 : "The request has no usable credential: the `Authorization` header is missing, malformed or uses an unsupported scheme, or a DPoP token arrived without its proof. Sign in again and retry.",
            "session-expired" => SessionExpired { tenant: Option<TenantId>, provider: Option<String> } @ 401 : "The sign-in no longer grants access, or it has expired. Sign in again, through the provider named in `provider` for the tenant in `tenant` when they are present, then retry.",
            "session-revoked" => SessionRevoked {} @ 401 : "The session was signed out or revoked, for example from another device. Sign in again.",
            "origin-mismatch" => OriginMismatch {} @ 403 : "The request's `Origin` isn't this server's origin, so the browser request was refused. Send it from the server's own origin.",
            "session-refreshing" => SessionRefreshing {} @ 503 : "Another request is renewing this session with the identity provider. Wait for the `Retry-After` delay, then retry.",
            "idp-unavailable" => IdpUnavailable {} @ 503 : "The identity provider couldn't be reached to check this session, so it can't be confirmed right now. Retry shortly; the sign-in itself isn't rejected.",
        ]);
    };
    (@classes $name:ident [tenant $($rest:ident)*] [$($entries:tt)*]) => {
        endpoint_error!(@classes $name [session $($rest)*] [
            $($entries)*
            "invalid-tenant" => InvalidTenant {} @ 400 : "The tenant ID in the path isn't a valid tenant ID. Use the tenant's ID from its configuration or the tenant list.",
            "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server, or it was deleted and this endpoint doesn't reach deleted tenants. Check the tenant ID.",
            "no-access" => NoAccess {} @ 403 : "This sign-in matches no entry in the tenant's access rules. Ask a tenant administrator to grant it access in the tenant's configuration.",
            "not-allowed" => NotAllowed {} @ 403 : "This token matches no entry in the tenant's access rules. Use a token from a provider the tenant accepts.",
            "insufficient-permission" => InsufficientPermission {} @ 403 : "The caller lacks a permission this endpoint needs in the tenant. The detail names it; ask an administrator to grant that permission.",
        ]);
    };
    ($name:ident [$($class:ident)*] { $($entry:tt)* }) => {
        endpoint_error!(@classes $name [$($class)*] [$($entry)*]);
    };
    (@define $name:ident [$( $code:literal => $variant:ident { $($field:ident : $ty:ty),* $(,)? } @ $status:literal : $description:literal, )*]) => {
        /// A typed error response, decoded by its `code`.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
        #[serde(tag = "code")]
        pub enum $name {
            $(
                #[doc = $description]
                #[serde(rename = $code)]
                $variant {
                    #[serde(default)]
                    detail: String,
                    $( #[serde(default)] $field: $ty, )*
                },
            )*
            /// The server failed unexpectedly. The detail says what failed; retry later, and report it if it keeps happening.
            #[serde(rename = "internal-error")]
            InternalError {
                #[serde(default)]
                detail: String,
            },
            /// Client-side only: the response wasn't one of this endpoint's typed errors, so the detail carries its status and text. The server never sends this code.
            #[serde(rename = "http-error")]
            HttpError {
                #[serde(default)]
                detail: String,
            },
            /// Client-side only: the server sent a code this version of mttx doesn't define, so the failure can't be described. Upgrade mttx.
            #[serde(other)]
            Unrecognised,
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.detail())
            }
        }

        impl std::error::Error for $name {}

        impl $name {
            /// The shared error this is, when it is one every endpoint can return.
            pub fn common(&self) -> Option<CommonError> {
                match self {
                    Self::InternalError { detail, .. } => Some(CommonError::InternalError {
                        detail: detail.clone(),
                    }),
                    Self::HttpError { detail, .. } => Some(CommonError::HttpError {
                        detail: detail.clone(),
                    }),
                    _ => None,
                }
            }
        }

        impl EndpointError for $name {
            const ERRORS: &'static [ErrorInfo] = &[
                $( ErrorInfo { code: $code, status: $status, description: $description }, )*
                ErrorInfo { code: "internal-error", status: 500, description: INTERNAL_ERROR_DESCRIPTION },
            ];

            fn code(&self) -> &'static str {
                match self {
                    $( Self::$variant { .. } => $code, )*
                    Self::InternalError { .. } => "internal-error",
                    Self::HttpError { .. } => "http-error",
                    Self::Unrecognised => "",
                }
            }

            fn detail(&self) -> &str {
                match self {
                    $( Self::$variant { detail, .. } => detail, )*
                    Self::InternalError { detail, .. } => detail,
                    Self::HttpError { detail, .. } => detail,
                    Self::Unrecognised => "the server returned an error this version of mttx doesn't recognise; upgrade mttx",
                }
            }

            fn issues(&self) -> &[Issue] {
                match self {
                    $(
                        Self::$variant { $($field,)* .. } => {
                            $( if let Some(issues) = FieldIssues::field_issues($field) { return issues; } )*
                            &[]
                        }
                    )*
                    Self::InternalError { .. } | Self::HttpError { .. } | Self::Unrecognised => &[],
                }
            }

            fn http_error(detail: String) -> Self {
                Self::HttpError { detail }
            }
        }
    };
}

macro_rules! error_operations {
    ($( $operation:literal => $error:ident ),* $(,)?) => {
        /// Every typed error schema, so the OpenAPI document lists them.
        pub const ERROR_SCHEMAS: &[ruse::Schema] = &[
            ruse::Schema::of::<CommonError>(),
            $( ruse::Schema::of::<$error>(), )*
        ];

        /// The schema, error metadata and body media type an operation's error responses use.
        fn error_spec(operation: &str) -> Option<ErrorSpec> {
            let name = operation.rsplit('.').next().unwrap_or(operation);
            match name {
                $( $operation => Some(ErrorSpec {
                    schema: stringify!($error),
                    errors: <$error as EndpointError>::ERRORS,
                    media_type: <$error as EndpointError>::MEDIA_TYPE,
                }), )*
                _ => None,
            }
        }
    };
}

/// The error metadata one operation's typed errors are described by, or `None` when it has none.
pub fn operation_errors(operation: &str) -> Option<&'static [ErrorInfo]> {
    error_spec(operation).map(|spec| spec.errors)
}

/// What the OpenAPI transform needs to describe one operation's typed errors.
struct ErrorSpec {
    schema: &'static str,
    errors: &'static [ErrorInfo],
    media_type: &'static str,
}

endpoint_error!(CommonError [] {});

endpoint_error!(ListTenantsError [session] {});
endpoint_error!(CreateTenantError [] {
    "tenant-creation-off" => TenantCreationOff {} @ 403 : "This server doesn't allow creating tenants (`MATTRAX_TENANT_CREATORS` is `none`). Ask the server operator to allow it.",
    "invalid-tenant" => InvalidTenant { issues: Vec<Issue> } @ 422 : "The tenant's name or ID is invalid, so nothing was created. `issues` names each field; fix them and retry.",
    "invalid-grant" => InvalidGrant {} @ 401 : "The creation grant is invalid, expired, already used, or was issued for another server. Request a new grant and retry.",
    "creator-not-allowed" => CreatorNotAllowed {} @ 403 : "The account or setup secret isn't allowed to create tenants on this server. Use one listed in `MATTRAX_TENANT_CREATORS`.",
    "config-required" => ConfigRequired {} @ 422 : "A setup secret needs the genesis configuration in `config`. Send the configuration with the request and retry.",
    "invalid-config" => InvalidConfig { issues: Vec<Issue> } @ 422 : "The genesis configuration fails validation, so nothing was created. `issues` lists each problem with the JSON pointer of its field; fix them and retry.",
    "tenant-id-taken" => TenantIdTaken {} @ 409 : "Another creator already owns this tenant ID. Choose a different ID.",
    "services-unavailable" => ServicesUnavailable {} @ 503 : "Mattrax Cloud Services couldn't check the creation grant. Try again shortly.",
});
endpoint_error!(GetTenantError [tenant] {});
endpoint_error!(DeleteTenantError [tenant] {});
endpoint_error!(RestoreTenantError [tenant] {
    "not-deleted" => NotDeleted {} @ 409 : "The tenant is active, so there is nothing to restore. Don't restore it again.",
    "tenant-expired" => TenantExpired {} @ 410 : "The tenant was deleted and its restore window has passed, so it can't be restored; it is being purged.",
});

endpoint_error!(UploadBlobError [] {
    "blob-route-disabled" => BlobRouteDisabled {} @ 404 : "This server doesn't accept blob uploads directly, so the URL isn't served. Upload through the upload targets the deployment's uploads listed.",
    "invalid-blob-token" => InvalidBlobToken {} @ 403 : "The upload URL's token is expired, malformed or was issued for another file. Request a new upload URL and retry.",
    "hash-mismatch" => HashMismatch {} @ 422 : "The uploaded bytes don't match the file's expected SHA-256 hash or size, so the file wasn't stored. Upload it again.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server. Check the tenant ID in the upload URL.",
    "upload-not-found" => UploadNotFound {} @ 404 : "This upload was discarded or never started. Request a new upload and retry.",
});
endpoint_error!(DownloadBlobError [] {
    "blob-route-disabled" => BlobRouteDisabled {} @ 404 : "This server doesn't serve blob downloads directly, so the URL isn't served. Download through the storage URLs from the files API.",
    "invalid-blob-token" => InvalidBlobToken {} @ 403 : "The download URL's token is expired, malformed or was issued for another file. Request a new download URL and retry.",
    "file-not-found" => FileNotFound {} @ 404 : "The file for this download link is not stored, so it can't be downloaded. Request a new link from the deployment's downloads endpoint.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server. Check the tenant ID in the download URL.",
});

endpoint_error!(CreateDeploymentError [tenant] {
    "invalid-config" => InvalidConfig { issues: Vec<Issue> } @ 422 : "The configuration fails validation, so no deployment was created. `issues` lists each problem with the JSON pointer of its field; fix them and create the deployment again.",
    "invalid-secrets" => InvalidSecrets { issues: Vec<Issue> } @ 422 : "A secret reference doesn't name the latest live version of an existing secret, so no deployment was created. `issues` lists each reference; point it at the latest version and retry.",
    "missing-apns" => MissingApns { issues: Vec<Issue> } @ 422 : "Apple policies or enrollment need an APNs certificate the tenant doesn't have yet. Run `mttx apple apns setup`, then create the deployment again.",
});
endpoint_error!(RefreshDeploymentUploadsError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404 : "The tenant has no draft deployment with this ID. It was committed, it expired, or it never existed; create a new deployment.",
    "draft-incomplete" => DraftIncomplete {} @ 409 : "The draft's stored configuration or a compiled object it depends on was removed, so the draft can't be completed. Create the deployment again.",
});
endpoint_error!(CommitDeploymentError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404 : "The tenant has no draft deployment with this ID. It expired, or it never existed; create a new deployment.",
    "already-committed" => AlreadyCommitted {} @ 409 : "This deployment was already committed, so there is nothing to commit. Approve it to activate it.",
    "missing-files" => MissingFiles { issues: Vec<Issue> } @ 422 : "The draft references files that haven't been uploaded yet, so it isn't committed. `issues` lists their hashes; upload them through the draft's upload targets, refresh them if needed, then commit again.",
    "hash-mismatch" => HashMismatch {} @ 422 : "A referenced file was uploaded with different content than its hash and size, so the draft isn't committed. Upload that file again.",
    "invalid-config" => InvalidConfig { issues: Vec<Issue> } @ 422 : "The draft's configuration could not be compiled against its files, so it isn't committed. `issues` lists each problem; fix the configuration and create a new deployment.",
    "missing-apns" => MissingApns { issues: Vec<Issue> } @ 422 : "Apple policies or enrollment need an APNs certificate the tenant doesn't have yet. Run `mttx apple apns setup`, then commit again.",
    "draft-incomplete" => DraftIncomplete {} @ 409 : "The draft's stored configuration or a compiled object it depends on was removed before it was committed, so it can't be committed. Create the deployment again.",
});
endpoint_error!(CreateDeploymentDownloadsError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404 : "The tenant has no committed deployment with this ID. Drafts can't be downloaded; commit the deployment first.",
    "file-not-found" => FileNotFound {} @ 404 : "A requested file isn't referenced by this deployment, or isn't stored. `detail` names the file.",
});
endpoint_error!(GetDomainsError [tenant] {});
endpoint_error!(GetDomainStatusError [tenant] {
    "invalid-domain" => InvalidDomain { issues: Vec<Issue> } @ 400 : "The domain or management host in the request isn't a valid DNS name. `issues` names the field; send a valid name.",
});
endpoint_error!(ListDeploymentsError [tenant] {});
endpoint_error!(GetDeploymentError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404 : "The tenant has no deployment with this version. List the tenant's deployments to find the version.",
});
endpoint_error!(GetDeploymentConfigError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404 : "The tenant has no deployment with this version. List the tenant's deployments to find the version.",
});
endpoint_error!(ApproveDeploymentError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404 : "The tenant has no deployment with this version. List the tenant's deployments to find the version.",
    "approver-locked-out" => ApproverLockedOut {} @ 409 : "Approving would remove your own access to the tenant or your `deployments:approve` permission. Have another administrator approve it, or change the access rules first.",
    "unacknowledged-warnings" => UnacknowledgedWarnings { issues: Vec<Issue> } @ 409 : "The deployment has warnings that must be acknowledged, so it isn't approved. `issues` lists them; approve again with `force` set to acknowledge them.",
    "domain-unverified" => DomainUnverified {} @ 409 : "The tenant's domain or management host doesn't yet have the `_mattrax` TXT record containing the tenant ID. Add the record, wait for DNS to update, then approve again.",
    "domain-taken" => DomainTaken {} @ 409 : "Another tenant already uses this domain or management host. Remove it from this tenant's configuration before approving.",
    "already-active" => AlreadyActive {} @ 409 : "This deployment is already the active version, so there is nothing to approve.",
});

endpoint_error!(ListSecretsError [tenant] {});
endpoint_error!(CreateSecretVersionError [tenant] {
    "invalid-secret" => InvalidSecret {} @ 422 : "The secret value isn't allowed: it is too large, or isn't UTF-8 text without NUL bytes. Send a different value; `detail` names the rule.",
});
endpoint_error!(GetSecretError [tenant] {
    "secret-not-found" => SecretNotFound {} @ 404 : "The tenant has no secret with this name. List the tenant's secrets to find the name.",
});
endpoint_error!(DeleteSecretError [tenant] {
    "secret-not-found" => SecretNotFound {} @ 404 : "The tenant has no secret with this name, or it was already deleted. List the tenant's secrets to find the name.",
});

endpoint_error!(ListDevicesError [tenant] {
    "invalid-cursor" => InvalidCursor {} @ 400 : "The `cursor` isn't one a previous page returned. Start again without a cursor.",
});
endpoint_error!(GetDeviceError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404 : "The tenant has no device with this ID. List the tenant's devices to find it.",
});
endpoint_error!(ListDeviceActionsError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404 : "The tenant has no device with this ID. List the tenant's devices to find it.",
    "invalid-cursor" => InvalidCursor {} @ 400 : "The `cursor` isn't one a previous page returned. Start again without a cursor.",
});
endpoint_error!(CreateDeviceActionError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404 : "The tenant has no device with this ID. List the tenant's devices to find it.",
    "action-pending" => ActionPending {} @ 409 : "An action of this kind is already pending on the device. Wait for it to finish, or cancel it, before queuing another.",
    "action-unsupported" => ActionUnsupported {} @ 409 : "The device's platform or management mode doesn't support this action. The detail says why.",
});
endpoint_error!(GetDeviceActionError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404 : "The tenant has no device with this ID. List the tenant's devices to find it.",
    "action-not-found" => ActionNotFound {} @ 404 : "The device has no action with this ID. List the device's actions to find it.",
});
endpoint_error!(CancelDeviceActionError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404 : "The tenant has no device with this ID. List the tenant's devices to find it.",
    "action-not-found" => ActionNotFound {} @ 404 : "The device has no action with this ID. List the device's actions to find it.",
    "action-already-delivered" => ActionAlreadyDelivered {} @ 409 : "The device has received the action, so it can't be cancelled. Wait for its result instead.",
    "action-not-cancellable" => ActionNotCancellable {} @ 409 : "The action has already failed or been cancelled, so there is nothing to cancel.",
});
endpoint_error!(ListAuditEventsError [tenant] {
    "invalid-audit-query" => InvalidAuditQuery { query: AuditQueryIssue } @ 400 : "The `q` filter isn't valid, so no events were listed. `query` gives the position of the problem and a suggestion when a spelling is close; fix the filter and retry.",
    "invalid-cursor" => InvalidCursor {} @ 400 : "The `cursor` isn't one a previous page returned. Start again without a cursor.",
});
endpoint_error!(GetAuditEventError [tenant] {
    "audit-event-not-found" => AuditEventNotFound {} @ 404 : "The tenant has no audit event with this ID. List the audit events to find it.",
});
endpoint_error!(StreamAuditEventsError [tenant] {
    "invalid-audit-query" => InvalidAuditQuery { query: AuditQueryIssue } @ 400 : "The `q` filter isn't valid, so the stream wasn't started. `query` gives the position of the problem and a suggestion when a spelling is close; fix the filter and connect again.",
});
endpoint_error!(DeleteDeviceError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404 : "The tenant has no device with this ID, or it was already deleted. List the tenant's devices to find it.",
    "device-still-managed" => DeviceStillManaged {} @ 409 : "The device is still enrolled. Unenroll it with a device action, then delete it.",
});

endpoint_error!(GetAuthProvidersError [] {
    "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server. Check the tenant ID.",
});
endpoint_error!(PostSsoStartError [] {
    "invalid-provider" => InvalidProvider {} @ 400 : "The provider ID is malformed, or the provider's configuration is invalid. The detail names the problem; send a provider ID from the sign-in options.",
    "invalid-return-to" => InvalidReturnTo {} @ 400 : "The `return_to` location isn't a path on this server. Send a path on the server's own origin.",
    "tenant-required" => TenantRequired {} @ 400 : "This provider is a tenant provider, so the request must name its tenant in `tenant`. Send the tenant and retry.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server. Check the tenant ID.",
    "provider-not-found" => ProviderNotFound {} @ 404 : "The tenant has no provider with this ID, or Mattrax SSO is off on this server. Send a provider ID from the sign-in options.",
    "provider-not-offered" => ProviderNotOffered {} @ 403 : "The tenant doesn't accept sign-in with Mattrax SSO. Ask an administrator to allow it or use another provider.",
    "origin-mismatch" => OriginMismatch {} @ 403 : "The request's `Origin` isn't this server's origin, so sign-in was refused. Start sign-in from the server's own origin.",
    "idp-unavailable" => IdpUnavailable {} @ 502 : "The identity provider couldn't be reached to start sign-in. Retry shortly.",
    "services-unavailable" => ServicesUnavailable {} @ 503 : "Mattrax Cloud Services is needed for Mattrax SSO and couldn't be reached. Try again shortly.",
});
endpoint_error!(GetSsoCallbackError [] {
    "invalid-provider" => InvalidProvider {} @ 400 : "The provider in the sign-in is malformed or its configuration is invalid. Start sign-in again; the detail names the problem.",
    "invalid-state" => InvalidState {} @ 400 : "The sign-in state is missing, expired, or was already used. Start sign-in again.",
    "invalid-response" => InvalidResponse {} @ 400 : "The identity provider's response is missing parameters or can't be read. Start sign-in again; if it keeps happening, check the provider's configuration.",
    "idp-rejected" => IdpRejected {} @ 401 : "The identity provider refused the sign-in, for example because the user cancelled or the token is invalid. The detail repeats its reason; try again or ask the identity administrator.",
    "idp-no-refresh-token" => IdpNoRefreshToken {} @ 401 : "The identity provider didn't issue the refresh token a session needs. Allow offline access for the Mattrax client at the provider, then sign in again.",
    "provider-removed" => ProviderRemoved {} @ 401 : "The provider was removed from the tenant's configuration during sign-in. Sign in again with another provider.",
    "sign-in-binding" => SignInBinding {} @ 401 : "The sign-in belongs to another browser or session. Finish it in the browser that started it.",
    "idp-unavailable" => IdpUnavailable {} @ 502 : "The identity provider couldn't be reached to finish sign-in. Retry shortly.",
    "services-unavailable" => ServicesUnavailable {} @ 503 : "Mattrax Cloud Services is needed to finish Mattrax SSO and couldn't be reached. Try again shortly.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server. Check the tenant ID.",
    "handoff-not-found" => HandoffNotFound {} @ 401 : "The device handoff this sign-in belongs to has ended or never existed. Start the device sign-in again.",
    "handoff-finished" => HandoffFinished {} @ 409 : "The device handoff was already decided. Start a new device sign-in.",
    "not-granted" => NotGranted {} @ 403 : "The signed-in identity isn't granted access to the tenant by its access rules. Ask an administrator to grant it access.",
});
endpoint_error!(PostSsoAcsError [] {
    "invalid-provider" => InvalidProvider {} @ 400 : "The provider in the sign-in is malformed or its configuration is invalid. Start sign-in again; the detail names the problem.",
    "invalid-state" => InvalidState {} @ 400 : "The sign-in state is missing, expired, or was already used. Start sign-in again.",
    "invalid-response" => InvalidResponse {} @ 400 : "The SAML response is missing parameters or can't be read. Start sign-in again; if it keeps happening, check the provider's configuration.",
    "saml-rejected" => SamlRejected {} @ 401 : "The SAML response was refused, for example because its signature, audience or validity window doesn't match the provider. Check the provider's certificate and entity ID in the tenant's configuration.",
    "provider-removed" => ProviderRemoved {} @ 401 : "The provider was removed from the tenant's configuration during sign-in. Sign in again with another provider.",
    "sign-in-binding" => SignInBinding {} @ 401 : "The sign-in belongs to another browser or session. Finish it in the browser that started it.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "No tenant with this ID exists on this server. Check the tenant ID.",
    "handoff-not-found" => HandoffNotFound {} @ 401 : "The device handoff this sign-in belongs to has ended or never existed. Start the device sign-in again.",
    "handoff-finished" => HandoffFinished {} @ 409 : "The device handoff was already decided. Start a new device sign-in.",
    "not-granted" => NotGranted {} @ 403 : "The signed-in identity isn't granted access to the tenant by its access rules. Ask an administrator to grant it access.",
});
endpoint_error!(GetSsoMetadataError [] {});
endpoint_error!(GetSessionError [session] {
    "session-required" => SessionRequired {} @ 401 : "This endpoint needs a session, and the request had none. Sign in first.",
});
endpoint_error!(DeleteSessionError [session] {});
endpoint_error!(GetHandoffError [] {
    "handoff-not-found" => HandoffNotFound {} @ 401 : "This device handoff has ended or never existed. Start the device sign-in again.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "The tenant this handoff is for no longer exists. Start the device sign-in again.",
});
endpoint_error!(ConfirmHandoffError [] {
    "origin-mismatch" => OriginMismatch {} @ 403 : "The request's `Origin` isn't this server's origin, so the handoff was refused. Confirm it from the server's own origin.",
    "handoff-not-found" => HandoffNotFound {} @ 401 : "This handoff has ended or never existed. Start the device sign-in again.",
    "handoff-changed" => HandoffChanged {} @ 409 : "The handoff changed while it was being confirmed. Reload it and confirm again.",
    "handoff-finished" => HandoffFinished {} @ 409 : "The handoff was already decided. Start a new device sign-in if the device still needs one.",
    "handoff-binding" => HandoffBinding {} @ 401 : "The handoff must be confirmed from the browser that signed in to it. Sign in in this browser first.",
    "handoff-not-signed-in" => HandoffNotSignedIn {} @ 400 : "Sign in before confirming: the handoff has no signed-in identity yet.",
    "handoff-invalid" => HandoffInvalid {} @ 401 : "The handoff can't be used here: it belongs to another tenant or device, or its key doesn't match. Start the device sign-in again from the right place.",
    "not-granted" => NotGranted {} @ 403 : "The signed-in identity isn't granted access to the tenant by its access rules. Ask an administrator to grant it access.",
    "shared-needs-manage" => SharedNeedsManage {} @ 403 : "Only people who manage devices can enroll a shared device. Ask an administrator with device management permission.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "The tenant this handoff is for no longer exists. Start the device sign-in again.",
});
endpoint_error!(DenyHandoffError [] {
    "origin-mismatch" => OriginMismatch {} @ 403 : "The request's `Origin` isn't this server's origin, so the handoff was refused. Deny it from the server's own origin.",
    "handoff-not-found" => HandoffNotFound {} @ 401 : "This handoff has ended or never existed. Start the device sign-in again.",
    "handoff-changed" => HandoffChanged {} @ 409 : "The handoff changed while it was being denied. Reload it and deny it again.",
    "handoff-finished" => HandoffFinished {} @ 409 : "The handoff was already decided. Start a new device sign-in if the device still needs one.",
    "handoff-binding" => HandoffBinding {} @ 401 : "The handoff must be denied from the browser that signed in to it. Sign in in this browser first.",
    "handoff-not-signed-in" => HandoffNotSignedIn {} @ 400 : "Sign in before denying: the handoff has no signed-in identity yet.",
    "handoff-invalid" => HandoffInvalid {} @ 401 : "The handoff can't be used here: it belongs to another tenant or device, or its key doesn't match. Start the device sign-in again from the right place.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "The tenant this handoff is for no longer exists. Start the device sign-in again.",
});
endpoint_error!(GetEnrollmentError [] {
    "enrollment-not-found" => EnrollmentNotFound {} @ 404 : "No tenant uses this enrollment URL. The URL may have been rotated; ask an administrator for the current one.",
    "tenant-not-found" => TenantNotFound {} @ 404 : "The tenant behind this enrollment URL no longer exists. Ask an administrator for the current URL.",
});
endpoint_error!(PostOAuthDeviceAuthorizationError [] {
    "tenant-not-found" => TenantNotFound {} @ 404 : "The tenant named in `tenant` doesn't exist on this server. Check the tenant ID, or omit it to sign in to the server only.",
});

/// The OAuth device-token endpoint's error body, which is not a problem: it is RFC 6749 and RFC 8628 JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "error")]
pub enum PostOAuthTokenError {
    /// The user hasn't confirmed the sign-in yet. Wait for the poll interval and poll again.
    #[serde(rename = "authorization_pending")]
    AuthorizationPending,
    /// The user refused the sign-in. Stop polling; the device code can't be used again.
    #[serde(rename = "access_denied")]
    AccessDenied,
    /// The device code expired or was already used. Start a new device sign-in.
    #[serde(rename = "expired_token")]
    ExpiredToken,
    /// The request is malformed, or its device code or DPoP proof doesn't match the sign-in. Start the device sign-in again.
    #[serde(rename = "invalid_grant")]
    InvalidGrant,
    /// The server failed while issuing the token. Retry later.
    #[serde(rename = "server_error")]
    ServerError,
    /// Client-side only: the server sent an error this version of mttx doesn't define. Upgrade mttx.
    #[serde(other)]
    Unrecognised,
}

impl EndpointError for PostOAuthTokenError {
    const ERRORS: &'static [ErrorInfo] = &[
        ErrorInfo {
            code: "authorization_pending",
            status: 400,
            description: "The user hasn't confirmed the sign-in yet. Wait for the poll interval and poll again.",
        },
        ErrorInfo {
            code: "access_denied",
            status: 400,
            description: "The user refused the sign-in. Stop polling; the device code can't be used again.",
        },
        ErrorInfo {
            code: "expired_token",
            status: 400,
            description: "The device code expired or was already used. Start a new device sign-in.",
        },
        ErrorInfo {
            code: "invalid_grant",
            status: 400,
            description: "The request is malformed, or its device code or DPoP proof doesn't match the sign-in. Start the device sign-in again.",
        },
        ErrorInfo {
            code: "server_error",
            status: 500,
            description: "The server failed while issuing the token. Retry later.",
        },
    ];
    const MEDIA_TYPE: &'static str = "application/json";

    fn code(&self) -> &'static str {
        match self {
            Self::AuthorizationPending => "authorization_pending",
            Self::AccessDenied => "access_denied",
            Self::ExpiredToken => "expired_token",
            Self::InvalidGrant => "invalid_grant",
            Self::ServerError => "server_error",
            Self::Unrecognised => "",
        }
    }

    fn detail(&self) -> &str {
        match self {
            Self::AuthorizationPending => "the sign-in is waiting for confirmation",
            Self::AccessDenied => "the sign-in was refused",
            Self::ExpiredToken => "the sign-in expired",
            Self::InvalidGrant => "the sign-in is no longer valid",
            Self::ServerError => "the server failed while signing in",
            Self::Unrecognised => {
                "the server returned an error this version of mttx doesn't recognise; upgrade mttx"
            }
        }
    }

    fn issues(&self) -> &[Issue] {
        &[]
    }

    fn http_error(_detail: String) -> Self {
        Self::ServerError
    }
}

endpoint_error!(StartAppleApnsRequestError [tenant] {
    "services-signing-unavailable" => ServicesSigningUnavailable {} @ 503 : "Mattrax Cloud Services can't sign the APNs request right now. Try again shortly.",
    "services-unavailable" => ServicesUnavailable {} @ 503 : "Mattrax Cloud Services couldn't be reached to sign the APNs request. Try again shortly.",
});
endpoint_error!(ImportAppleApnsCertificateError [tenant] {
    "invalid-apple-id" => InvalidAppleId {} @ 422 : "The Apple ID in the certificate doesn't match the APNs request. Import the certificate Apple issued for that request.",
    "invalid-certificate" => InvalidCertificate {} @ 422 : "The certificate isn't the APNs certificate for the pending request, or it is malformed or expired. Import the right certificate; the detail says which.",
    "invalid-private-key" => InvalidPrivateKey {} @ 422 : "The private key doesn't match the APNs request's key. Import the key that was generated with the request.",
    "no-apns-request" => NoApnsRequest {} @ 409 : "No APNs request is pending for the tenant. Run `mttx apple apns setup` to start one first.",
    "apns-topic-change" => ApnsTopicChange {} @ 409 : "The certificate is for a different APNs topic than the active certificate. Renew the existing certificate instead of importing a different topic.",
});
endpoint_error!(GetAppleApnsError [tenant] {});

error_operations! {
    "listTenants" => ListTenantsError,
    "createTenant" => CreateTenantError,
    "getTenant" => GetTenantError,
    "deleteTenant" => DeleteTenantError,
    "restoreTenant" => RestoreTenantError,
    "uploadBlob" => UploadBlobError,
    "downloadBlob" => DownloadBlobError,
    "createDeployment" => CreateDeploymentError,
    "refreshDeploymentUploads" => RefreshDeploymentUploadsError,
    "commitDeployment" => CommitDeploymentError,
    "createDeploymentDownloads" => CreateDeploymentDownloadsError,
    "listDeployments" => ListDeploymentsError,
    "getDomains" => GetDomainsError,
    "getDomainStatus" => GetDomainStatusError,
    "getDeployment" => GetDeploymentError,
    "getDeploymentConfig" => GetDeploymentConfigError,
    "approveDeployment" => ApproveDeploymentError,
    "listSecrets" => ListSecretsError,
    "createSecretVersion" => CreateSecretVersionError,
    "getSecret" => GetSecretError,
    "deleteSecret" => DeleteSecretError,
    "listDevices" => ListDevicesError,
    "getDevice" => GetDeviceError,
    "listDeviceActions" => ListDeviceActionsError,
    "createDeviceAction" => CreateDeviceActionError,
    "getDeviceAction" => GetDeviceActionError,
    "cancelDeviceAction" => CancelDeviceActionError,
    "deleteDevice" => DeleteDeviceError,
    "listAuditEvents" => ListAuditEventsError,
    "getAuditEvent" => GetAuditEventError,
    "streamAuditEvents" => StreamAuditEventsError,
    "getAuthProviders" => GetAuthProvidersError,
    "postSsoStart" => PostSsoStartError,
    "getSsoCallback" => GetSsoCallbackError,
    "postSsoAcs" => PostSsoAcsError,
    "getSsoMetadata" => GetSsoMetadataError,
    "getSession" => GetSessionError,
    "deleteSession" => DeleteSessionError,
    "getHandoff" => GetHandoffError,
    "confirmHandoff" => ConfirmHandoffError,
    "denyHandoff" => DenyHandoffError,
    "getEnrollment" => GetEnrollmentError,
    "oauthDeviceAuthorization" => PostOAuthDeviceAuthorizationError,
    "oauthToken" => PostOAuthTokenError,
    "startAppleApnsRequest" => StartAppleApnsRequestError,
    "importAppleApnsCertificate" => ImportAppleApnsCertificateError,
    "getAppleApns" => GetAppleApnsError,
}

/// The OpenAPI annotation transform that describes each endpoint's typed errors: one response per
/// status the endpoint can send, listing every code sent with that status and what it means. A
/// `400` that only reports an undecodable request gets the explanation of that body.
pub fn apply_openapi_errors(operation: &mut serde_json::Value) {
    let Some(id) = operation
        .get("operationId")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let spec = error_spec(&id);
    let Some(responses) = operation
        .get_mut("responses")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let mut by_status: BTreeMap<u16, Vec<ErrorInfo>> = BTreeMap::new();
    for info in spec.as_ref().map_or(&[][..], |spec| spec.errors) {
        by_status.entry(info.status).or_default().push(*info);
    }
    let decode_status = responses
        .get("400")
        .and_then(|response| response.get("description"))
        .and_then(serde_json::Value::as_str)
        == Some(DECODE_ERROR_DEFAULT);
    if decode_status {
        by_status.entry(400).or_default();
    }
    for (status, infos) in by_status {
        let key = status.to_string();
        let existing = responses
            .get(&key)
            .and_then(|response| response.get("description"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let body = match existing.as_deref() {
            Some(DECODE_ERROR_DEFAULT) => Some(DECODE_ERROR_DESCRIPTION.to_owned()),
            other => other.map(str::to_owned),
        };
        let description = status_description(body.as_deref(), &infos);
        let mut response = responses
            .remove(&key)
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(object) = response.as_object_mut() {
            object.insert("description".into(), serde_json::json!(description));
            if let Some(spec) = &spec
                && !infos.is_empty()
            {
                let content = object
                    .entry("content")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(content) = content.as_object_mut() {
                    content.insert(
                        spec.media_type.to_owned(),
                        serde_json::json!({
                            "schema": { "$ref": format!("#/components/schemas/{}", spec.schema) }
                        }),
                    );
                }
            }
        }
        responses.insert(key, response);
    }
}

/// A status response's description: any body text the response already had, then one line per
/// error code sent with that status.
fn status_description(body: Option<&str>, infos: &[ErrorInfo]) -> String {
    let lines = infos
        .iter()
        .map(|info| format!("- `{}` — {}", info.code, info.description))
        .collect::<Vec<_>>()
        .join("\n");
    match body {
        Some(body) if !lines.is_empty() => format!("{body}\n\n{lines}"),
        Some(body) => body.to_owned(),
        None => lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Problem;
    use ruse::StatusCode;

    #[test]
    fn a_session_expired_problem_decodes_with_where_to_sign_in_again() {
        let tenant = TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id");
        let provider = "entra".to_owned();
        let problem = Problem::new(StatusCode::UNAUTHORIZED, "session-expired", "expired")
            .with_sign_in(Some(tenant.clone()), Some(provider.clone()));
        let body = serde_json::to_vec(&problem).expect("problem");
        let decoded: GetTenantError = serde_json::from_slice(&body).expect("typed error");
        assert_eq!(
            decoded,
            GetTenantError::SessionExpired {
                detail: "expired".to_owned(),
                tenant: Some(tenant),
                provider: Some(provider),
            }
        );
        assert!(decoded.is_session_expired());
        assert!(decoded.issues().is_empty());
    }
}
