//! Typed error responses for each endpoint.
//!
//! A server error is an RFC 9457 `application/problem+json` body. Each endpoint
//! has its own enum so the CLI matches the codes that endpoint can return, and
//! every enum includes the shared `CommonError` cases and an `Unrecognised`
//! variant for a newer server. All errors decode by their `code` field.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::Issue;

macro_rules! endpoint_error {
    ($name:ident { $( $(#[$meta:meta])* $code:literal => $variant:ident { $($(#[$fmeta:meta])* $field:ident : $ty:ty),* $(,)? } ),* $(,)? }) => {
        /// A typed error response.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
        #[serde(tag = "code")]
        pub enum $name {
            $( $(#[$meta])* #[serde(rename = $code)] $variant { $( $(#[$fmeta])* $field: $ty ),* }, )*
            #[serde(rename = "unauthorized")]
            Unauthorized {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "session-expired")]
            SessionExpired {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "session-revoked")]
            SessionRevoked {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "session-required")]
            SessionRequired {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "origin-mismatch")]
            OriginMismatch {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "insufficient-permission")]
            InsufficientPermission {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "no-access")]
            NoAccess {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "not-allowed")]
            NotAllowed {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "tenant-creation-denied")]
            TenantCreationDenied {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "tenant-not-found")]
            TenantNotFound {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "invalid-config")]
            InvalidConfig {
                #[serde(default)]
                detail: String,
                #[serde(default)]
                issues: Vec<Issue>,
            },
            #[serde(rename = "invalid-request")]
            InvalidRequest {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "invalid-tenant")]
            InvalidTenant {
                #[serde(default)]
                detail: String,
                #[serde(default)]
                issues: Vec<Issue>,
            },
            #[serde(rename = "invalid-return-to")]
            InvalidReturnTo {
                #[serde(default)]
                detail: String,
            },
            #[serde(rename = "invalid-version")]
            InvalidVersion {
                #[serde(default)]
                detail: String,
            },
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
            /// The human-readable detail from the problem, when there is one.
            pub fn detail(&self) -> &str {
                match self {
                    $( Self::$variant { detail, .. } => detail, )*
                    Self::Unauthorized { detail }
                    | Self::SessionExpired { detail }
                    | Self::SessionRevoked { detail }
                    | Self::SessionRequired { detail }
                    | Self::OriginMismatch { detail }
                    | Self::InsufficientPermission { detail }
                    | Self::NoAccess { detail }
                    | Self::NotAllowed { detail }
                    | Self::TenantCreationDenied { detail }
                    | Self::TenantNotFound { detail }
                    | Self::InvalidConfig { detail, .. }
                    | Self::InvalidRequest { detail }
                    | Self::InvalidTenant { detail, .. }
                    | Self::InvalidReturnTo { detail }
                    | Self::InvalidVersion { detail }
                    | Self::InternalError { detail }
                    | Self::HttpError { detail } => detail,
                    Self::Unrecognised => "the server returned an error this version of mttx doesn't recognise; upgrade mttx",
                }
            }

            /// Whether the server needs the caller to sign in again.
            pub fn is_session_expired(&self) -> bool {
                matches!(self, Self::SessionExpired { .. })
            }

            /// The issue list on a validation or warning error, when present.
            pub fn issues(&self) -> &[Issue] {
                match self {
                    Self::InvalidConfig { issues, .. } | Self::InvalidTenant { issues, .. } => issues,
                    _ => &[],
                }
            }

            /// The shared error this is, when it is one of the codes every
            /// endpoint can return.
            pub fn common(&self) -> Option<CommonError> {
                match self {
                    Self::Unauthorized { detail } => Some(CommonError::Unauthorized { detail: detail.clone() }),
                    Self::SessionExpired { detail } => Some(CommonError::SessionExpired { detail: detail.clone() }),
                    Self::SessionRevoked { detail } => Some(CommonError::SessionRevoked { detail: detail.clone() }),
                    Self::SessionRequired { detail } => Some(CommonError::SessionRequired { detail: detail.clone() }),
                    Self::OriginMismatch { detail } => Some(CommonError::OriginMismatch { detail: detail.clone() }),
                    Self::InsufficientPermission { detail } => Some(CommonError::InsufficientPermission { detail: detail.clone() }),
                    Self::NoAccess { detail } => Some(CommonError::NoAccess { detail: detail.clone() }),
                    Self::NotAllowed { detail } => Some(CommonError::NotAllowed { detail: detail.clone() }),
                    Self::TenantCreationDenied { detail } => Some(CommonError::TenantCreationDenied { detail: detail.clone() }),
                    Self::TenantNotFound { detail } => Some(CommonError::TenantNotFound { detail: detail.clone() }),
                    Self::InvalidConfig { detail, issues } => Some(CommonError::InvalidConfig { detail: detail.clone(), issues: issues.clone() }),
                    Self::InvalidRequest { detail } => Some(CommonError::InvalidRequest { detail: detail.clone() }),
                    Self::InvalidTenant { detail, issues } => Some(CommonError::InvalidTenant { detail: detail.clone(), issues: issues.clone() }),
                    Self::InvalidReturnTo { detail } => Some(CommonError::InvalidReturnTo { detail: detail.clone() }),
                    Self::InvalidVersion { detail } => Some(CommonError::InvalidVersion { detail: detail.clone() }),
                    Self::InternalError { detail } => Some(CommonError::InternalError { detail: detail.clone() }),
                    Self::HttpError { detail } => Some(CommonError::HttpError { detail: detail.clone() }),
                    Self::Unrecognised => None,
                    $( Self::$variant { .. } => None, )*
                }
            }
        }
    };
}

endpoint_error!(CommonError {});

endpoint_error!(ListTenantsError {});
endpoint_error!(CreateTenantError {
    "tenant-id-taken" => TenantIdTaken { #[serde(default)] detail: String },
    "services-unavailable" => ServicesUnavailable { #[serde(default)] detail: String },
    "services-error" => ServicesError { #[serde(default)] detail: String },
});
endpoint_error!(GetTenantError {});
endpoint_error!(DeleteTenantError {});
endpoint_error!(RestoreTenantError {
    "not-deleted" => NotDeleted { #[serde(default)] detail: String },
    "tenant-expired" => TenantExpired { #[serde(default)] detail: String },
});

endpoint_error!(CreateFileUploadsError {
    "invalid-file" => InvalidFile { #[serde(default)] detail: String },
    "file-too-large" => FileTooLarge { #[serde(default)] detail: String },
    "hash-mismatch" => HashMismatch { #[serde(default)] detail: String },
});
endpoint_error!(CreateFileUploadPartsError {
    "invalid-upload-token" => InvalidUploadToken { #[serde(default)] detail: String },
    "invalid-part" => InvalidPart { #[serde(default)] detail: String },
});
endpoint_error!(CompleteFileUploadError {
    "invalid-file" => InvalidFile { #[serde(default)] detail: String },
    "invalid-upload-token" => InvalidUploadToken { #[serde(default)] detail: String },
    "invalid-part" => InvalidPart { #[serde(default)] detail: String },
    "hash-mismatch" => HashMismatch { #[serde(default)] detail: String },
});
endpoint_error!(AbortFileUploadError {
    "invalid-upload-token" => InvalidUploadToken { #[serde(default)] detail: String },
});
endpoint_error!(CreateFileDownloadsError {
    "invalid-file" => InvalidFile { #[serde(default)] detail: String },
});
endpoint_error!(UploadBlobError {});
endpoint_error!(DownloadBlobError {});

endpoint_error!(CreateDeploymentError {
    "invalid-secrets" => InvalidSecrets {
        #[serde(default)]
        detail: String,
        #[serde(default)]
        issues: Vec<Issue>,
    },
    "missing-apns" => MissingApns {
        #[serde(default)]
        detail: String,
        #[serde(default)]
        issues: Vec<Issue>,
    },
    "missing-files" => MissingFiles {
        #[serde(default)]
        detail: String,
        #[serde(default)]
        issues: Vec<Issue>,
    },
});
endpoint_error!(ListDeploymentsError {
    "invalid-cursor" => InvalidCursor { #[serde(default)] detail: String },
});
endpoint_error!(GetDeploymentError {
    "deployment-not-found" => DeploymentNotFound { #[serde(default)] detail: String },
});
endpoint_error!(GetDeploymentConfigError {
    "deployment-not-found" => DeploymentNotFound { #[serde(default)] detail: String },
});
endpoint_error!(GetDeploymentConfigYamlError {
    "deployment-not-found" => DeploymentNotFound { #[serde(default)] detail: String },
});
endpoint_error!(ApproveDeploymentError {
    "unacknowledged-warnings" => UnacknowledgedWarnings {
        #[serde(default)]
        detail: String,
        #[serde(default)]
        issues: Vec<Issue>,
    },
    "approver-locked-out" => ApproverLockedOut { #[serde(default)] detail: String },
    "domain-unverified" => DomainUnverified { #[serde(default)] detail: String },
    "domain-taken" => DomainTaken { #[serde(default)] detail: String },
    "deployment-not-found" => DeploymentNotFound { #[serde(default)] detail: String },
    "already-active" => AlreadyActive { #[serde(default)] detail: String },
    "active-changed" => ActiveChanged { #[serde(default)] detail: String },
});

endpoint_error!(ListSecretsError {});
endpoint_error!(PutSecretError {
    "invalid-secret" => InvalidSecret { #[serde(default)] detail: String },
    "secret-not-found" => SecretNotFound { #[serde(default)] detail: String },
    "secret-version-required" => SecretVersionRequired { #[serde(default)] detail: String },
});
endpoint_error!(DeleteSecretError {
    "secret-not-found" => SecretNotFound { #[serde(default)] detail: String },
});

endpoint_error!(ListDevicesError {});
endpoint_error!(GetDeviceError {
    "device-not-found" => DeviceNotFound { #[serde(default)] detail: String },
});
endpoint_error!(CreateDeviceActionError {
    "device-not-found" => DeviceNotFound { #[serde(default)] detail: String },
    "action-pending" => ActionPending { #[serde(default)] detail: String },
    "action-unsupported" => ActionUnsupported { #[serde(default)] detail: String },
});
endpoint_error!(GetDeviceActionError {
    "action-not-found" => ActionNotFound { #[serde(default)] detail: String },
});
endpoint_error!(CancelDeviceActionError {
    "action-not-found" => ActionNotFound { #[serde(default)] detail: String },
    "action-already-delivered" => ActionAlreadyDelivered { #[serde(default)] detail: String },
    "action-not-cancellable" => ActionNotCancellable { #[serde(default)] detail: String },
});
endpoint_error!(DeleteDeviceError {
    "device-not-found" => DeviceNotFound { #[serde(default)] detail: String },
    "device-still-managed" => DeviceStillManaged { #[serde(default)] detail: String },
});
endpoint_error!(RotateEnrollmentTokenError {});

endpoint_error!(GetAuthProvidersError {
    "invalid-provider" => InvalidProvider { #[serde(default)] detail: String },
});
endpoint_error!(PostSsoStartError {
    "invalid-provider" => InvalidProvider { #[serde(default)] detail: String },
    "invalid-state" => InvalidState { #[serde(default)] detail: String },
    "provider-not-found" => ProviderNotFound { #[serde(default)] detail: String },
    "provider-not-offered" => ProviderNotOffered { #[serde(default)] detail: String },
    "idp-unavailable" => IdpUnavailable { #[serde(default)] detail: String },
});
endpoint_error!(GetSsoCallbackError {
    "invalid-state" => InvalidState { #[serde(default)] detail: String },
    "invalid-response" => InvalidResponse { #[serde(default)] detail: String },
    "idp-rejected" => IdpRejected { #[serde(default)] detail: String },
    "login-denied" => LoginDenied { #[serde(default)] detail: String },
});
endpoint_error!(PostSsoAcsError {
    "invalid-state" => InvalidState { #[serde(default)] detail: String },
    "invalid-response" => InvalidResponse { #[serde(default)] detail: String },
    "saml-rejected" => SamlRejected { #[serde(default)] detail: String },
    "login-denied" => LoginDenied { #[serde(default)] detail: String },
});
endpoint_error!(GetSsoMetadataError {});
endpoint_error!(GetSessionError {});
endpoint_error!(DeleteSessionError {});
endpoint_error!(GetApprovalError {
    "approval-not-found" => ApprovalNotFound { #[serde(default)] detail: String },
});
endpoint_error!(PostApprovalError {
    "approval-not-found" => ApprovalNotFound { #[serde(default)] detail: String },
    "approval-finished" => ApprovalFinished { #[serde(default)] detail: String },
    "approval-changed" => ApprovalChanged { #[serde(default)] detail: String },
    "approval-binding" => ApprovalBinding { #[serde(default)] detail: String },
    "approval-not-signed-in" => ApprovalNotSignedIn { #[serde(default)] detail: String },
});
endpoint_error!(GetEnrollmentError {
    "not-found" => NotFound { #[serde(default)] detail: String },
});
endpoint_error!(PostOAuthDeviceAuthorizationError {});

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

endpoint_error!(StartTenantServicesLinkError {
    "services-off" => ServicesOff { #[serde(default)] detail: String },
    "services-link-active" => ServicesLinkActive { #[serde(default)] detail: String },
});
endpoint_error!(UnlinkTenantServicesError {
    "cloud-tenant-always-linked" => CloudTenantAlwaysLinked { #[serde(default)] detail: String },
    "services-not-linked" => ServicesNotLinked { #[serde(default)] detail: String },
    "services-unavailable" => ServicesUnavailable { #[serde(default)] detail: String },
});
endpoint_error!(StartAppleApnsRequestError {
    "invalid-apple-id" => InvalidAppleId { #[serde(default)] detail: String },
    "services-off" => ServicesOff { #[serde(default)] detail: String },
    "services-signing-unavailable" => ServicesSigningUnavailable { #[serde(default)] detail: String },
    "services-unavailable" => ServicesUnavailable { #[serde(default)] detail: String },
});
endpoint_error!(ImportAppleApnsError {
    "invalid-apple-id" => InvalidAppleId { #[serde(default)] detail: String },
    "invalid-certificate" => InvalidCertificate { #[serde(default)] detail: String },
    "invalid-private-key" => InvalidPrivateKey { #[serde(default)] detail: String },
    "no-apns-request" => NoApnsRequest { #[serde(default)] detail: String },
    "apns-topic-change" => ApnsTopicChange { #[serde(default)] detail: String },
});
endpoint_error!(GetAppleApnsError {});


/// Every typed error schema, so the OpenAPI document lists them.
pub const ERROR_SCHEMAS: &[ruse::Schema] = &[
    ruse::Schema::of::<CommonError>(),
    ruse::Schema::of::<ListTenantsError>(),
    ruse::Schema::of::<CreateTenantError>(),
    ruse::Schema::of::<GetTenantError>(),
    ruse::Schema::of::<DeleteTenantError>(),
    ruse::Schema::of::<RestoreTenantError>(),
    ruse::Schema::of::<CreateFileUploadsError>(),
    ruse::Schema::of::<CreateFileUploadPartsError>(),
    ruse::Schema::of::<CompleteFileUploadError>(),
    ruse::Schema::of::<AbortFileUploadError>(),
    ruse::Schema::of::<CreateFileDownloadsError>(),
    ruse::Schema::of::<UploadBlobError>(),
    ruse::Schema::of::<DownloadBlobError>(),
    ruse::Schema::of::<CreateDeploymentError>(),
    ruse::Schema::of::<ListDeploymentsError>(),
    ruse::Schema::of::<GetDeploymentError>(),
    ruse::Schema::of::<GetDeploymentConfigError>(),
    ruse::Schema::of::<GetDeploymentConfigYamlError>(),
    ruse::Schema::of::<ApproveDeploymentError>(),
    ruse::Schema::of::<ListSecretsError>(),
    ruse::Schema::of::<PutSecretError>(),
    ruse::Schema::of::<DeleteSecretError>(),
    ruse::Schema::of::<ListDevicesError>(),
    ruse::Schema::of::<GetDeviceError>(),
    ruse::Schema::of::<CreateDeviceActionError>(),
    ruse::Schema::of::<GetDeviceActionError>(),
    ruse::Schema::of::<CancelDeviceActionError>(),
    ruse::Schema::of::<DeleteDeviceError>(),
    ruse::Schema::of::<RotateEnrollmentTokenError>(),
    ruse::Schema::of::<GetAuthProvidersError>(),
    ruse::Schema::of::<PostSsoStartError>(),
    ruse::Schema::of::<GetSsoCallbackError>(),
    ruse::Schema::of::<PostSsoAcsError>(),
    ruse::Schema::of::<GetSsoMetadataError>(),
    ruse::Schema::of::<GetSessionError>(),
    ruse::Schema::of::<DeleteSessionError>(),
    ruse::Schema::of::<GetApprovalError>(),
    ruse::Schema::of::<PostApprovalError>(),
    ruse::Schema::of::<GetEnrollmentError>(),
    ruse::Schema::of::<PostOAuthDeviceAuthorizationError>(),
    ruse::Schema::of::<PostOAuthTokenError>(),
    ruse::Schema::of::<StartTenantServicesLinkError>(),
    ruse::Schema::of::<UnlinkTenantServicesError>(),
    ruse::Schema::of::<StartAppleApnsRequestError>(),
    ruse::Schema::of::<ImportAppleApnsError>(),
    ruse::Schema::of::<GetAppleApnsError>(),
];

/// The OpenAPI annotation transform that lists each endpoint's typed errors.
pub fn apply_openapi_errors(operation: &mut serde_json::Value) {
    let Some(id) = operation
        .get("operationId")
        .and_then(serde_json::Value::as_str)
    else {
        return;
    };
    let Some((schema, statuses, description)) = error_spec(id) else {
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
            "description": description,
            "content": {
                "application/problem+json": {
                    "schema": { "$ref": format!("#/components/schemas/{schema}") }
                }
            }
        });
        responses.entry((*status).to_owned()).or_insert(value);
    }
}

fn error_spec(operation: &str) -> Option<(&'static str, &'static [&'static str], &'static str)> {
    let name = operation.rsplit('.').next().unwrap_or(operation);
    let (schema, statuses) = match name {
        "listTenants" => ("ListTenantsError", &["401", "403", "500"][..]),
        "createTenant" => ("CreateTenantError", &["400", "401", "403", "409", "422", "500"][..]),
        "getTenant" => ("GetTenantError", &["401", "403", "404", "500"][..]),
        "deleteTenant" => ("DeleteTenantError", &["401", "403", "404", "500"][..]),
        "restoreTenant" => ("RestoreTenantError", &["401", "403", "404", "409", "410", "500"][..]),
        "createFileUploads" => ("CreateFileUploadsError", &["400", "401", "403", "422", "500"][..]),
        "createFileUploadParts" => ("CreateFileUploadPartsError", &["400", "401", "403", "422", "500"][..]),
        "completeFileUpload" => ("CompleteFileUploadError", &["400", "401", "403", "422", "500"][..]),
        "abortFileUpload" => ("AbortFileUploadError", &["400", "401", "403", "500"][..]),
        "createFileDownloads" => ("CreateFileDownloadsError", &["400", "401", "403", "500"][..]),
        "uploadBlob" => ("UploadBlobError", &["400", "403", "500"][..]),
        "downloadBlob" => ("DownloadBlobError", &["403", "404", "500"][..]),
        "createDeployment" => ("CreateDeploymentError", &["400", "401", "403", "422", "500"][..]),
        "listDeployments" => ("ListDeploymentsError", &["400", "401", "403", "500"][..]),
        "getDeployment" => ("GetDeploymentError", &["401", "403", "404", "500"][..]),
        "getDeploymentConfig" => ("GetDeploymentConfigError", &["401", "403", "404", "500"][..]),
        "getDeploymentConfigYaml" => ("GetDeploymentConfigYamlError", &["401", "403", "404", "500"][..]),
        "approveDeployment" => ("ApproveDeploymentError", &["401", "403", "404", "409", "422", "500"][..]),
        "listSecrets" => ("ListSecretsError", &["401", "403", "500"][..]),
        "putSecret" => ("PutSecretError", &["400", "401", "403", "422", "500"][..]),
        "deleteSecret" => ("DeleteSecretError", &["401", "403", "404", "500"][..]),
        "listDevices" => ("ListDevicesError", &["400", "401", "403", "500"][..]),
        "getDevice" => ("GetDeviceError", &["401", "403", "404", "500"][..]),
        "createDeviceAction" => ("CreateDeviceActionError", &["400", "401", "403", "404", "409", "422", "500"][..]),
        "getDeviceAction" => ("GetDeviceActionError", &["401", "403", "404", "500"][..]),
        "cancelDeviceAction" => ("CancelDeviceActionError", &["401", "403", "404", "409", "500"][..]),
        "deleteDevice" => ("DeleteDeviceError", &["401", "403", "404", "409", "500"][..]),
        "rotateEnrollmentToken" => ("RotateEnrollmentTokenError", &["401", "403", "404", "500"][..]),
        "getAuthProviders" => ("GetAuthProvidersError", &["400", "404", "500"][..]),
        "postSsoStart" => ("PostSsoStartError", &["400", "403", "404", "502", "500"][..]),
        "getSsoCallback" => ("GetSsoCallbackError", &["400", "401", "403", "502", "500"][..]),
        "postSsoAcs" => ("PostSsoAcsError", &["400", "401", "403", "500"][..]),
        "getSsoMetadata" => ("GetSsoMetadataError", &["500"][..]),
        "getSession" => ("GetSessionError", &["401", "500"][..]),
        "deleteSession" => ("DeleteSessionError", &["401", "500"][..]),
        "getApproval" => ("GetApprovalError", &["401", "403", "404", "500"][..]),
        "postApproval" => ("PostApprovalError", &["400", "401", "403", "404", "409", "500"][..]),
        "getEnrollment" => ("GetEnrollmentError", &["404", "500"][..]),
        "oauthDeviceAuthorization" => ("PostOAuthDeviceAuthorizationError", &["400", "404", "500"][..]),
        "oauthToken" => ("PostOAuthTokenError", &["400", "500"][..]),
        "startTenantServicesLink" => ("StartTenantServicesLinkError", &["401", "403", "404", "409", "422", "503", "500"][..]),
        "unlinkTenantServices" => ("UnlinkTenantServicesError", &["401", "403", "404", "409", "503", "500"][..]),
        "startAppleApnsRequest" => ("StartAppleApnsRequestError", &["400", "401", "403", "409", "422", "503", "500"][..]),
        "importAppleApns" => ("ImportAppleApnsError", &["400", "401", "403", "409", "422", "500"][..]),
        "getAppleApns" => ("GetAppleApnsError", &["401", "403", "404", "500"][..]),
        "getHealth" => ("CommonError", &["503"][..]),
        _ => return None,
    };
    Some((schema, statuses, "A typed error response."))
}
