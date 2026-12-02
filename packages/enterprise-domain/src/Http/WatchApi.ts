import { Schema } from "effect";
import { HttpApiEndpoint } from "effect/http-api";
import { HttpApiGroup } from "effect/http-api";
import { AppleEnrollmentProfileResponse } from "../Enrollment.js";
import { EnterprisePublicAdeProfileErrors } from "../Errors.js";

/**
 * Public Apple Watch enrollment profile.
 *
 * `com.apple.configuration.watch.enrollment` names an `EnrollmentProfileURL`
 * that the watch downloads during pairing, without the iPhone's MDM identity.
 * The URL carries a short-lived HMAC token bound to one iPhone. The handler
 * re-checks the full enrollment gate and consumes the token once before
 * serving the same signed profile the phone uses to enroll.
 */
export const enterpriseWatchApi = HttpApiGroup.make("EnterpriseWatch")
  .add(
    HttpApiEndpoint.get("getAppleWatchEnrollmentProfile", "/v1/watch/enrollment-profile/:token", {
      error: EnterprisePublicAdeProfileErrors,
      params: { token: Schema.String },
      success: AppleEnrollmentProfileResponse,
    }),
  )
  .prefix("/api");
