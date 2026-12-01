# @mattrax/scripts

TypeScript types for [Mattrax scripts](https://github.com/mattrax/Mattrax/blob/main/docs/manage/scripts.md).

A Mattrax TypeScript script is a single file with no imports. The server compiles
it when the script is saved, and `mattraxd` runs the compiled JavaScript in an
embedded, bounded runtime. This package describes that runtime surface so an
editor can complete and type-check a script before it is pasted into Mattrax.

```ts
import type { MattraxScriptHost } from "@mattrax/scripts";

const host: MattraxScriptHost = mattrax;
const hostname = host.env.HOSTNAME ?? "unknown";

console.log(JSON.stringify({ hostname }));
```

This package is **not yet published on npm**. Add the checkout as a local
`file:` dependency to use it:

```json
{
  "dependencies": {
    "@mattrax/scripts": "file:../Mattrax/packages/scripts"
  }
}
```

Then point a local type-checking project at it:

```json
{
  "compilerOptions": {
    "strict": true,
    "lib": ["ES2023", "DOM"],
    "types": ["@mattrax/scripts"]
  }
}
```

`global.d.ts` supplies the `mattrax` global; the package also exports the
contract types for direct imports. Publishing to npm is a follow-up.

The host is deliberately small:

| Global | Behaviour |
| --- | --- |
| `console.log/info/debug` | stdout |
| `console.warn/error` | stderr |
| `mattrax.env` | script environment plus `MATTRAX_TRIGGER_TYPE`, `MATTRAX_SCRIPT_ID` and `MATTRAX_RUN_AS` |
| `mattrax.scriptId`, `mattrax.trigger`, `mattrax.runAs` | run metadata |
| `mattrax.exit(code?)` | finish with an exit code |

`mattrax`, `console` and `mattrax.env` entries are read-only, so a typo cannot
change the host binding or the process environment.

There is no `fetch`, filesystem, process-spawning, timer or module API. Output is
the result contract: one value per line, or a JSON object keyed by the device
attribute keys bound to the script.
