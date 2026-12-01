import type { RouteParam } from "./transport";
import { required, endpoint } from "./transport";
import type { WebhookEndpointInfo, WebhookDeliveryQuery } from "@mattrax/enterprise-domain/client";

/** Webhook endpoints, deliveries and replay. */
export const createWebhooksClient = () => ({
  listWebhooks: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listWebhookEndpoints({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  createWebhook: (
    tenantId: RouteParam,
    payload: {
      url: string;
      description?: string | null;
      events: WebhookEndpointInfo["events"];
      enabled?: boolean;
    },
  ) =>
    endpoint((api) =>
      api.createWebhookEndpoint({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  patchWebhook: (
    tenantId: RouteParam,
    webhookId: RouteParam,
    payload: Partial<{
      url: string;
      description: string | null;
      events: WebhookEndpointInfo["events"];
      enabled: boolean;
    }>,
  ) =>
    endpoint((api) =>
      api.patchWebhookEndpoint({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
        },
        payload,
      }),
    ),
  deleteWebhook: (tenantId: RouteParam, webhookId: RouteParam) =>
    endpoint((api) =>
      api.deleteWebhookEndpoint({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
        },
      }),
    ),
  rotateWebhookSecret: (tenantId: RouteParam, webhookId: RouteParam) =>
    endpoint((api) =>
      api.rotateWebhookSecret({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
        },
      }),
    ),
  testWebhook: (tenantId: RouteParam, webhookId: RouteParam) =>
    endpoint((api) =>
      api.testWebhookEndpoint({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
        },
      }),
    ),
  listWebhookDeliveries: (
    tenantId: RouteParam,
    webhookId: RouteParam,
    query: WebhookDeliveryQuery = {},
  ) =>
    endpoint((api) =>
      api.listWebhookDeliveries({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
        },
        query,
      }),
    ),
  getWebhookDelivery: (tenantId: RouteParam, webhookId: RouteParam, deliveryId: RouteParam) =>
    endpoint((api) =>
      api.getWebhookDelivery({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
          deliveryId: required(deliveryId, "deliveryId"),
        },
      }),
    ),
  replayWebhookDelivery: (tenantId: RouteParam, webhookId: RouteParam, deliveryId: RouteParam) =>
    endpoint((api) =>
      api.replayWebhookDelivery({
        params: {
          tenantId: required(tenantId, "tenantId"),
          webhookId: required(webhookId, "webhookId"),
          deliveryId: required(deliveryId, "deliveryId"),
        },
      }),
    ),
});
