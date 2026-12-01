import type { ApplePush } from "@mattrax/enterprise-backend";

/**
 * Scheduled sweeps push inline.
 *
 * A scheduler tick owns a scoped MySQL runtime (see `scheduledRuntimeLayer`)
 * that is released when the tick returns. The background delivery queue is
 * process-lifetime and its workers are detached, so a queued job can start
 * after that pool is closed and then fail every DB read/write. Cron has no
 * request latency to protect, so it deliberately does not queue pushes.
 */
export const runScheduledApplePush = (
  applePush: Pick<ApplePush, "pushAppleDevices">,
  deviceIds: ReadonlyArray<string>,
) => applePush.pushAppleDevices(deviceIds, { inline: true });
