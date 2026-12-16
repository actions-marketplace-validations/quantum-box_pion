// Check the values emitted by Rust against the same types the page reads.
// The browser only needs part of each record, so allow additional fields.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import ts from "typescript";

const html = readFileSync(process.argv[2], "utf8");
const records: Record<string, unknown> = Object.create(null);
const tags = /<script id="([^"]+)" type="application\/json">([\s\S]*?)<\/script>/g;
for (const [, id, content] of html.matchAll(tags)) {
  if (Object.hasOwn(records, id)) throw new Error("Duplicate payload #" + id);
  records[id] = JSON.parse(content);
}

// Type-check JSON literals in memory. No page code runs and no fixture is saved.
const fixture = resolve("pion-space-fixture.ts");
const source = `
  type Snapshot<T> = { readonly [K in keyof T]: Snapshot<T[K]> };
  const emitted = ${JSON.stringify(records, null, 2)} as const;
  emitted satisfies Snapshot<SpacePayloads>;
`;
const options: ts.CompilerOptions = {
  strict: true,
  noEmit: true,
  target: ts.ScriptTarget.ES2022,
  types: [],
  lib: ["lib.es2022.d.ts"],
};
const host = ts.createCompilerHost(options);
const read = host.readFile;
host.readFile = (path) => (path === fixture ? source : read(path));
const program = ts.createProgram(["src/space/report.d.ts", fixture], options, host);
const errors = ts.getPreEmitDiagnostics(program);
if (errors.length) {
  process.stderr.write(ts.formatDiagnostics(errors, host));
  process.exitCode = 1;
}
