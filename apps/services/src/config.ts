import { Schema } from "effect";

/** The hosted-services listener port. Unlike `Number(...)`, garbage fails startup. */
const Port = Schema.NumberFromString.check(
  Schema.isInt(),
  Schema.isGreaterThanOrEqualTo(1),
  Schema.isLessThanOrEqualTo(65_535),
);

export const servicesPortFromEnv = (source: NodeJS.ProcessEnv): number => {
  try {
    return Schema.decodeUnknownSync(Port)(source.PORT?.trim() || "8788");
  } catch (error) {
    throw new Error("PORT must be an integer between 1 and 65535", { cause: error });
  }
};
