import { DAILY_CRON, HOURLY_CRON } from "@mattrax/cloud-services";

/** The two schedules `cloudflare.config.ts` declares. */
export type ScheduledTrigger = "daily" | "hourly";

/**
 * Classify a platform cron expression.
 *
 * A trigger this Worker did not declare must fail the scheduled event: an
 * ignored expression looks like a successful tick that did no work, so a
 * config typo would only surface as silently missing maintenance.
 */
export const scheduledTriggerFor = (cron: string): ScheduledTrigger => {
  if (cron === DAILY_CRON) return "daily";

  if (cron === HOURLY_CRON) return "hourly";

  throw new Error(
    `Scheduled trigger "${cron}" is not handled; expected "${DAILY_CRON}" (daily) or "${HOURLY_CRON}" (hourly).`,
  );
};
