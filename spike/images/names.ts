// Edits as FlexBuffers maps with names, sharing keys and key vectors or not. Run in .local/spike: bun names.ts
import { Builder } from "flatbuffers/js/flexbuffers/builder.js";
import { zstdCompressSync } from "node:zlib";
const tables = JSON.parse(await Bun.file("vortex/data/tables.json").text());
const lines = (await Bun.file("events.ndjson").text()).trim().split("\n").map((l) => JSON.parse(l));
const say = (name: string, sizes: number[], zs: number) => {
  sizes.sort((a, b) => a - b);
  console.log(`${name}: median ${sizes[sizes.length >> 1]}, p90 ${sizes[Math.floor(sizes.length * .9)]}, total ${(sizes.reduce((a, b) => a + b) / 1e6).toFixed(2)} MB, zstd-3 ${(zs / 1e6).toFixed(2)} MB`);
};
for (const [name, strings, keys, vectors] of [["nothing shared", 0, 0, 0], ["keys shared", 0, 1, 0], ["keys and key vectors shared", 0, 1, 1], ["keys, key vectors and strings shared", 1, 1, 1]] as const) {
  const sizes: number[] = []; let zs = 0;
  for (const event of lines) {
    const b = new Builder(2048, !!strings, !!keys, !!vectors);
    const value = (v: any) => v === null ? b.add(null) : typeof v === "number" ? b.addInt(v) : typeof v === "string" ? b.add(v)
      : "u" in v ? b.add("absent") : b.add(new Uint8Array(Buffer.from(v.b, "hex")));
    b.startMap(); b.addKey("edits"); b.startMap();
    for (const [t, rows] of event) {
      const { name, cols, pk } = tables[t], key = pk.map((i: any) => typeof i === "number" ? cols[i] : i);
      b.addKey(`${t}.${name}`); b.startMap();
      b.addKey("key"); b.startVector(); key.forEach((k: string) => b.add(k)); b.end();
      b.addKey("rows"); b.startVector();
      for (const [k, before, after] of rows) {
        b.startVector();
        // The whole row has its key; what an update had before has only what changed.
        const map = (f: any, whole: boolean) => {
          if (f === null) return b.add(null);
          b.startMap();
          if (whole) key.forEach((n: string, i: number) => { b.addKey(n); value(k[i]); });
          for (const [i, v] of f) { b.addKey(cols[i]); value(v); }
          b.end();
        };
        map(before, after === null); map(after, true); b.end();
      }
      b.end(); b.end();
    }
    b.end(); b.end();
    const out = b.finish(); sizes.push(out.length); zs += zstdCompressSync(out).length;
  }
  say(`FlexBuffers with names, ${name}`, sizes, zs);
}
