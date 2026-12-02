import { Schema } from "effect";
import { HttpApiEndpoint } from "effect/http-api";
import { HttpApiGroup } from "effect/http-api";
import { AppleEnrollmentProfileResponse } from "../Enrollment.js";
import { EnterprisePublicEnrollmentProfileErrors } from "../Errors.js";

/**
 * Public Apple Watch enrollment profile.
 *
 * `com.apple.configuration.watch.enrollment` names an `EnrollmentProfileURL`
 * that the watch downloads during pairing, without the iPhone's MDM identity.
 * The URL carries an HMAC-signed, device-bound token; the handler verifies the
 * tenant flag and ABM connection before serving the same signed profile the
 * phone uses to enroll.
 */
export const enterpriseWatchApi = HttpApiGroup.make("EnterpriseWatch")
  .add(
    HttpApiEndpoint.get("getAppleWatchEnrollmentProfile", "/v1/watch/enrollment-profile/:token", {
      error: EnterprisePublicEnrollmentProfileErrors,
      params: { token: Schema.String },
      success: AppleEnrollmentProfileResponse,
    }),
  )
  .prefix("/api");
