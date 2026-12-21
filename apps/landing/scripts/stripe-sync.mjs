#!/usr/bin/env node
/**
 * Ensures the Stripe billing setup the Worker uses exists, idempotently.
 *
 * Modes:
 *   price    - ensure the self-hosted product and $10/month price; writes
 *              STRIPE_PRICE_SELF_HOSTED to $GITHUB_ENV.
 *   webhook  - ensure the production webhook endpoint; when it is created its
 *              signing secret is written to $GITHUB_OUTPUT (masked).
 *
 * Needs STRIPE_SETUP_API_KEY, a restricted live key with Products, Prices and
 * Webhook Endpoints write access. The Worker's own runtime key is separate.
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

const PRODUCT_NAME = "Mattrax Self-Hosted";
const LOOKUP_KEY = "mattrax_self_hosted_monthly";
const UNIT_AMOUNT = 1000; // $10.00 a month
const CURRENCY = "usd";
const WEBHOOK_URL = process.env.STRIPE_WEBHOOK_URL ?? "https://mattrax.app/services/api/v1/stripe/webhook";
const WEBHOOK_EVENTS = [
  "checkout.session.completed",
  "customer.subscription.created",
  "customer.subscription.updated",
  "customer.subscription.deleted",
];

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

async function ensureProduct() {
  const products = await stripe("GET", "/v1/products", { active: true, limit: 100 });
  let product = products.data.find((item) => item.metadata?.mattrax_service === "self_hosted");
  if (!product) {
    product = await stripe("POST", "/v1/products", {
      name: PRODUCT_NAME,
      description: "Mattrax Services for one self-hosted tenant",
      metadata: { mattrax_service: "self_hosted" },
    });
    console.log(`Created Stripe product ${product.id}`);
  }
  return product;
}

async function ensurePrice(product) {
  const prices = await stripe("GET", "/v1/prices", { lookup_keys: [LOOKUP_KEY], active: true, limit: 10 });
  let price = prices.data.find(
    (item) =>
      item.product === product.id &&
      item.currency === CURRENCY &&
      item.unit_amount === UNIT_AMOUNT &&
      item.recurring?.interval === "month" &&
      item.recurring?.interval_count === 1,
  );

  if (!price && prices.data.length > 0) {
    // Prices are immutable: retire any price holding our lookup key, then create the right one.
    for (const old of prices.data) {
      await stripe("POST", `/v1/prices/${old.id}`, { active: false, lookup_key: "" });
      console.log(`Retired stale Stripe price ${old.id}`);
    }
  }

  if (!price) {
    price = await stripe("POST", "/v1/prices", {
      product: product.id,
      currency: CURRENCY,
      unit_amount: UNIT_AMOUNT,
      recurring: { interval: "month", interval_count: 1 },
      lookup_key: LOOKUP_KEY,
      metadata: { mattrax_service: "self_hosted" },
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
  const product = await ensureProduct();
  const price = await ensurePrice(product);
  emitEnv("STRIPE_PRICE_SELF_HOSTED", price.id);
  console.log(`Using Stripe price ${price.id}`);
} else {
  await ensureWebhook();
}
