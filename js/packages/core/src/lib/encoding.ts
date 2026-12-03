/** WHATWG TextEncoder semantics, including replacement of unpaired UTF-16 surrogates. */
export function normalizeUtf16(value: string): string {
  let normalized = "";
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = value.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        normalized += value[i] + value[++i];
      } else normalized += "\ufffd";
    } else normalized += code >= 0xdc00 && code <= 0xdfff ? "\ufffd" : value[i];
  }
  return normalized;
}

/** Encode UTF-16 as UTF-8, replacing unpaired surrogates with U+FFFD. */
export function encodeUtf8(value: string): Uint8Array {
  const bytes = new Uint8Array(value.length * 3);
  let offset = 0;
  for (let i = 0; i < value.length; i++) {
    let code = value.codePointAt(i)!;
    if (code > 0xffff) i++;
    else if (code >= 0xd800 && code <= 0xdfff) code = 0xfffd;

    if (code < 0x80) {
      bytes[offset++] = code;
      continue;
    }
    if (code < 0x800) {
      bytes[offset++] = 0xc0 | (code >> 6);
    } else {
      if (code < 0x10000) {
        bytes[offset++] = 0xe0 | (code >> 12);
      } else {
        bytes[offset++] = 0xf0 | (code >> 18);
        bytes[offset++] = 0x80 | ((code >> 12) & 0x3f);
      }
      bytes[offset++] = 0x80 | ((code >> 6) & 0x3f);
    }
    bytes[offset++] = 0x80 | (code & 0x3f);
  }
  return bytes.subarray(0, offset);
}

/** Strict UTF-8 for protocol JSON, preserving an initial BOM. */
export function decodeUtf8(bytes: Uint8Array): string {
  return decode(bytes, true);
}

/** Replacement decoding for bridge JSON input and diagnostics. */
export function decodeUtf8Lossy(bytes: Uint8Array): string {
  return decode(bytes, false);
}

function decode(bytes: Uint8Array, strict: boolean): string {
  let text = "";
  for (let i = 0; i < bytes.length; ) {
    const lead = bytes[i];
    if (lead < 0x80) {
      text += String.fromCharCode(lead);
      i++;
      continue;
    }
    const size =
      lead >= 0xc2 && lead <= 0xdf
        ? 2
        : lead >= 0xe0 && lead <= 0xef
          ? 3
          : lead >= 0xf0 && lead <= 0xf4
            ? 4
            : 0;
    if (!size) {
      if (strict) throw new Error("Invalid UTF-8");
      text += "\ufffd";
      i++;
      continue;
    }
    let code = lead & (0x7f >> size);
    let consumed = 1;
    for (; consumed < size; consumed++) {
      const byte = bytes[i + consumed];
      const min =
        consumed === 1 && lead === 0xe0
          ? 0xa0
          : consumed === 1 && lead === 0xf0
            ? 0x90
            : 0x80;
      const max =
        consumed === 1 && lead === 0xed
          ? 0x9f
          : consumed === 1 && lead === 0xf4
            ? 0x8f
            : 0xbf;
      if (byte === undefined || byte < min || byte > max) break;
      code = (code << 6) | (byte & 0x3f);
    }
    if (consumed !== size && strict) throw new Error("Invalid UTF-8");
    text += consumed === size ? String.fromCodePoint(code) : "\ufffd";
    i += consumed;
  }
  return text;
}
