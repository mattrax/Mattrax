import { Layer } from "effect";
import { AppleAssets } from "./assets.js";
import { AppleCheckin } from "./checkin.js";
import { AppleDdm } from "./ddm.js";
import { AppleFailureLog } from "./failure-log.js";
import { AppleEnrollmentProfiles, AppleProfiles } from "./profiles.js";
import { AppleMdmOrigin } from "./request.js";
import { AppleSignature } from "./verification.js";

/**
 * The complete Apple MDM protocol graph.
 *
 * Prefer composing the narrow service a route actually needs
 * (`AppleAssets.layer`, `AppleDdm.layer`, …). This aggregate exists for hosts
 * that mount every Apple route and for the end-to-end tests.
 */
export const AppleMdmServicesLive = Layer.mergeAll(
  AppleSignature.layer,
  AppleCheckin.layer,
  AppleDdm.layer,
  AppleAssets.layer,
  AppleProfiles.layer,
  AppleEnrollmentProfiles.layer,
  AppleFailureLog.layer,
  AppleMdmOrigin.layer,
);
