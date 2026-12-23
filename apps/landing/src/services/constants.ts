/** Deployment-wide constants that are not secrets and do not vary by environment. */

/** Our Apple Developer Team ID. The vendor certificate's subject must carry it. */
export const APPLE_TEAM_ID = "68994Z5PT3";

/** Mattrax's own mail: Services sign-in, operator alerts and Mattrax Cloud tenants. */
export const MATTRAX_SENDER = { name: "Mattrax", address: "hello@mattrax.app" } as const;

/**
 * Mail that self-hosted servers send through Services. A separate address and
 * name keep it from being mistaken for Mattrax's own mail, or harming its reputation.
 */
export const SELF_HOSTED_SENDER = { name: "Self-hosted Mattrax", address: "services@mattrax.app" } as const;

/** Active devices each hosted tenant gets free before its organisation pays for the rest. */
export const FREE_DEVICES_PER_SERVER = 5;

/** Who receives vendor renewal reminders and vendor key alerts. */
export const OPERATOR_EMAIL = "hello@mattrax.app";

/** AWS region of the vendor KMS key's home, the CloudTrail trail and SES. */
export const AWS_REGION = "us-east-1";

/** IAM role the Worker assumes for KMS, SES and CloudTrail. Fixed in the infra stack. */
export const VENDOR_ROLE_NAME = "mattrax-services-vendor";
