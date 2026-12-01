#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";

/**
 * Prove the documented consumer recipe works: a project with
 * `"types": ["@mattrax/scripts"]` sees the global `mattrax` and the exported
 * contract. A temporary node_modules mirror is used so the package does not
 * need to publish or link itself.
 */
const require = createRequire(import.meta.url);
const typescriptPackage = require.resolve("typescript/package.json");
const tsc = path.join(path.dirname(typescriptPackage), "bin", "tsc");
const packageRoot = path.resolve(import.meta.dirname, "..");
const fixture = await mkdtemp(path.join(tmpdir(), "mattrax-scripts-types-"));

try {
  await mkdir(path.join(fixture, "node_modules", "@mattrax"), { recursive: true });
  await symlink(packageRoot, path.join(fixture, "node_modules", "@mattrax", "scripts"), "dir");
  await copyFile(path.join(packageRoot, "test", "consumer.ts"), path.join(fixture, "consumer.ts"));
  await writeFile(
    path.join(fixture, "tsconfig.json"),
    JSON.stringify(
      {
        compilerOptions: {
          strict: true,
          noEmit: true,
          target: "esnext",
          lib: ["ES2023", "DOM"],
          module: "nodenext",
          moduleResolution: "nodenext",
          types: ["@mattrax/scripts"],
          skipLibCheck: true,
        },
        include: ["consumer.ts"],
      },
      null,
      2,
    ),
  );

  const result = spawnSync(process.execPath, [tsc, "-p", fixture], { encoding: "utf8" });

  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");

  if (result.status !== 0) process.exitCode = result.status ?? 1;
} finally {
  await rm(fixture, { recursive: true, force: true });
}
