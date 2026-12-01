import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  APPLE_STARTUP_DEVICES,
  APPLE_STARTUP_IMAGES,
  PWA_ICON_192,
  PWA_ICON_512,
  PWA_ICON_MASKABLE,
  appleStartupMedia,
} from "./pwa";

const publicDirectory = join(import.meta.dirname, "..", "..", "public");

const pngSize = (path: string) => {
  const bytes = readFileSync(join(publicDirectory, path));

  return { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
};

describe("PWA metadata", () => {
  it("ships a manifest with install icons and a dashboard start URL", () => {
    const manifest = JSON.parse(
      readFileSync(join(publicDirectory, "manifest.webmanifest"), "utf8"),
    );

    expect(manifest).toMatchObject({
      name: "Mattrax",
      short_name: "Mattrax",
      start_url: "/dashboard",
      display: "standalone",
    });
    expect(manifest.icons).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ sizes: "192x192", purpose: "any" }),
        expect.objectContaining({ sizes: "512x512", purpose: "any" }),
        expect.objectContaining({ sizes: "512x512", purpose: "maskable" }),
      ]),
    );
  });

  it("ships opaque PNG icons at their declared sizes", () => {
    expect(pngSize(PWA_ICON_192)).toEqual({ width: 192, height: 192 });
    expect(pngSize(PWA_ICON_512)).toEqual({ width: 512, height: 512 });
    expect(pngSize(PWA_ICON_MASKABLE)).toEqual({ width: 512, height: 512 });
  });

  it("emits one portrait and one landscape startup image per device", () => {
    expect(APPLE_STARTUP_IMAGES).toHaveLength(APPLE_STARTUP_DEVICES.length * 2);

    for (const device of APPLE_STARTUP_DEVICES) {
      const portrait = pngSize(`assets/pwa/splash/${device.width}x${device.height}-portrait.png`);
      const landscape = pngSize(`assets/pwa/splash/${device.width}x${device.height}-landscape.png`);

      expect(portrait).toEqual({
        width: device.width * device.dpr,
        height: device.height * device.dpr,
      });
      expect(landscape).toEqual({
        width: device.height * device.dpr,
        height: device.width * device.dpr,
      });
    }
  });

  it("never deletes another app's service-worker caches", () => {
    const worker = readFileSync(join(publicDirectory, "sw.js"), "utf8");

    expect(worker).toContain('key.startsWith("mattrax-")');
    expect(worker).not.toMatch(/keys\.filter\(\(key\) => key !== CACHE\)/);
  });

  it("matches the startup media query to the image orientation", () => {
    const portrait = APPLE_STARTUP_IMAGES.find((image) => image.href.endsWith("-portrait.png"))!;
    const landscape = APPLE_STARTUP_IMAGES.find((image) => image.href.endsWith("-landscape.png"))!;

    expect(appleStartupMedia(portrait)).toContain("orientation: portrait");
    expect(appleStartupMedia(landscape)).toContain("orientation: landscape");
    expect(appleStartupMedia(landscape)).toContain(`device-width: ${landscape.height}px`);
  });
});
