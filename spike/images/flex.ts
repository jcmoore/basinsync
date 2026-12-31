// The same events as FlexBuffers, by the library that basinsync's clients use: `python3 formats.py export`, then `bun flex.ts`.
import { Builder } from "flatbuffers/js/flexbuffers/builder.js";
import { zstdCompressSync } from "node:zlib";
const lines = (await Bun.file("events.ndjson").text()).trim().split("\n").map((l) => JSON.parse(l));
for (const share of [true, false]) for (const form of ["maps by field id", "vectors of id, value"]) {
  const sizes: number[] = []; let zs = 0;
  for (const event of lines) {
    const b = new Builder(2048, share, true, true);
    const value = (v: any) => v === null ? b.add(null) : typeof v === "number" ? b.addInt(v) : typeof v === "string" ? b.add(v)
      : "u" in v ? b.add(false) : b.add(new Uint8Array(Buffer.from(v.b, "hex")));
    const fields = (f: any) => {
      if (f === null) return b.add(null);
      if (form.startsWith("maps")) { b.startMap(); for (const [i, v] of f) { b.addKey(String(i)); value(v); } }
      else { b.startVector(); for (const [i, v] of f) { b.addInt(i); value(v); } }
      b.end();
    };
    b.startVector();
    for (const [t, rows] of event) {
      b.addInt(t); b.startVector();
      for (const [key, before, after] of rows) {
        b.startVector(); b.startVector(); key.forEach(value); b.end(); fields(before); fields(after); b.end();
      }
      b.end();
    }
    b.end();
    const out = b.finish(); sizes.push(out.length); zs += zstdCompressSync(out).length;
  }
  sizes.sort((a, b) => a - b);
  console.log(`FlexBuffers, ${form}, ${share ? "strings shared" : "strings not shared"}: median ${sizes[sizes.length >> 1]}, total ${(sizes.reduce((a, b) => a + b) / 1e6).toFixed(2)} MB, zstd-3 ${(zs / 1e6).toFixed(2)} MB`);
}
