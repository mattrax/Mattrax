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

Add it to a local type-checking project:

```json
{
  "compilerOptions": {
    "strict": true,
    "lib": ["ES2023", "DOM"],
    "types": ["@mattrax/scripts"]
  }
}
```

The host is deliberately small:

| Global | Behaviour |
| --- | --- |
| `console.log/info/debug` | stdout |
| `console.warn/error` | stderr |
| `mattrax.env` | script environment plus `MATTRAX_TRIGGER_TYPE`, `MATTRAX_SCRIPT_ID` and `MATTRAX_RUN_AS` |
| `mattrax.scriptId`, `mattrax.trigger`, `mattrax.runAs` | run metadata |
| `mattrax.exit(code?)` | finish with an exit code |

There is no `fetch`, filesystem, process-spawning, timer or module API. Output is
the result contract: one value per line, or a JSON object keyed by the device
attribute keys bound to the script.
