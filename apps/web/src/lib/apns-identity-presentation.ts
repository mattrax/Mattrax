import type { ApnsIdentityState } from "@mattrax/enterprise-domain/client";

export type ApnsIdentityTone = "success" | "warning" | "danger" | "neutral";

export type ApnsIdentityPresentation = {
  readonly label: string;
  readonly tone: ApnsIdentityTone;
  readonly description: string;
};

/**
 * One presentation for each vendor-signing state the API can return.
 *
 * The state machine lives on the services deployment; the dashboard must not
 * reinterpret it, or a new gate would silently render as "ready".
 */
export const apnsIdentityPresentation = (state: ApnsIdentityState): ApnsIdentityPresentation => {
  switch (state) {
    case "approved":
      return {
        label: "Approved",
        tone: "success",
        description:
          "Vendor signing is approved. Download the CSR and upload it to Apple's Push Certificates Portal.",
      };
    case "pending_approval":
      return {
        label: "Awaiting approval",
        tone: "warning",
        description:
          "Your subscription is active. Mattrax must approve this deployment before a vendor-signed CSR can be issued.",
      };
    case "not_subscribed":
      return {
        label: "Subscription required",
        tone: "warning",
        description:
          "An active Mattrax subscription is required for vendor-signed APNs identity. You can still upload a certificate you signed yourself.",
      };
    case "revoked":
      return {
        label: "Revoked",
        tone: "danger",
        description:
          "Vendor signing approval was revoked. Contact Mattrax support to restore it. The existing certificate upload path still works.",
      };
    case "expired":
      return {
        label: "Expired",
        tone: "danger",
        description:
          "The vendor signing certificate has expired. Contact Mattrax support. You can still upload a renewed certificate.",
      };
    case "error":
      return {
        label: "Unavailable",
        tone: "danger",
        description:
          "The APNs identity service could not be reached. Retry, or upload a certificate you signed yourself.",
      };
    case "not_configured":
    default:
      return {
        label: "Manual CSR",
        tone: "neutral",
        description:
          "This deployment does not use vendor APNs identity signing. Download a CSR and upload the signed certificate.",
      };
  }
};
