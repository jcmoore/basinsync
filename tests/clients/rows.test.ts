import { expect, test } from "bun:test";
import { toReference } from "./flexbuffer";
import { Basin, tuple, type Rows, type Value } from "./rows";
import { vectors } from "./vectors";

type Shown = null | string | { int: string } | { bytes: string };
const shared = vectors<{ tuples: [Shown, string][]; events: [string, Record<string, string>][] }>("rows");
const bytes = (hex: string) => new Uint8Array(Buffer.from(hex, "hex"));
const events = () => shared.events.map(([hex, state]) => {
  const rows = (toReference(bytes(hex).buffer).toObject() as unknown[])[3] as Rows;
  return { rows, state };
});

test("shared tuples", () => {
  for (const [shown, hex] of shared.tuples) {
    const value: Value = shown === null || typeof shown === "string" ? shown : "int" in shown ? BigInt(shown.int) : bytes(shown.bytes);
    expect(Buffer.from(tuple([value])).toString("hex")).toBe(hex);
  }
});
test("shared events come to the same state", () => {
  const basin = new Basin();
  for (const { rows, state } of events()) { basin.apply(rows); expect({ ...basin.state() }).toEqual(state); }
});
test("a row that isn't what was there is refused", () => {
  const basin = new Basin(), [first, second] = events();
  basin.apply(first!.rows);
  const [name, edit] = Object.entries(second!.rows.edits)[0]!;
  const field = Object.keys(edit.rows[0]![0]!)[0]!;
  edit.rows[0]![0]![field] = "another";
  expect(name).toBe("a");
  expect(() => basin.apply(second!.rows)).toThrow();
});
