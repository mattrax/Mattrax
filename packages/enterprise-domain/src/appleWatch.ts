/**
 * Apple Watch recognition and the limits of watch management.
 *
 * An Apple Watch enrols through its paired, supervised iPhone and then reports
 * like any other MDM device: its own UDID, a `Watch` model identifier and a
 * watchOS marketing version. Apple has no standalone watch enrolment, no watch
 * app install/update commands, and no watchOS software-update declaration, so
 * the product must recognise a watch instead of treating it as an iPhone.
 */

const APPLE_WATCH_MODEL = /^(Watch\d+,\d+|Apple Watch.*)$/i;

/** Whether an Apple model identifier names an Apple Watch (for example `Watch6,1`). */
export const isAppleWatchModel = (model: string | null | undefined): boolean =>
  APPLE_WATCH_MODEL.test(model?.trim() ?? "");

/** Whether an OS edition string is watchOS (device inventory or enrollment). */
export const isAppleWatchOs = (osEdition: string | null | undefined): boolean =>
  /^watchos$/i.test(osEdition?.trim() ?? "");

/** Whether a device row is an Apple Watch. */
export const isAppleWatchDevice = (input: {
  readonly proto?: string | null;
  readonly model?: string | null;
  readonly osEdition?: string | null;
}): boolean =>
  input.proto === "apple" && (isAppleWatchModel(input.model) || isAppleWatchOs(input.osEdition));

/**
 * What Mattrax can and cannot do with a paired watch, in operator wording.
 * Watches inherit iPhone restrictions through the pairing, but Apple exposes no
 * watch app or watchOS update command.
 */
export const APPLE_WATCH_MANAGEMENT_LIMITATIONS =
  "Apple Watch enrols through its paired, supervised iPhone. WatchOS applies a subset of the iPhone's restrictions through that pairing; Mattrax does not deliver watch-specific declarations or verify which settings reach the watch. Apple provides no watch app install/update command and Mattrax does not manage watchOS software updates.";

/** Why a watch cannot enrol without the iPhone pairing token. */
export const APPLE_WATCH_PAIRING_REQUIRED =
  "An Apple Watch must enrol through its paired, supervised iPhone. Start pairing on the iPhone; the watch then requests a pairing token and retries. A standalone watch enrolment is rejected by Apple's protocol.";

/** Whether an enrolment request is an Apple Watch that still needs the pairing token. */
export const needsAppleWatchPairing = (input: {
  readonly model?: string | null;
  readonly osVersion?: string | null;
  readonly osEdition?: string | null;
  readonly hasPairingToken: boolean;
}): boolean =>
  (isAppleWatchModel(input.model) || isAppleWatchOs(input.osEdition)) && !input.hasPairingToken;
