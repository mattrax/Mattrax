import { Option, Schema } from "effect";
import {
  OsComplianceInfo,
  osComplianceLabel,
  osComplianceReasonText,
} from "@mattrax/enterprise-domain/client";
import type { OsComplianceStatus } from "@mattrax/enterprise-domain/client";

export { osComplianceLabel, osComplianceReasonText };

const decode = Schema.decodeUnknownOption(OsComplianceInfo);

/**
 * Device payloads carry compliance as an optional JSON value so the shared
 * DeviceRow schema stays small. Decode it once here.
 */
export const decodeOsCompliance = (value: Schema.Json | undefined): OsComplianceInfo | undefined =>
  Option.getOrUndefined(decode(value));

export type OsComplianceTone = {
  readonly variant: "success" | "warning" | "destructive" | "info" | "outline";
  readonly dot: "success" | "warning" | "destructive" | "info" | "neutral";
};

export const osComplianceTone = (status: OsComplianceStatus): OsComplianceTone => {
  switch (status) {
    case "compliant":
      return { variant: "success", dot: "success" };
    case "update-available":
      return { variant: "info", dot: "info" };
    case "below-minimum":
      return { variant: "warning", dot: "warning" };
    default:
      return { variant: "outline", dot: "neutral" };
  }
};
