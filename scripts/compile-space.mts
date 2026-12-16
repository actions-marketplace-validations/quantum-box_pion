// Cargo builds run offline without node_modules. The source is type-checked
// separately in CI. Emit classic scripts so a saved page works over file://.
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { basename, join } from "node:path";

const [out, ...sources] = process.argv.slice(2);
for (const source of sources) {
  const script = stripTypeScriptTypes(readFileSync(source, "utf8"));
  if (/<\/script/i.test(script)) throw new Error(`Unsafe inline script terminator in ${source}`);
  if (out === "-") process.stdout.write(script);
  else writeFileSync(join(out, basename(source, ".ts") + ".js"), script);
}
