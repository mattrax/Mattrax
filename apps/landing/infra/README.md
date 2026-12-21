# Vendor signing infrastructure

The Apple MDM vendor private key is a KMS key in AWS. Only the `mattrax`
Worker can sign with it: Cloudflare's federated credential binding (`AWS` in
`../cloudflare.config.ts`) exchanges the Worker's OIDC token for a short STS
session and signs each KMS request outside the Worker. Nothing here is a
long-lived secret.

`template.yaml` defines:

- the Cloudflare OIDC provider (`https://oidc.cloudflare.com/accounts/<account>/federated`);
- the `mattrax-services-vendor` IAM role, trusting only `worker:<WorkerId>` from that issuer, allowed only `kms:Sign` and `kms:GetPublicKey` on the key;
- the multi-Region `RSA_2048` `SIGN_VERIFY` KMS key and its alias `alias/mattrax-services-vendor`. CloudFormation never deletes it. Its key policy denies `kms:Sign` to everyone but the role, and denies deletion, replication, primary region changes and grants to everyone but the break-glass role;
- a multi-region CloudTrail trail to S3 and the `/mattrax/services/cloudtrail` log group;
- alarms on `kms:Sign` by anyone but the Worker's role and on `PutKeyPolicy`, `ReplicateKey`, `CreateGrant`, `ScheduleKeyDeletion` or `DisableKey` for the key, emailing `hello@mattrax.app` through SNS.

`deployment.yaml` is the CloudFormation Git sync deployment file. Git sync
watches `main` and updates the stack in `us-east-1` whenever either file
changes, so there is no CI job and no Terraform state. Whoever can merge to
`main` controls who can sign with the vendor key, so this directory has a
CODEOWNERS entry and `main` requires review.

## One-time setup

Do these in the AWS account that should hold the key, in `us-east-1`.

1. **Deploy the Worker once** so Cloudflare assigns its permanent ID. Find it
   with `pnpm --filter @mattrax/landing exec cf workers get mattrax`, or:

   ```sh
   curl "https://api.cloudflare.com/client/v4/accounts/$ACCOUNT_ID/workers/workers/mattrax" \
     --header "Authorization: Bearer $CLOUDFLARE_API_TOKEN" | jq -r '.result.id'
   ```

   Deleting and recreating the Worker changes the ID; renaming it does not.
2. **Fill in `deployment.yaml`**: `WorkerId`, and `BreakGlassRoleArn` (an
   existing IAM role reserved for emergencies, such as one only the account
   owner can assume). Merge that change to `main`.
3. **Connect GitHub.** In the AWS console, open *Developer Tools → Settings →
   Connections*, create a GitHub connection (CodeConnections) and install the
   AWS Connector app on the `mattrax/Mattrax` repository only.
4. **Create the Git sync.** In *CloudFormation → Create stack → Sync from
   Git*, name the stack `mattrax-services-vendor`, choose the connection,
   repository `mattrax/Mattrax`, branch `main` and deployment file path
   `apps/landing/infra/deployment.yaml`. Let CloudFormation create its sync
   role, and give the stack's execution role only the permissions the
   template needs (IAM, KMS, S3, CloudTrail, Logs, CloudWatch, SNS).
5. **Confirm the SNS subscription** from the email AWS sends to
   `hello@mattrax.app`. Alarms are not delivered until it is confirmed.
6. **Point the Worker at the stack.** Copy the stack outputs into
   `../cloudflare.config.ts`: `WorkerRoleArn` into the `AWS` binding's
   `roleArn`, and `VendorKeyArn` into `VENDOR_KEY_ARN`. Deploy the Worker.

The Worker's daily cron then builds the first CSR from the KMS key and emails
`OPERATOR_EMAIL` an upload link. Upload the CSR in the Apple Developer portal
(*Certificates → MDM CSR*), then upload the certificate Apple returns on that
page. Until then `GET /services/api/v1/health` returns 503.

## Replacing the key

Renewal keeps the same key. Create a new one only if the old one may have been
misused, for example if CloudTrail shows `kms:Sign` calls nobody can account
for: add a second key to the template, point `VENDOR_KEY_ARN` at it, clear the
Worker's pending CSR so the cron builds one for the new key, and request a new
vendor certificate. Then disable the old key with the break-glass role.