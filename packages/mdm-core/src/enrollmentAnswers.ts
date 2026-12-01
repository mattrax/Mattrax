import { Effect } from "effect";
import { and, eq, inArray } from "drizzle-orm";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { validateAttributeValue } from "@mattrax/enterprise-domain";
import { writeSystemAudit } from "./audit.ts";

/**
 * Rows a delete actually removed. MySQL resolves a delete to a result header;
 * the in-memory stores used by callers' tests resolve to the removed rows.
 */
const deletedRowCount = (result: unknown): number => {
  if (Array.isArray(result)) {
    const header = result[0] as { readonly affectedRows?: unknown } | undefined;

    return typeof header?.affectedRows === "number" ? header.affectedRows : result.length;
  }

  if (result && typeof result === "object") {
    const affected = (result as { readonly affectedRows?: unknown }).affectedRows;

    if (typeof affected === "number") return affected;
  }

  return 0;
};

/**
 * Apply answers submitted on the public enrollment page to devices that exist
 * with the same serial.
 *
 * Claiming is part of the device write path (enrollment, or the moment an
 * answer is submitted for a device that already exists), never a device read.
 * Reads must stay read-only: at fleet scale a list or export would otherwise
 * turn into a per-device attribute upsert plus audit and realtime writes.
 *
 * Idempotent: consumed rows are deleted in the same effect, and the unique
 * device/attribute key makes concurrent claims converge on the same value.
 */
export const claimEnrollmentAnswers = (
  db: EnterpriseDb,
  organizationId: string,
  devices: ReadonlyArray<{ readonly id: string; readonly serial: string | null }>,
) =>
  Effect.gen(function* () {
    const bySerial = new Map<string, string>();

    for (const device of devices) {
      const serial = device.serial?.trim();

      if (serial) bySerial.set(serial, device.id);
    }

    if (bySerial.size === 0) return;

    const answers = yield* db
      .select()
      .from(schema.enrollmentAnswer)
      .where(
        and(
          eq(schema.enrollmentAnswer.organizationId, organizationId),
          inArray(schema.enrollmentAnswer.serial, [...bySerial.keys()]),
        ),
      );

    if (answers.length === 0) return;

    const definitions = yield* db
      .select()
      .from(schema.attributeDefinition)
      .where(
        and(
          eq(schema.attributeDefinition.organizationId, organizationId),
          inArray(
            schema.attributeDefinition.id,
            answers.map((answer) => answer.attributeId),
          ),
        ),
      );

    const definitionsById = new Map(definitions.map((definition) => [definition.id, definition]));
    const timestamp = new Date();
    const claimed: Array<typeof schema.enrollmentAnswer.$inferSelect> = [];
    const mentioned = new Map<string, Set<string>>();

    for (const answer of answers) {
      const deviceId = bySerial.get(answer.serial);

      if (!deviceId) continue;

      // The answer was validated at submission; re-check against the current
      // definition because an administrator may have edited options since.
      const definition = definitionsById.get(answer.attributeId);

      if (!definition) continue;

      // A script owns its attribute's values, so an enrollment answer must not
      // become a value the next collection silently overwrites.
      if (definition.source === "script") continue;

      const result = validateAttributeValue({ ...definition, required: false }, answer.value);

      if (!result.ok) continue;

      yield* db
        .insert(schema.deviceAttribute)
        .values({
          deviceId,
          attributeId: definition.id,
          organizationId,
          value: result.value,
          updatedByAccountId: null,
          updatedAt: timestamp,
        })
        .onDuplicateKeyUpdate({ set: { value: result.value, updatedAt: timestamp } });

      claimed.push(answer);
      const keys = mentioned.get(deviceId) ?? new Set<string>();
      keys.add(definition.key);
      mentioned.set(deviceId, keys);
    }

    if (claimed.length === 0) return;

    // Only the rows we applied are consumed. A concurrent claim converges on
    // the same attribute values through the unique device/attribute key, and
    // the second delete removes nothing. Audit only the caller that actually
    // consumed the answers, so two concurrent claims cannot double-audit.
    const removed = yield* db.delete(schema.enrollmentAnswer).where(
      and(
        eq(schema.enrollmentAnswer.organizationId, organizationId),
        inArray(
          schema.enrollmentAnswer.id,
          claimed.map((answer) => answer.id),
        ),
      ),
    );

    if (deletedRowCount(removed) === 0) return;

    for (const [deviceId, keys] of mentioned)
      yield* writeSystemAudit(db, {
        organizationId,
        action: "device.attributes_updated",
        targetType: "device",
        targetId: deviceId,
        metadata: { source: "enrollment", keys: [...keys].sort() },
      });
  });
