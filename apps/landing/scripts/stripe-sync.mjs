#!/usr/bin/env node
/**
 * Ensures the Stripe billing setup the Worker uses exists, idempotently.
 *
 * Modes:
 *   price    - ensure the self-hosted product and $10/month price, the Cloud
 *              product, its active-device Billing Meter and graduated metered
 *              price; writes STRIPE_PRICE_SELF_HOSTED and
 *              STRIPE_PRICE_CLOUD_DEVICE to $GITHUB_ENV.
 *   webhook  - ensure the production webhook endpoint; when it is created its
 *              signing secret is written to $GITHUB_OUTPUT (masked).
 *
 * Needs STRIPE_SETUP_API_KEY, a restricted live key with Products, Prices,
 * Billing Meters and Webhook Endpoints write access. The Worker's own runtime
 * key is separate and also needs Billing Meter Events write access.
 */
import { appendFileSync } from "node:fs";

const API_BASE = process.env.STRIPE_API_BASE ?? "https://api.stripe.com";
const API_VERSION = "2026-12-16.endive";
const KEY = process.env.STRIPE_SETUP_API_KEY;
if (!KEY) {
  console.error("STRIPE_SETUP_API_KEY is required");
  process.exit(1);
}

const mode = process.argv[2];
if (mode !== "price" && mode !== "webhook") {
  console.error("usage: stripe-sync.mjs <price|webhook>");
  process.exit(2);
}

const CURRENCY = "usd";
const WEBHOOK_URL = process.env.STRIPE_WEBHOOK_URL ?? "https://mattrax.app/services/api/v1/stripe/webhook";
const WEBHOOK_EVENTS = [
  "checkout.session.completed",
  "customer.subscription.created",
  "customer.subscription.updated",
  "customer.subscription.deleted",
];

const SELF_HOSTED = {
  service: "self_hosted",
  productName: "Mattrax Self-Hosted",
  description: "Mattrax Services for one self-hosted tenant",
  lookupKey: "mattrax_self_hosted_monthly",
  unitAmount: 1000, // $10.00 a month
};
const CLOUD_DEVICES = {
  service: "cloud_device",
  productName: "Mattrax Cloud Devices",
  description: "Metered active devices for a Mattrax Cloud tenant",
  lookupKey: "mattrax_cloud_device_monthly",
  freeDevices: 5,
  unitAmount: 300, // $3.00 per active device a month
  meterEventName: "mattrax_cloud_active_devices",
};

function formEncode(prefix, value, out) {
  if (value === null || value === undefined) return;
  if (Array.isArray(value)) {
    value.forEach((item, index) => formEncode(`${prefix}[${index}]`, item, out));
  } else if (typeof value === "object") {
    for (const [key, child] of Object.entries(value)) {
      formEncode(prefix ? `${prefix}[${key}]` : key, child, out);
    }
  } else {
    out.append(prefix, String(value));
  }
}

async function stripe(method, path, params) {
  const query = method === "GET" && params ? `?${(() => { const out = new URLSearchParams(); formEncode("", params, out); return out.toString(); })()}` : "";
  const headers = {
    Authorization: `Bearer ${KEY}`,
    "Stripe-Version": API_VERSION,
  };
  let body;
  if (method === "POST" && params) {
    const out = new URLSearchParams();
    formEncode("", params, out);
    headers["content-type"] = "application/x-www-form-urlencoded";
    body = out.toString();
  }
  const response = await fetch(`${API_BASE}${path}${query}`, { method, headers, body });
  const text = await response.text();
  let json;
  try {
    json = JSON.parse(text);
  } catch {
    json = null;
  }
  if (!response.ok) {
    const message = json?.error?.message ?? text.slice(0, 300);
    throw new Error(`Stripe ${method} ${path} failed (${response.status}): ${message}`);
  }
  return json;
}

function emitEnv(name, value) {
  if (process.env.GITHUB_ENV) appendFileSync(process.env.GITHUB_ENV, `${name}=${value}\n`);
}

function emitOutput(name, value) {
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `${name}=${value}\n`);
}

async function ensureProduct(config) {
  const products = await stripe("GET", "/v1/products", { active: true, limit: 100 });
  let product = products.data.find((item) => item.metadata?.mattrax_service === config.service);
  if (!product) {
    product = await stripe("POST", "/v1/products", {
      name: config.productName,
      description: config.description,
      metadata: { mattrax_service: config.service },
    });
    console.log(`Created Stripe product ${product.id}`);
  }
  return product;
}

async function ensureSelfHostedPrice(product) {
  const prices = await stripe("GET", "/v1/prices", { lookup_keys: [SELF_HOSTED.lookupKey], active: true, limit: 10 });
  let price = prices.data.find(
    (item) =>
      item.product === product.id &&
      item.currency === CURRENCY &&
      item.unit_amount === SELF_HOSTED.unitAmount &&
      item.recurring?.interval === "month" &&
      item.recurring?.interval_count === 1,
  );

  if (!price && prices.data.length > 0) {
    await retirePrices(product, prices.data);
  }

  if (!price) {
    price = await stripe("POST", "/v1/prices", {
      product: product.id,
      currency: CURRENCY,
      unit_amount: SELF_HOSTED.unitAmount,
      recurring: { interval: "month", interval_count: 1 },
      lookup_key: SELF_HOSTED.lookupKey,
      metadata: { mattrax_service: SELF_HOSTED.service },
    });
    await stripe("POST", `/v1/products/${product.id}`, { default_price: price.id });
    console.log(`Created Stripe price ${price.id}`);
  }
  return price;
}

async function retirePrices(product, prices) {
  const defaultPrice = typeof product.default_price === "string" ? product.default_price : product.default_price?.id;
  if (prices.some((price) => price.id === defaultPrice)) {
    // Stripe refuses to archive a product's default price until it is cleared.
    await stripe("POST", `/v1/products/${product.id}`, { default_price: "" });
  }
  for (const old of prices) {
    await stripe("POST", `/v1/prices/${old.id}`, { active: false, lookup_key: "" });
    console.log(`Retired stale Stripe price ${old.id}`);
  }
}

async function ensureMeter() {
  let startingAfter;
  let meter = null;
  for (;;) {
    const params = { status: "active", limit: 100 };
    if (startingAfter) params.starting_after = startingAfter;
    const page = await stripe("GET", "/v1/billing/meters", params);
    meter = page.data?.find((item) => item.event_name === CLOUD_DEVICES.meterEventName) ?? null;
    if (meter || !page.has_more || !page.data?.length) break;
    const last = page.data.at(-1);
    if (!last) break;
    startingAfter = last.id;
  }
  if (!meter) {
    meter = await stripe("POST", "/v1/billing/meters", {
      display_name: "Mattrax Cloud active devices",
      event_name: CLOUD_DEVICES.meterEventName,
      default_aggregation: { formula: "last" },
      customer_mapping: { type: "by_id", event_payload_key: "stripe_customer_id" },
      value_settings: { event_payload_key: "value" },
    });
    console.log(`Created Stripe billing meter ${meter.id}`);
  }
  return meter;
}

function matchesCloudPrice(price, productId, meterId) {
  const tiers = price.tiers ?? [];
  const first = tiers.at(0);
  const second = tiers.at(1);
  const infinite = second?.up_to === null || second?.up_to === "inf";
  return (
    price.product === productId &&
    price.currency === CURRENCY &&
    price.billing_scheme === "tiered" &&
    price.tiers_mode === "graduated" &&
    price.recurring?.interval === "month" &&
    price.recurring?.interval_count === 1 &&
    price.recurring?.usage_type === "metered" &&
    price.recurring?.meter === meterId &&
    tiers.length === 2 &&
    first?.up_to === CLOUD_DEVICES.freeDevices &&
    first?.unit_amount === 0 &&
    infinite &&
    second?.unit_amount === CLOUD_DEVICES.unitAmount
  );
}

async function ensureCloudPrice(product, meter) {
  const prices = await stripe("GET", "/v1/prices", { lookup_keys: [CLOUD_DEVICES.lookupKey], active: true, limit: 10 });
  let price;
  for (const item of prices.data) {
    // List responses omit the tier table; retrieve it explicitly to compare.
    const detailed = await stripe("GET", `/v1/prices/${item.id}`, { expand: ["tiers"] });
    if (matchesCloudPrice(detailed, product.id, meter.id)) {
      price = detailed;
      break;
    }
  }

  if (!price && prices.data.length > 0) {
    await retirePrices(product, prices.data);
  }

  if (!price) {
    price = await stripe("POST", "/v1/prices", {
      product: product.id,
      currency: CURRENCY,
      billing_scheme: "tiered",
      tiers_mode: "graduated",
      tiers: [
        { up_to: CLOUD_DEVICES.freeDevices, unit_amount: 0 },
        { up_to: "inf", unit_amount: CLOUD_DEVICES.unitAmount },
      ],
      recurring: { interval: "month", interval_count: 1, usage_type: "metered", meter: meter.id },
      lookup_key: CLOUD_DEVICES.lookupKey,
      metadata: { mattrax_service: CLOUD_DEVICES.service },
    });
    await stripe("POST", `/v1/products/${product.id}`, { default_price: price.id });
    console.log(`Created Stripe price ${price.id}`);
  }
  return price;
}

async function ensureWebhook() {
  const endpoints = await stripe("GET", "/v1/webhook_endpoints", { limit: 100 });
  let endpoint = endpoints.data.find((item) => item.url === WEBHOOK_URL);
  if (!endpoint) {
    endpoint = await stripe("POST", "/v1/webhook_endpoints", {
      url: WEBHOOK_URL,
      enabled_events: WEBHOOK_EVENTS,
      description: "Mattrax Services production webhook",
      api_version: API_VERSION,
    });
    console.log(`Created Stripe webhook endpoint ${endpoint.id}`);
    if (!endpoint.secret) throw new Error("Stripe did not return the new webhook's signing secret");
    // Mask the value in GitHub Actions logs before it reaches any output.
    console.log(`::add-mask::${endpoint.secret}`);
    emitOutput("webhook_created", "true");
    emitOutput("webhook_secret", endpoint.secret);
    return;
  }

  const missing = WEBHOOK_EVENTS.filter((event) => !endpoint.enabled_events.includes(event));
  if (missing.length > 0) {
    await stripe("POST", `/v1/webhook_endpoints/${endpoint.id}`, {
      enabled_events: WEBHOOK_EVENTS,
    });
    console.log(`Updated Stripe webhook endpoint ${endpoint.id} events`);
  } else {
    console.log(`Stripe webhook endpoint ${endpoint.id} already exists`);
  }
  emitOutput("webhook_created", "false");
}

if (mode === "price") {
  const selfHostedProduct = await ensureProduct(SELF_HOSTED);
  const selfHostedPrice = await ensureSelfHostedPrice(selfHostedProduct);
  emitEnv("STRIPE_PRICE_SELF_HOSTED", selfHostedPrice.id);

  const cloudProduct = await ensureProduct(CLOUD_DEVICES);
  const meter = await ensureMeter();
  const cloudPrice = await ensureCloudPrice(cloudProduct, meter);
  emitEnv("STRIPE_PRICE_CLOUD_DEVICE", cloudPrice.id);

  console.log(`Using Stripe prices ${selfHostedPrice.id} and ${cloudPrice.id}`);
} else {
  await ensureWebhook();
}
