/** Brand files in `public/`, served at stable URLs for the brand page and the nav's brand menu. */
export const brandAssets = {
  wordmark: { href: "/mattrax.png", filename: "mattrax-wordmark-black.png" },
  wordmarkWhite: { href: "/mattrax-white.png", filename: "mattrax-wordmark-white.png" },
  icon: { href: "/icon-1024.png", filename: "mattrax-icon.png" },
} as const;

/** Copies a PNG to the clipboard as an image. Resolves false when the browser refuses. */
export async function copyImage(href: string) {
  try {
    // Passing the blob as a promise keeps the write inside the click's user
    // activation, which Safari requires.
    const blob = fetch(href).then((response) => {
      if (!response.ok) throw new Error(`${href}: ${response.status}`);
      return response.blob();
    });
    await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
    return true;
  } catch {
    return false;
  }
}

/** Downloads every brand asset as one zip, built in the browser. */
export async function downloadBrandAssets() {
  const files = await Promise.all(
    Object.values(brandAssets).map(async (asset) => {
      const response = await fetch(asset.href);
      if (!response.ok) throw new Error(`${asset.href}: ${response.status}`);
      return { name: asset.filename, data: new Uint8Array(await response.arrayBuffer()) };
    }),
  );
  const { zip } = await import("./zip");
  const url = URL.createObjectURL(zip(files));
  const link = document.createElement("a");
  link.href = url;
  link.download = "mattrax-brand-assets.zip";
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}