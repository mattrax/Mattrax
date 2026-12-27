# Domain Connect templates

These templates let a DNS provider add a tenant's DNS records for it, after the
administrator confirms at the provider. [Domain Connect](https://domainconnect.org)
is an open standard for this. The templates are published under the provider ID
`mattrax.app`.

## Templates

| File | Service ID | Applied at | Records |
| --- | --- | --- | --- |
| `mattrax.app.tenant.json` | `tenant` | The tenant's domain | `_mattrax` TXT `mattrax-tenant=<tenant ID>`, an `enterpriseenrollment` CNAME to the domain target, and an `androidenrollment` CNAME to the tenant's management host |
| `mattrax.app.management-host.json` | `management-host` | A management host, with `host=<label>` | A CNAME at the host to the domain target |

Use the `tenant` template to verify a domain and set up Windows discovery. Use
`management-host` only for a management host that isn't
`enterpriseenrollment.<domain>`.

## Variables

- `tenant`: the tenant ID, such as `tnt_01JQ3V4...`.
- `target`: the value of `MATTRAX_DOMAIN_TARGET`, a fully qualified hostname. DNS
  records need an absolute target.
- `management`: the tenant's management host, where the Android app fetches
  discovery after resolving `androidenrollment.<domain>`.
- `host`: the label of the management host, such as `mdm`. Domain Connect passes
  it as a parameter, not as a template variable.

## How the server uses them

Mattrax stores nothing for Domain Connect. When an administrator asks for the
apply link, the server:

1. Looks up the TXT record `_domainconnect.<domain>` to find the DNS provider's
   Domain Connect API host.
2. Fetches `https://<API host>/v2/<domain>/settings` for the provider's sync URL
   and API URL.
3. Checks that the provider has the template, by fetching its service entry from
   the API URL.
4. Builds the apply URL from the sync URL and the variables. The administrator
   opens it in a browser and confirms at the provider.

If any step fails, the server shows the records to add by hand instead.

## Why the templates are unsigned

A provider can require a signed apply URL. A signed template sets
`syncPubKeyDomain`, and the provider checks the signature against a public key
in DNS. Mattrax doesn't sign apply URLs yet, for two reasons:

- A self-hosted server can't hold the signing key. Every operator would hold the
  key that signs for `mattrax.app`.
- The standard requires RSA-SHA256 signatures. Mattrax's server key is ML-DSA-65,
  so it can't sign them.

So the templates set `warnPhishing: true`. A provider warns the administrator
before it applies an unsigned change.

Signing apply URLs through Mattrax Cloud Services is a follow-up. Once it's in
place, the templates can add `syncPubKeyDomain` and drop `warnPhishing`.

## Publishing

1. Open a pull request to [Domain-Connect/Templates](https://github.com/Domain-Connect/Templates),
   adding each file at the repository root. The file names are
   `providerId.serviceId.json`.
2. Lint each file with `dc-template-linter`. Install it with
   `go install github.com/Domain-Connect/dc-template-linter@latest`, then run
   `dc-template-linter -tolerate warn <file>`. It must exit 0. Also validate the
   file against the repository's `template.schema`.
3. Test the template in an online template editor, at the apex and with a
   `host`, and put the editor link in the pull request.
4. Get the templates enabled at each DNS provider you want to support. Domain
   Connect has no central sign-up, so each provider onboards templates itself.
   Cloudflare is listed on domainconnect.org, with its contact there.

The repository's guidelines ask for `syncPubKeyDomain` on every template and
don't allow it together with `warnPhishing`. Expect review comments on these
templates until signing is in place. Increase `version` whenever a template
changes.