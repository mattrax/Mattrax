import { Data } from "effect";

/**
 * A bundle that cannot be restored. Kept in its own module so the chunked
 * phase engine can throw it without importing the parsing module back.
 */
export class TenantRestoreError extends Data.TaggedError("TenantRestoreError")<{
  readonly reason: "invalid_bundle" | "snapshot_failed" | "write_failed";
  readonly message: string;
}> {}

export const invalidRestore = (message: string) =>
  new TenantRestoreError({ reason: "invalid_bundle", message });
