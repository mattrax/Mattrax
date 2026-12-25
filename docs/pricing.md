---
# Search title; the page heading below is what readers see.
title: "Mattrax pricing: self-hosted, Cloud Services and Cloud"
titleSuffix: "Mattrax Docs"
description: "Mattrax is free to self-host, and Mattrax Cloud Services is free for self-hosted servers for now. Mattrax Cloud is free for 5 devices per tenant, then $3 per device per month. Support is available."
---

# Pricing

Mattrax is open source, and every way of running it manages the same devices
with the same features. You pay for the parts we run for you, and for support
if you want it.

| Plan | Price |
| --- | --- |
| [Self-hosted](#self-hosted) | Free |
| [Self-hosted with Mattrax Cloud Services](#mattrax-cloud-services) | Free for now. Self-hosted tenants aren't billed yet. |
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

**Free for now.** Self-hosted tenants aren't billed yet, and have no device
limit.

Mattrax Cloud Services vendor-signs your Apple push certificate requests, and
provides Mattrax SSO for sign-in. A self-hosted server then needs no Apple
vendor certificate of its own. See
[Self-hosting](./self-hosting.md#set-up-with-mattrax-cloud-services).

## Mattrax Cloud

**The first 5 active devices in each tenant are free. Each device after that
is $3 per month.** The free allowance is per tenant, so two tenants get 10 free
devices. There's no per-tenant charge, and Mattrax Cloud Services is included.

We run the server, database, storage, push certificate signing and the
dashboard.

- **Active device:** a device that checked in with Mattrax at least once in the
  last 30 days, over Apple MDM, declarative device management, or Windows or
  Android sync. A device that unenrolls partway through a period still counts for
  that period.
- **Billed per tenant.** Each tenant has its own subscription, billed monthly in
  arrears on its active devices above the free five. A tenant with 12 active
  devices pays 7 × $3 = $21 for that month. Stripe Checkout collects the billing
  email and address, and keeps them with the tenant, so billing doesn't move
  when people come and go.
- **No card for the free tier.** A tenant without a subscription can have up to
  5 active devices, and new enrollments are refused beyond that. Anyone with
  `billing:manage` on the tenant adds billing on its page on mattrax.app.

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