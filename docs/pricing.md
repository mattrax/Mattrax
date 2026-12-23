---
# Search title; the page heading below is what readers see.
title: "Mattrax pricing: self-hosted, Cloud Services and Cloud"
titleSuffix: "Mattrax Docs"
description: "Mattrax is free to self-host. Mattrax Cloud Services costs $10 per month for each self-hosted tenant link, billed per organisation. Mattrax Cloud is free for 5 devices per tenant, then $3 per device per month. Support is available."
---

# Pricing

Mattrax is open source, and every way of running it manages the same devices
with the same features. You pay for the parts we run for you, and for support
if you want it.

| Plan | Price |
| --- | --- |
| [Self-hosted](#self-hosted) | Free |
| [Self-hosted with Mattrax Cloud Services](#mattrax-cloud-services) | $10 per self-hosted tenant link per month, billed per organisation. First 30 days free. |
| [Mattrax Cloud](#mattrax-cloud) | First 5 active devices per tenant free, then $3 per device per month |
| [Support contract](#support-contract) | Optional, contact us |

Prices are in US dollars and exclude tax.

## Self-hosted

Free. The server is licensed under the AGPL-3.0, and there are no device
limits, licence keys or paid feature tiers. You run the infrastructure, sign in
with your own identity provider, and supply your own Apple MDM vendor
certificate. See
[Self-hosting](./self-hosting.md#without-mattrax-cloud-services).

## Mattrax Cloud Services

**$10 per month for each self-hosted tenant link**, billed to your organisation.
There's no charge per device.

Mattrax Cloud Services vendor-signs your Apple push certificate requests, and
provides Mattrax SSO for sign-in and organisations for access. A self-hosted
server then needs no Apple vendor certificate of its own. See
[Self-hosting](./self-hosting.md#set-up-with-mattrax-cloud-services).

- **Billed per organisation.** An organisation has one subscription, and it
  covers all of its self-hosted links. The bill goes up by $10 for each active
  link and down when one is revoked.
- **The first 30 days are free.** Each organisation gets one free trial. Stripe
  asks for a payment method when the organisation first links a tenant, and you
  aren't charged until the free period ends. Cancel before then and you pay
  nothing.
- **Moving servers is free.** A tenant moved with its database keeps its link and
  subscription. Otherwise, revoke the old link on mattrax.app and link the new
  server.
- **Cancel any time** by revoking the tenant's link on mattrax.app. The server
  keeps managing devices. Only Apple signing and billing stop.

## Mattrax Cloud

**The first 5 active devices in each tenant are free. Each device after that
is $3 per month.** The free allowance is per tenant, so an organisation with two
tenants gets 10 free devices. There's no per-tenant charge, and Mattrax Cloud
Services is included.

We run the server, database, storage, push certificate signing and the
dashboard.

- **Active device:** a device that checked in with Mattrax at least once in the
  last 30 days, over Apple MDM, declarative device management, or Windows or
  Android sync. A device that unenrolls partway through a period still counts for
  that period.
- **Billed monthly in arrears** per organisation, on the active devices above the
  free five in each of its tenants. A tenant with 12 active devices pays
  7 × $3 = $21 for that month.
- **No card for the free tier.** Billing is added on mattrax.app when an
  organisation goes over its free devices.

## Support contract

**Optional. Contact us for pricing.**

Every plan works without a support contract, and community help is available on
[GitHub](https://github.com/mattrax/Mattrax). A contract adds a direct line to
the people who build Mattrax, for self-hosted and Cloud tenants alike. It can
cover:

- agreed response times for incidents;
- help with deployment, upgrades and migrating from another MDM;
- reviews of your configuration and rollout plans;
- invoicing and terms that fit your procurement process.

Pricing depends on fleet size and the response times you need. Email
[hello@mattrax.app](mailto:hello@mattrax.app) to talk it through.