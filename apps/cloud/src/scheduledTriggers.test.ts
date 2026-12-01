import { DAILY_CRON, HOURLY_CRON } from "@mattrax/cloud-services";
import { describe, expect, it } from "vitest";
import { scheduledTriggerFor } from "./scheduledTriggers.js";

describe("scheduled trigger dispatch", () => {
  it("recognises the shared daily and hourly expressions", () => {
    expect(scheduledTriggerFor(DAILY_CRON)).toBe("daily");
    expect(scheduledTriggerFor(HOURLY_CRON)).toBe("hourly");
  });

  it("names the unknown expression and both supported schedules when rejecting it", () => {
    const trigger = (): void => {
      scheduledTriggerFor("0 * * * *");
    };

    expect(trigger).toThrow(/is not handled/);

    try {
      trigger();
    } catch (error) {
      expect(error).toBeInstanceOf(Error);

      const message = (error as Error).message;
      expect(message).toContain('"0 * * * *"');
      expect(message).toContain(DAILY_CRON);
      expect(message).toContain(HOURLY_CRON);
    }
  });
});
