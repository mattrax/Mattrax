import { THEME_COLOURS } from "./theme";

/**
 * Installability metadata shared by the document head, the manifest and tests.
 *
 * The dashboard is authenticated, so the worker deliberately caches only the
 * offline document: serving a stale fleet view would misrepresent device data.
 */

export const PWA_MANIFEST = "/manifest.webmanifest";

export const PWA_APPLE_TOUCH_ICON = "/assets/pwa/apple-touch-icon.png";

export const PWA_ICON_192 = "/assets/pwa/icon-192.png";

export const PWA_ICON_512 = "/assets/pwa/icon-512.png";

export const PWA_ICON_MASKABLE = "/assets/pwa/icon-maskable-512.png";

/** The first-rendered light background; also the manifest splash colour. */
export const PWA_BACKGROUND_COLOUR = THEME_COLOURS.light;

export type AppleStartupImage = {
  readonly width: number;
  readonly height: number;
  readonly dpr: number;
  readonly href: string;
};

/**
 * iPhone and iPad sizes Mattrax installs on. Each entry produces portrait and
 * landscape media queries; the PNG pixel dimensions match points x DPR.
 */
export const APPLE_STARTUP_DEVICES: ReadonlyArray<{
  readonly width: number;
  readonly height: number;
  readonly dpr: number;
}> = [
  { width: 375, height: 667, dpr: 2 },
  { width: 393, height: 852, dpr: 3 },
  { width: 402, height: 874, dpr: 3 },
  { width: 430, height: 932, dpr: 3 },
  { width: 820, height: 1180, dpr: 2 },
  { width: 1024, height: 1366, dpr: 2 },
];

const startupHref = (width: number, height: number, orientation: "portrait" | "landscape") =>
  `/assets/pwa/splash/${width}x${height}-${orientation}.png`;

/** Every startup image link the document should emit. */
export const APPLE_STARTUP_IMAGES: ReadonlyArray<AppleStartupImage> = APPLE_STARTUP_DEVICES.flatMap(
  (device) => [
    {
      ...device,
      href: startupHref(device.width, device.height, "portrait"),
    },
    {
      ...device,
      href: startupHref(device.width, device.height, "landscape"),
    },
  ],
);

/** The media query iOS uses to pick one startup image. */
export const appleStartupMedia = (image: AppleStartupImage): string => {
  const landscape = image.href.endsWith("-landscape.png");
  const width = landscape ? image.height : image.width;
  const height = landscape ? image.width : image.height;

  return `(device-width: ${width}px) and (device-height: ${height}px) and (-webkit-device-pixel-ratio: ${image.dpr}) and (orientation: ${landscape ? "landscape" : "portrait"})`;
};

/**
 * Register the offline shell in production browsers. Unsupported browsers and
 * failures are ignored: installability does not depend on the worker.
 */
export async function registerServiceWorker(): Promise<boolean> {
  if (typeof navigator === "undefined" || !("serviceWorker" in navigator)) return false;

  try {
    await navigator.serviceWorker.register("/sw.js", { scope: "/" });

    return true;
  } catch (error) {
    // Installability and the app shell do not depend on the worker; report the
    // failure without turning a successful page load into an error.
    console.warn("[pwa] service worker registration failed", error);

    return false;
  }
}
