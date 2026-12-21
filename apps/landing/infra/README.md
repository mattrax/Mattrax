# Vendor signing infrastructure

The Apple MDM vendor private key is a KMS key in AWS. Only the `mattrax`
Worker can sign with it: Cloudflare's federated credential binding (`AWS` in
`../cloudflare.config.ts`) exchanges the Worker's OIDC token for a short STS
session and signs each KMS request outside the Worker. Nothing here is a
long-lived secret.

`template.yaml` defines:

- the Cloudflare OIDC provider (`https://oidc.cloudflare.com/accounts/<account>/federated`);
- the `mattrax-services-vendor` IAM role, trusting only `worker:<WorkerId>` from that issuer, allowed to sign with and read the key, send email through SES as `hello@mattrax.app` and `services@mattrax.app`, and read CloudTrail events for the key;
- the multi-Region `RSA_2048` `SIGN_VERIFY` KMS key and its alias `alias/mattrax-services-vendor`. CloudFormation never deletes it. Its key policy denies `kms:Sign` to everyone but the role, and denies deletion, replication, primary region changes and grants to everyone but the break-glass role;
- the `mattrax-services-vendor-breakglass` role, trusted by the account root (so account administrators can assume it) and allowed to manage only this key, for emergencies;
- no CloudTrail trail or S3 bucket. The Worker's daily cron polls CloudTrail's built-in 90-day event history with `LookupEvents` for any `kms:Sign` by a caller other than the Worker's role and any `PutKeyPolicy`, `ReplicateKey`, `CreateGrant`, `ScheduleKeyDeletion` or `DisableKey` on the key, records suspicious events in the D1 audit log, and emails `hello@mattrax.app` through SES.

`.github/workflows/infra.yml` runs `aws cloudformation deploy` on
`main` whenever this directory changes, assuming the existing GitHub Actions
OIDC role named by the `AWS_ROLE_ARN` repository variable
(`mattrax-gh-actions` in the Mattrax account). It creates the stack in
`us-east-1` with no long-lived AWS keys. Whoever can merge to `main` controls
who can sign with the vendor key, so this directory has a CODEOWNERS entry and
`main` requires review.

## One-time setup

Do these in the AWS account that should hold the key, in `us-east-1`.

1. **Point the workflow at the GitHub Actions role.** The account already
   has the GitHub OIDC provider (`token.actions.githubusercontent.com`) and
   the `mattrax-gh-actions` role that trusts `repo:mattrax/*`. Set the
   repository variable `AWS_ROLE_ARN` to its ARN
   (`arn:aws:iam::101829795063:role/mattrax-gh-actions`) with
   `gh variable set AWS_ROLE_ARN --body <role ARN>` or in *Settings → Secrets
   and variables → Actions → Variables*.
2. **Run the `Infra` workflow.** It deploys `template.yaml` as the
   `mattrax-services-vendor` stack in `us-east-1`. The Worker ID it passes
   was found with `pnpm --filter @mattrax/landing exec cf workers get
   mattrax`; changing the Worker's name does not change it, but deleting and
   recreating the Worker does, and the workflow's `WorkerId` must be updated.
3. **Verify the sender in SES** in `us-east-1`: create a domain identity for
   `mattrax.app` and add its DKIM DNS records, then request production access
   for SES if the account is in the sandbox. The Worker role's policy allows
   `ses:SendEmail` from `hello@mattrax.app` and `services@mattrax.app` on
   the `mattrax.app` identity.
4. **Point the Worker at the stack.** Copy the stack outputs into
   `../cloudflare.config.ts`: `WorkerRoleArn` into the `AWS` binding's
   `roleArn`, and `VendorKeyArn` into `VENDOR_KEY_ARN`. Push to `main`.

The Worker's daily cron then builds the first CSR from the KMS key and emails
`OPERATOR_EMAIL` an upload link. Upload the CSR in the Apple Developer portal
(*Certificates → MDM CSR*), then upload the certificate Apple returns on that
page. Until then `GET /services/api/v1/health` returns 503.

## Replacing the key

Renewal keeps the same key. Create a new one only if the old one may have been
misused, for example if CloudTrail shows `kms:Sign` calls nobody can account
for: add a second key to the template, point `VENDOR_KEY_ARN` at it, clear the
Worker's pending CSR so the cron builds one for the new key, and request a new
vendor certificate. Then disable the old key with the break-glass role:

```sh
aws sts assume-role \
  --role-arn arn:aws:iam::<account>:role/mattrax-services-vendor-breakglass \
  --role-session-name breakglass
```