import { noReexports } from "./rules/no-reexports.ts";

const plugin = {
  meta: { name: "architecture" },
  rules: { "no-reexports": noReexports },
};

export default plugin;
