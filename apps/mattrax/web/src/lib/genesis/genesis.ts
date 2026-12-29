export const CLOUD_URL = "https://manage.mattrax.app";

export function renderGenesisConfig(
  exported: string,
  tenantId: string,
  server: string,
): string | null {
  const lines = exported.split("\n");
  if (lines.at(-1) === "") lines.pop();
  const index = lines.indexOf("tenant:");
  if (index === -1) return null;
  const rest = lines.slice(index + 1);
  if (rest.some((line) => line.startsWith("  id:") || line.startsWith("  server:"))) return null;
  const identity = [`  id: ${tenantId}`];
  if (server !== CLOUD_URL) identity.push(`  server: ${JSON.stringify(server)}`);
  return `${[...lines.slice(0, index + 1), ...identity, ...rest].join("\n")}\n`;
}
