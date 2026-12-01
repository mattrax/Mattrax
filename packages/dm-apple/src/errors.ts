import { MdmError } from "./schema.js";

/**
 * Map a backend or protocol failure to the single Apple MDM error type.
 *
 * A failure that is already an `MdmError` keeps its message and cause, so
 * callers that care about a specific protocol error do not lose it when a
 * broader boundary adds context.
 */
export const toMdmError =
  (message: string) =>
  (cause: unknown): MdmError =>
    cause instanceof MdmError ? cause : new MdmError({ message, cause });
