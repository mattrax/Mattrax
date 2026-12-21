/** Deployment-wide constants that are not secrets and do not vary by environment. */

/** Our Apple Developer Team ID. The vendor certificate's subject must carry it. */
export const APPLE_TEAM_ID = "WHM4XRS262";

/** Mattrax Services' sender address, with the display name "Mattrax". */
export const EMAIL_FROM = "hello@mattrax.app";

/** Who receives vendor renewal reminders, vendor key alerts and quota alerts. */
export const OPERATOR_EMAIL = "hello@mattrax.app";

/** AWS region of the vendor KMS key's home, the CloudTrail trail and SES. */
export const AWS_REGION = "us-east-1";

/** IAM role the Worker assumes for KMS, SES and CloudTrail. Fixed in the infra stack. */
export const VENDOR_ROLE_NAME = "mattrax-services-vendor";
