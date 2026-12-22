import { describe, it, expect } from "vitest";
import fc from "fast-check";
import { encodeUtf8, decodeUtf8, decodeUtf8Lossy } from "./encoding";
describe("portable UTF-8", () => {
  it("matches browser encoder scalar replacement", () => {
    fc.assert(
      fc.property(
        fc.array(fc.integer({ min: 0, max: 65535 }), { maxLength: 100 }),
        (units) => {
          const text = String.fromCharCode(...units);
          expect(encodeUtf8(text)).toEqual(new TextEncoder().encode(text));
        },
      ),
      { seed: 20260912, numRuns: 300 },
    );
  });
  it("matches strict and replacement browser decoding", () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 100 }), (bytes) => {
        expect(decodeUtf8Lossy(bytes)).toBe(
          new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes),
        );
        let text: string;
        try {
          text = new TextDecoder("utf-8", {
            fatal: true,
            ignoreBOM: true,
          }).decode(bytes);
        } catch {
          expect(() => decodeUtf8(bytes)).toThrow();
          return;
        }
        expect(decodeUtf8(bytes)).toBe(text);
      }),
      { seed: 20260912, numRuns: 300 },
    );
  });

  it.each(
    [
      [0x80],
      [0xc0, 0xaf],
      [0xc2],
      [0xe0, 0x80, 0x80],
      [0xe2, 0x82],
      [0xe2, 0x82, 0x41],
      [0xed, 0xa0, 0x80],
      [0xf0, 0x80, 0x80, 0x80],
      [0xf0, 0x9f, 0x8c],
      [0xf4, 0x90, 0x80, 0x80],
      [0xf5, 0x80, 0x80, 0x80],
    ].map((bytes) => [bytes]),
  )("rejects malformed UTF-8 %j", (bytes) => {
    const input = new Uint8Array(bytes);
    expect(() => decodeUtf8(input)).toThrow("Invalid UTF-8");
    expect(decodeUtf8Lossy(input)).toBe(
      new TextDecoder("utf-8", { ignoreBOM: true }).decode(input),
    );
  });

  it("preserves an initial BOM and decodes the highest Unicode scalar", () => {
    const bytes = Uint8Array.of(0xef, 0xbb, 0xbf, 0xf4, 0x8f, 0xbf, 0xbf);
    expect(decodeUtf8(bytes)).toBe("\ufeff\u{10ffff}");
  });
});
