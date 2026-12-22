---
# Search title; the page heading below is what readers see.
title: "Mattrax pricing: self-hosted, Services and Cloud"
titleSuffix: "Mattrax Docs"
description: "Mattrax is free to self-host. Services costs $10 per tenant per month. Cloud is free for 5 devices, then $3 per device per month. Support is available."
---

# Pricing

Mattrax is open source, and every way of running it manages the same devices
with the same features. You pay for the parts we run for you, and for support
if you want it.

| Plan | Price |
| --- | --- |
| [Self-hosted](#self-hosted) | Free |
| [Self-hosted with Mattrax Services](#mattrax-services) | $10 per tenant per month, first 30 days free |
| [Mattrax Cloud](#mattrax-cloud) | First 5 active devices free, then $3 per device per month |
| [Support contract](#support-contract) | Optional, contact us |

Prices are in US dollars and exclude tax.

## Self-hosted

Free. The server is licensed under the AGPL-3.0, and there are no device
limits, licence keys or paid feature tiers. You run the infrastructure, and you
supply your own Apple MDM vendor certificate and SMTP relay. See
[Self-hosting](./self-hosting.md#set-up-without-mattrax-services).

## Mattrax Services

**$10 per tenant per month**, with no charge per device.

Mattrax Services vendor-signs your Apple push certificate requests and sends
your tenant's sign-in codes and alerts, so a self-hosted server needs no Apple
vendor certificate or SMTP setup. See
[Self-hosting](./self-hosting.md#set-up-with-mattrax-services).

- **The first 30 days are free.** Stripe asks for a payment method when you
  link a tenant, and you aren't charged until the free period ends. Cancel
  before then and you pay nothing.
- **Billed per tenant.** One Services account can link many tenants. Each has
  its own subscription, and all of them bill to the account's card.
- **Moving servers is free.** A tenant moved with its database keeps its link and
  subscription. Otherwise, revoke the old link on mattrax.app and link the new server.
- **Cancel any time** by revoking the tenant's link on mattrax.app. The server keeps
  managing devices. Only APNs signing and billing stop.

## Mattrax Cloud

**The first 5 active devices in each tenant are free. Each device after that
is $3 per month.** There's no per-tenant charge, and Mattrax Services is
included.

We run the server, database, storage, push certificate signing and email.

- **Active device:** a device that checked in with Mattrax at least once
  during the billing period, over Apple MDM, declarative device management, or
  Windows or Android sync. A device that unenrolls partway through a period
  still counts for that period.
- **Billed monthly in arrears** on the number of active devices, with the first
  5 free. A tenant with 12 active devices pays 7 × $3 = $21 for that month.
- **No card for the free tier.** Add billing from the console when you go over
  5 devices. If billing stops, the tenant goes back to the free tier.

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