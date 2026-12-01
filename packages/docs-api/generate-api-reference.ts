import { mkdir, rm, writeFile } from "node:fs/promises";
import {
  operationCount,
  renderManagementReference,
  renderReferenceIndex,
  renderRestReference,
  restDocument,
  webhookDocument,
} from "./src/reference.ts";

const output = new URL("../../docs/api/reference/", import.meta.url);

await rm(output, { recursive: true, force: true });

await mkdir(output, { recursive: true });

await Promise.all([
  writeFile(new URL("index.md", output), renderReferenceIndex()),
  writeFile(new URL("rest.md", output), renderRestReference()),
  writeFile(new URL("management.md", output), renderManagementReference()),
]);

console.log(
  `Generated API reference: ${Object.keys(restDocument.paths).length} REST paths (${operationCount(restDocument)} operations), ${Object.keys(webhookDocument.paths).length} management paths`,
);
