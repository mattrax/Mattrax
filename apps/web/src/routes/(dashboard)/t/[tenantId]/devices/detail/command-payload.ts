import type { enterprise } from "~/lib/enterprise/clients";

/**
 * Payload accepted by the device command mutation, derived from the facade so
 * the action union and optional parameters stay in one place.
 */
export type DeviceCommandPayload = Parameters<typeof enterprise.deviceAction>[2];
