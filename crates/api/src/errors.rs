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
    ($name:ident { $( $code:literal => $variant:ident $({ $($field:ident : $ty:ty),* $(,)? })? ),* $(,)? }) => {
        endpoint_error!(@define $name
            [ $( $code => $variant { $($($field : $ty),*)? } ),* ]
            [
                "unauthorized" => Unauthorized {},
                "session-expired" => SessionExpired { tenant: Option<TenantId>, provider: Option<String> },
                "session-revoked" => SessionRevoked {},
                "session-required" => SessionRequired {},
                "origin-mismatch" => OriginMismatch {},
                "insufficient-permission" => InsufficientPermission {},
                "no-access" => NoAccess {},
                "not-allowed" => NotAllowed {},
                "tenant-creation-denied" => TenantCreationDenied {},
                "tenant-not-found" => TenantNotFound {},
                "invalid-config" => InvalidConfig { issues: Vec<Issue> },
                "invalid-request" => InvalidRequest {},
                "invalid-tenant" => InvalidTenant { issues: Vec<Issue> },
                "invalid-return-to" => InvalidReturnTo {},
                "invalid-version" => InvalidVersion {},
                "internal-error" => InternalError {},
                "http-error" => HttpError {}
            ]
        );
    };
    (@define $name:ident
        [ $( $code:literal => $variant:ident { $($field:ident : $ty:ty),* } ),* ]
        [ $( $common_code:literal => $common:ident { $($common_field:ident : $common_ty:ty),* } ),* ]
    ) => {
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
            $(
                #[serde(rename = $common_code)]
                $common {
                    #[serde(default)]
                    detail: String,
                    $( #[serde(default)] $common_field: $common_ty, )*
                },
            )*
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
                    $( Self::$common { detail, .. } => detail, )*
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
                    $(
                        Self::$variant { $($field,)* .. } => {
                            $( if let Some(issues) = FieldIssues::field_issues($field) { return issues; } )*
                            &[]
                        }
                    )*
                    $(
                        Self::$common { $($common_field,)* .. } => {
                            $( if let Some(issues) = FieldIssues::field_issues($common_field) { return issues; } )*
                            &[]
                        }
                    )*
                    Self::Unrecognised => &[],
                }
            }

            /// The shared error this is, when it is one of the codes every
            /// endpoint can return.
            pub fn common(&self) -> Option<CommonError> {
                match self {
                    $(
                        Self::$common { detail, $($common_field),* } => Some(CommonError::$common {
                            detail: detail.clone(),
                            $( $common_field: $common_field.clone(), )*
                        }),
                    )*
                    $( Self::$variant { .. } => None, )*
                    Self::Unrecognised => None,
                }
            }
        }
    };
}
endpoint_error!(CommonError {});

endpoint_error!(ListTenantsError {});
endpoint_error!(CreateTenantError {
    "tenant-id-taken" => TenantIdTaken,
    "services-unavailable" => ServicesUnavailable,
    "services-error" => ServicesError,
});
endpoint_error!(GetTenantError {});
endpoint_error!(DeleteTenantError {});
endpoint_error!(RestoreTenantError {
    "not-deleted" => NotDeleted,
    "tenant-expired" => TenantExpired,
});

endpoint_error!(CreateFileUploadsError {
    "invalid-file" => InvalidFile,
    "file-too-large" => FileTooLarge,
    "hash-mismatch" => HashMismatch,
});
endpoint_error!(CreateFileUploadPartsError {
    "invalid-upload-token" => InvalidUploadToken,
    "invalid-part" => InvalidPart,
});
endpoint_error!(CompleteFileUploadError {
    "invalid-file" => InvalidFile,
    "invalid-upload-token" => InvalidUploadToken,
    "invalid-part" => InvalidPart,
    "hash-mismatch" => HashMismatch,
});
endpoint_error!(AbortFileUploadError {
    "invalid-upload-token" => InvalidUploadToken,
});
endpoint_error!(CreateFileDownloadsError {
    "invalid-file" => InvalidFile,
});
endpoint_error!(UploadBlobError {});
endpoint_error!(DownloadBlobError {});

endpoint_error!(CreateDeploymentError {
    "invalid-secrets" => InvalidSecrets { issues: Vec<Issue> },
    "missing-apns" => MissingApns { issues: Vec<Issue> },
    "missing-files" => MissingFiles { issues: Vec<Issue> },
});
endpoint_error!(ListDeploymentsError {
    "invalid-cursor" => InvalidCursor,
});
endpoint_error!(GetDeploymentError {
    "deployment-not-found" => DeploymentNotFound,
});
endpoint_error!(GetDeploymentConfigError {
    "deployment-not-found" => DeploymentNotFound,
});
endpoint_error!(GetDeploymentConfigYamlError {
    "deployment-not-found" => DeploymentNotFound,
});
endpoint_error!(ApproveDeploymentError {
    "unacknowledged-warnings" => UnacknowledgedWarnings { issues: Vec<Issue> },
    "approver-locked-out" => ApproverLockedOut,
    "domain-unverified" => DomainUnverified,
    "domain-taken" => DomainTaken,
    "deployment-not-found" => DeploymentNotFound,
    "already-active" => AlreadyActive,
    "active-changed" => ActiveChanged,
});

endpoint_error!(ListSecretsError {});
endpoint_error!(PutSecretError {
    "invalid-secret" => InvalidSecret,
    "secret-not-found" => SecretNotFound,
    "secret-version-required" => SecretVersionRequired,
});
endpoint_error!(DeleteSecretError {
    "secret-not-found" => SecretNotFound,
});

endpoint_error!(ListDevicesError {});
endpoint_error!(GetDeviceError {
    "device-not-found" => DeviceNotFound,
});
endpoint_error!(CreateDeviceActionError {
    "device-not-found" => DeviceNotFound,
    "action-pending" => ActionPending,
    "action-unsupported" => ActionUnsupported,
});
endpoint_error!(GetDeviceActionError {
    "action-not-found" => ActionNotFound,
});
endpoint_error!(CancelDeviceActionError {
    "action-not-found" => ActionNotFound,
    "action-already-delivered" => ActionAlreadyDelivered,
    "action-not-cancellable" => ActionNotCancellable,
});
endpoint_error!(DeleteDeviceError {
    "device-not-found" => DeviceNotFound,
    "device-still-managed" => DeviceStillManaged,
});
endpoint_error!(RotateEnrollmentTokenError {});

endpoint_error!(GetAuthProvidersError {
    "invalid-provider" => InvalidProvider,
});
endpoint_error!(PostSsoStartError {
    "invalid-provider" => InvalidProvider,
    "invalid-state" => InvalidState,
    "provider-not-found" => ProviderNotFound,
    "provider-not-offered" => ProviderNotOffered,
    "idp-unavailable" => IdpUnavailable,
});
endpoint_error!(GetSsoCallbackError {
    "invalid-state" => InvalidState,
    "invalid-response" => InvalidResponse,
    "idp-rejected" => IdpRejected,
    "login-denied" => LoginDenied,
});
endpoint_error!(PostSsoAcsError {
    "invalid-state" => InvalidState,
    "invalid-response" => InvalidResponse,
    "saml-rejected" => SamlRejected,
    "login-denied" => LoginDenied,
});
endpoint_error!(GetSsoMetadataError {});
endpoint_error!(GetSessionError {});
endpoint_error!(DeleteSessionError {});
endpoint_error!(GetApprovalError {
    "approval-not-found" => ApprovalNotFound,
});
endpoint_error!(PostApprovalError {
    "approval-not-found" => ApprovalNotFound,
    "approval-finished" => ApprovalFinished,
    "approval-changed" => ApprovalChanged,
    "approval-binding" => ApprovalBinding,
    "approval-not-signed-in" => ApprovalNotSignedIn,
});
endpoint_error!(GetEnrollmentError {
    "not-found" => NotFound,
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
    "services-off" => ServicesOff,
    "services-link-active" => ServicesLinkActive,
});
endpoint_error!(UnlinkTenantServicesError {
    "cloud-tenant-always-linked" => CloudTenantAlwaysLinked,
    "services-not-linked" => ServicesNotLinked,
    "services-unavailable" => ServicesUnavailable,
});
endpoint_error!(StartAppleApnsRequestError {
    "invalid-apple-id" => InvalidAppleId,
    "services-off" => ServicesOff,
    "services-signing-unavailable" => ServicesSigningUnavailable,
    "services-unavailable" => ServicesUnavailable,
});
endpoint_error!(ImportAppleApnsError {
    "invalid-apple-id" => InvalidAppleId,
    "invalid-certificate" => InvalidCertificate,
    "invalid-private-key" => InvalidPrivateKey,
    "no-apns-request" => NoApnsRequest,
    "apns-topic-change" => ApnsTopicChange,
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
        "createTenant" => (
            "CreateTenantError",
            &["400", "401", "403", "409", "422", "500"][..],
        ),
        "getTenant" => ("GetTenantError", &["401", "403", "404", "500"][..]),
        "deleteTenant" => ("DeleteTenantError", &["401", "403", "404", "500"][..]),
        "restoreTenant" => (
            "RestoreTenantError",
            &["401", "403", "404", "409", "410", "500"][..],
        ),
        "createFileUploads" => (
            "CreateFileUploadsError",
            &["400", "401", "403", "422", "500"][..],
        ),
        "createFileUploadParts" => (
            "CreateFileUploadPartsError",
            &["400", "401", "403", "422", "500"][..],
        ),
        "completeFileUpload" => (
            "CompleteFileUploadError",
            &["400", "401", "403", "422", "500"][..],
        ),
        "abortFileUpload" => ("AbortFileUploadError", &["400", "401", "403", "500"][..]),
        "createFileDownloads" => (
            "CreateFileDownloadsError",
            &["400", "401", "403", "500"][..],
        ),
        "uploadBlob" => ("UploadBlobError", &["400", "403", "500"][..]),
        "downloadBlob" => ("DownloadBlobError", &["403", "404", "500"][..]),
        "createDeployment" => (
            "CreateDeploymentError",
            &["400", "401", "403", "422", "500"][..],
        ),
        "listDeployments" => ("ListDeploymentsError", &["400", "401", "403", "500"][..]),
        "getDeployment" => ("GetDeploymentError", &["401", "403", "404", "500"][..]),
        "getDeploymentConfig" => (
            "GetDeploymentConfigError",
            &["401", "403", "404", "500"][..],
        ),
        "getDeploymentConfigYaml" => (
            "GetDeploymentConfigYamlError",
            &["401", "403", "404", "500"][..],
        ),
        "approveDeployment" => (
            "ApproveDeploymentError",
            &["401", "403", "404", "409", "422", "500"][..],
        ),
        "listSecrets" => ("ListSecretsError", &["401", "403", "500"][..]),
        "putSecret" => ("PutSecretError", &["400", "401", "403", "422", "500"][..]),
        "deleteSecret" => ("DeleteSecretError", &["401", "403", "404", "500"][..]),
        "listDevices" => ("ListDevicesError", &["400", "401", "403", "500"][..]),
        "getDevice" => ("GetDeviceError", &["401", "403", "404", "500"][..]),
        "createDeviceAction" => (
            "CreateDeviceActionError",
            &["400", "401", "403", "404", "409", "422", "500"][..],
        ),
        "getDeviceAction" => ("GetDeviceActionError", &["401", "403", "404", "500"][..]),
        "cancelDeviceAction" => (
            "CancelDeviceActionError",
            &["401", "403", "404", "409", "500"][..],
        ),
        "deleteDevice" => (
            "DeleteDeviceError",
            &["401", "403", "404", "409", "500"][..],
        ),
        "rotateEnrollmentToken" => (
            "RotateEnrollmentTokenError",
            &["401", "403", "404", "500"][..],
        ),
        "getAuthProviders" => ("GetAuthProvidersError", &["400", "404", "500"][..]),
        "postSsoStart" => (
            "PostSsoStartError",
            &["400", "403", "404", "502", "500"][..],
        ),
        "getSsoCallback" => (
            "GetSsoCallbackError",
            &["400", "401", "403", "502", "500"][..],
        ),
        "postSsoAcs" => ("PostSsoAcsError", &["400", "401", "403", "500"][..]),
        "getSsoMetadata" => ("GetSsoMetadataError", &["500"][..]),
        "getSession" => ("GetSessionError", &["401", "500"][..]),
        "deleteSession" => ("DeleteSessionError", &["401", "500"][..]),
        "getApproval" => ("GetApprovalError", &["401", "403", "404", "500"][..]),
        "postApproval" => (
            "PostApprovalError",
            &["400", "401", "403", "404", "409", "500"][..],
        ),
        "getEnrollment" => ("GetEnrollmentError", &["404", "500"][..]),
        "oauthDeviceAuthorization" => (
            "PostOAuthDeviceAuthorizationError",
            &["400", "404", "500"][..],
        ),
        "oauthToken" => ("PostOAuthTokenError", &["400", "500"][..]),
        "startTenantServicesLink" => (
            "StartTenantServicesLinkError",
            &["401", "403", "404", "409", "422", "503", "500"][..],
        ),
        "unlinkTenantServices" => (
            "UnlinkTenantServicesError",
            &["401", "403", "404", "409", "503", "500"][..],
        ),
        "startAppleApnsRequest" => (
            "StartAppleApnsRequestError",
            &["400", "401", "403", "409", "422", "503", "500"][..],
        ),
        "importAppleApns" => (
            "ImportAppleApnsError",
            &["400", "401", "403", "409", "422", "500"][..],
        ),
        "getAppleApns" => ("GetAppleApnsError", &["401", "403", "404", "500"][..]),
        "getHealth" => ("CommonError", &["503"][..]),
        _ => return None,
    };
    Some((schema, statuses, "A typed error response."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Problem;
    use ruse::StatusCode;

    #[test]
    fn a_session_expired_problem_decodes_with_where_to_sign_in_again() {
        let tenant = TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id");
        let provider = format!("{tenant}/entra");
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
