//! Typed error responses for each endpoint.
//!
//! A server error is an RFC 9457 `application/problem+json` body. Each endpoint
//! has its own enum so the CLI matches the codes that endpoint can return, and
//! every enum includes the shared `CommonError` cases and an `Unrecognised`
//! variant for a newer server. All errors decode by their `code` field.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::Issue;
use mttx_domain::TenantId;

/// A typed error response, decoded by its `code`. Every endpoint's error enum implements it.
pub trait EndpointError: Sized {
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

macro_rules! endpoint_error {
    (@classes $name:ident [] [$($entries:tt)*]) => {
        endpoint_error!(@define $name [$($entries)*]);
    };
    (@classes $name:ident [session $($rest:ident)*] [$($entries:tt)*]) => {
        endpoint_error!(@classes $name [$($rest)*] [
            $($entries)*
            "unauthorized" => Unauthorized {} @ 401,
            "session-expired" => SessionExpired { tenant: Option<TenantId>, provider: Option<String> } @ 401,
            "session-revoked" => SessionRevoked {} @ 401,
            "origin-mismatch" => OriginMismatch {} @ 403,
            "session-refreshing" => SessionRefreshing {} @ 503,
            "idp-unavailable" => IdpUnavailable {} @ 503,
        ]);
    };
    (@classes $name:ident [tenant $($rest:ident)*] [$($entries:tt)*]) => {
        endpoint_error!(@classes $name [session $($rest)*] [
            $($entries)*
            "invalid-tenant" => InvalidTenant {} @ 400,
            "tenant-not-found" => TenantNotFound {} @ 404,
            "no-access" => NoAccess {} @ 403,
            "not-allowed" => NotAllowed {} @ 403,
            "insufficient-permission" => InsufficientPermission {} @ 403,
        ]);
    };
    ($name:ident [$($class:ident)*] { $($entry:tt)* }) => {
        endpoint_error!(@classes $name [$($class)*] [$($entry)*]);
    };
    (@define $name:ident [$( $code:literal => $variant:ident { $($field:ident : $ty:ty),* $(,)? } @ $status:literal, )*]) => {
        /// A typed error response.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
        #[serde(tag = "code")]
        pub enum $name {
            $(
                #[serde(rename = $code)]
                $variant {
                    #[serde(default)]
                    detail: String,
                    $( #[serde(default)] $field: $ty, )*
                },
            )*
            #[serde(rename = "internal-error")]
            InternalError {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "http-error")]
            HttpError {
                #[serde(default)]
                detail: String,
            },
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
            /// The statuses this endpoint's errors are sent with, including the
            /// `500` for an unexpected failure.
            pub const STATUSES: &'static [u16] = &[$($status,)* 500];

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

        /// The error schema an operation's responses reference, and the statuses it sends them with.
        fn error_spec(operation: &str) -> Option<(&'static str, &'static [u16])> {
            let name = operation.rsplit('.').next().unwrap_or(operation);
            match name {
                $( $operation => Some((stringify!($error), $error::STATUSES)), )*
                _ => None,
            }
        }
    };
}

endpoint_error!(CommonError [] {});

endpoint_error!(ListTenantsError [session] {});
endpoint_error!(CreateTenantError [] {
    "tenant-creation-off" => TenantCreationOff {} @ 403,
    "invalid-tenant" => InvalidTenant { issues: Vec<Issue> } @ 422,
    "invalid-grant" => InvalidGrant {} @ 401,
    "creator-not-allowed" => CreatorNotAllowed {} @ 403,
    "config-required" => ConfigRequired {} @ 422,
    "invalid-config" => InvalidConfig { issues: Vec<Issue> } @ 422,
    "tenant-id-taken" => TenantIdTaken {} @ 409,
    "tenant-not-found" => TenantNotFound {} @ 404,
    "services-unavailable" => ServicesUnavailable {} @ 503,
});
endpoint_error!(GetTenantError [tenant] {});
endpoint_error!(DeleteTenantError [tenant] {});
endpoint_error!(RestoreTenantError [tenant] {
    "not-deleted" => NotDeleted {} @ 409,
    "tenant-expired" => TenantExpired {} @ 410,
});

endpoint_error!(CreateFileUploadsError [tenant] {
    "file-too-large" => FileTooLarge {} @ 413,
    "invalid-request" => InvalidRequest {} @ 422,
});
endpoint_error!(CreateFileUploadPartsError [tenant] {
    "invalid-upload-token" => InvalidUploadToken {} @ 403,
    "invalid-request" => InvalidRequest {} @ 422,
    "invalid-part" => InvalidPart {} @ 422,
});
endpoint_error!(CompleteFileUploadError [tenant] {
    "invalid-upload-token" => InvalidUploadToken {} @ 403,
    "hash-mismatch" => HashMismatch {} @ 422,
});
endpoint_error!(AbortFileUploadError [tenant] {
    "invalid-upload-token" => InvalidUploadToken {} @ 403,
});
endpoint_error!(CreateFileDownloadsError [tenant] {
    "file-not-found" => FileNotFound {} @ 404,
});
endpoint_error!(UploadBlobError [] {
    "blob-route-disabled" => BlobRouteDisabled {} @ 404,
    "invalid-blob-token" => InvalidBlobToken {} @ 403,
    "hash-mismatch" => HashMismatch {} @ 422,
    "tenant-not-found" => TenantNotFound {} @ 404,
});
endpoint_error!(DownloadBlobError [] {
    "blob-route-disabled" => BlobRouteDisabled {} @ 404,
    "invalid-blob-token" => InvalidBlobToken {} @ 403,
    "file-not-found" => FileNotFound {} @ 404,
    "tenant-not-found" => TenantNotFound {} @ 404,
});

endpoint_error!(CreateDeploymentError [tenant] {
    "invalid-config" => InvalidConfig { issues: Vec<Issue> } @ 422,
    "invalid-secrets" => InvalidSecrets { issues: Vec<Issue> } @ 422,
    "missing-apns" => MissingApns { issues: Vec<Issue> } @ 422,
    "missing-files" => MissingFiles { issues: Vec<Issue> } @ 422,
});
endpoint_error!(GetDomainsError [tenant] {});
endpoint_error!(GetDomainStatusError [tenant] {
    "invalid-domain" => InvalidDomain { issues: Vec<Issue> } @ 400,
});
endpoint_error!(ListDeploymentsError [tenant] {});
endpoint_error!(GetDeploymentError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404,
});
endpoint_error!(GetDeploymentConfigError [tenant] {
    "deployment-not-found" => DeploymentNotFound {} @ 404,
});
endpoint_error!(ApproveDeploymentError [tenant] {
    "invalid-version" => InvalidVersion {} @ 400,
    "deployment-not-found" => DeploymentNotFound {} @ 404,
    "approver-locked-out" => ApproverLockedOut {} @ 409,
    "unacknowledged-warnings" => UnacknowledgedWarnings { issues: Vec<Issue> } @ 409,
    "domain-unverified" => DomainUnverified {} @ 409,
    "domain-taken" => DomainTaken {} @ 409,
    "already-active" => AlreadyActive {} @ 409,
    "active-changed" => ActiveChanged {} @ 409,
});

endpoint_error!(ListSecretsError [tenant] {});
endpoint_error!(CreateSecretVersionError [tenant] {
    "invalid-secret" => InvalidSecret {} @ 422,
});
endpoint_error!(GetSecretError [tenant] {
    "secret-not-found" => SecretNotFound {} @ 404,
});
endpoint_error!(DeleteSecretError [tenant] {
    "secret-not-found" => SecretNotFound {} @ 404,
});

endpoint_error!(ListDevicesError [tenant] {
    "invalid-cursor" => InvalidCursor {} @ 400,
});
endpoint_error!(GetDeviceError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404,
});
endpoint_error!(ListDeviceActionsError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404,
    "invalid-cursor" => InvalidCursor {} @ 400,
});
endpoint_error!(CreateDeviceActionError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404,
    "action-pending" => ActionPending {} @ 409,
    "action-unsupported" => ActionUnsupported {} @ 409,
});
endpoint_error!(GetDeviceActionError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404,
    "action-not-found" => ActionNotFound {} @ 404,
});
endpoint_error!(CancelDeviceActionError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404,
    "action-not-found" => ActionNotFound {} @ 404,
    "action-already-delivered" => ActionAlreadyDelivered {} @ 409,
    "action-not-cancellable" => ActionNotCancellable {} @ 409,
});
endpoint_error!(DeleteDeviceError [tenant] {
    "device-not-found" => DeviceNotFound {} @ 404,
    "device-still-managed" => DeviceStillManaged {} @ 409,
});

endpoint_error!(GetAuthProvidersError [] {
    "tenant-not-found" => TenantNotFound {} @ 404,
});
endpoint_error!(PostSsoStartError [] {
    "invalid-provider" => InvalidProvider {} @ 400,
    "invalid-return-to" => InvalidReturnTo {} @ 400,
    "tenant-required" => TenantRequired {} @ 400,
    "tenant-not-found" => TenantNotFound {} @ 404,
    "provider-not-found" => ProviderNotFound {} @ 404,
    "provider-not-offered" => ProviderNotOffered {} @ 403,
    "origin-mismatch" => OriginMismatch {} @ 403,
    "idp-unavailable" => IdpUnavailable {} @ 502,
    "services-unavailable" => ServicesUnavailable {} @ 503,
});
endpoint_error!(GetSsoCallbackError [] {
    "invalid-provider" => InvalidProvider {} @ 400,
    "invalid-state" => InvalidState {} @ 400,
    "invalid-response" => InvalidResponse {} @ 400,
    "idp-rejected" => IdpRejected {} @ 401,
    "idp-no-refresh-token" => IdpNoRefreshToken {} @ 401,
    "provider-removed" => ProviderRemoved {} @ 401,
    "sign-in-binding" => SignInBinding {} @ 401,
    "idp-unavailable" => IdpUnavailable {} @ 502,
    "services-unavailable" => ServicesUnavailable {} @ 503,
    "tenant-not-found" => TenantNotFound {} @ 404,
    "approval-not-found" => ApprovalNotFound {} @ 401,
    "approval-finished" => ApprovalFinished {} @ 409,
    "not-granted" => NotGranted {} @ 403,
});
endpoint_error!(PostSsoAcsError [] {
    "invalid-provider" => InvalidProvider {} @ 400,
    "invalid-state" => InvalidState {} @ 400,
    "invalid-response" => InvalidResponse {} @ 400,
    "saml-rejected" => SamlRejected {} @ 401,
    "provider-removed" => ProviderRemoved {} @ 401,
    "sign-in-binding" => SignInBinding {} @ 401,
    "tenant-not-found" => TenantNotFound {} @ 404,
    "approval-not-found" => ApprovalNotFound {} @ 401,
    "approval-finished" => ApprovalFinished {} @ 409,
    "not-granted" => NotGranted {} @ 403,
});
endpoint_error!(GetSsoMetadataError [] {});
endpoint_error!(GetSessionError [session] {
    "session-required" => SessionRequired {} @ 401,
});
endpoint_error!(DeleteSessionError [session] {});
endpoint_error!(GetApprovalError [] {
    "approval-not-found" => ApprovalNotFound {} @ 401,
    "tenant-not-found" => TenantNotFound {} @ 404,
});
endpoint_error!(PostApprovalError [] {
    "origin-mismatch" => OriginMismatch {} @ 403,
    "approval-not-found" => ApprovalNotFound {} @ 401,
    "approval-changed" => ApprovalChanged {} @ 409,
    "approval-finished" => ApprovalFinished {} @ 409,
    "approval-binding" => ApprovalBinding {} @ 401,
    "approval-not-signed-in" => ApprovalNotSignedIn {} @ 400,
    "approval-invalid" => ApprovalInvalid {} @ 401,
    "not-granted" => NotGranted {} @ 403,
    "shared-needs-manage" => SharedNeedsManage {} @ 403,
    "tenant-not-found" => TenantNotFound {} @ 404,
});
endpoint_error!(GetEnrollmentError [] {
    "enrollment-not-found" => EnrollmentNotFound {} @ 404,
    "tenant-not-found" => TenantNotFound {} @ 404,
});
endpoint_error!(PostOAuthDeviceAuthorizationError [] {
    "approval-changed" => ApprovalChanged {} @ 409,
    "approval-not-found" => ApprovalNotFound {} @ 401,
    "tenant-not-found" => TenantNotFound {} @ 404,
});

/// The OAuth device-token endpoint's error body, which is not a problem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "error")]
pub enum PostOAuthTokenError {
    #[serde(rename = "authorization_pending")]
    AuthorizationPending,
    #[serde(rename = "access_denied")]
    AccessDenied,
    #[serde(rename = "expired_token")]
    ExpiredToken,
    #[serde(rename = "invalid_grant")]
    InvalidGrant,
    #[serde(rename = "server_error")]
    ServerError,
    #[serde(other)]
    Unrecognised,
}

impl PostOAuthTokenError {
    pub const STATUSES: &'static [u16] = &[400, 500];
}

impl EndpointError for PostOAuthTokenError {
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
            Self::AuthorizationPending => "the sign-in is waiting for approval",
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
    "services-signing-unavailable" => ServicesSigningUnavailable {} @ 503,
    "services-unavailable" => ServicesUnavailable {} @ 503,
});
endpoint_error!(ImportAppleApnsCertificateError [tenant] {
    "invalid-apple-id" => InvalidAppleId {} @ 422,
    "invalid-certificate" => InvalidCertificate {} @ 422,
    "invalid-private-key" => InvalidPrivateKey {} @ 422,
    "no-apns-request" => NoApnsRequest {} @ 409,
    "apns-topic-change" => ApnsTopicChange {} @ 409,
});
endpoint_error!(GetAppleApnsError [tenant] {});

error_operations! {
    "listTenants" => ListTenantsError,
    "createTenant" => CreateTenantError,
    "getTenant" => GetTenantError,
    "deleteTenant" => DeleteTenantError,
    "restoreTenant" => RestoreTenantError,
    "createFileUploads" => CreateFileUploadsError,
    "createFileUploadParts" => CreateFileUploadPartsError,
    "completeFileUpload" => CompleteFileUploadError,
    "abortFileUpload" => AbortFileUploadError,
    "createFileDownloads" => CreateFileDownloadsError,
    "uploadBlob" => UploadBlobError,
    "downloadBlob" => DownloadBlobError,
    "createDeployment" => CreateDeploymentError,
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
    "getAuthProviders" => GetAuthProvidersError,
    "postSsoStart" => PostSsoStartError,
    "getSsoCallback" => GetSsoCallbackError,
    "postSsoAcs" => PostSsoAcsError,
    "getSsoMetadata" => GetSsoMetadataError,
    "getSession" => GetSessionError,
    "deleteSession" => DeleteSessionError,
    "getApproval" => GetApprovalError,
    "postApproval" => PostApprovalError,
    "getEnrollment" => GetEnrollmentError,
    "oauthDeviceAuthorization" => PostOAuthDeviceAuthorizationError,
    "oauthToken" => PostOAuthTokenError,
    "startAppleApnsRequest" => StartAppleApnsRequestError,
    "importAppleApnsCertificate" => ImportAppleApnsCertificateError,
    "getAppleApns" => GetAppleApnsError,
}

/// The OpenAPI annotation transform that lists each endpoint's typed errors.
pub fn apply_openapi_errors(operation: &mut serde_json::Value) {
    let Some(id) = operation
        .get("operationId")
        .and_then(serde_json::Value::as_str)
    else {
        return;
    };
    let Some((schema, statuses)) = error_spec(id) else {
        return;
    };
    let Some(responses) = operation
        .get_mut("responses")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    for status in statuses {
        let value = serde_json::json!({
            "description": "A typed error response.",
            "content": {
                "application/problem+json": {
                    "schema": { "$ref": format!("#/components/schemas/{schema}") }
                }
            }
        });
        responses.entry(status.to_string()).or_insert(value);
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
