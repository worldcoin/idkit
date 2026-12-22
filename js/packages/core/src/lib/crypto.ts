import { gcm } from "@noble/ciphers/aes";
import { base64 } from "@scure/base";

export const encodeBase64 = (bytes: Uint8Array): string => base64.encode(bytes);
export const decodeBase64 = (value: string): Uint8Array => base64.decode(value);

function validateAes(key: Uint8Array, iv: Uint8Array): void {
  if (key.length !== 32) throw new Error("Key must be 32 bytes");
  if (iv.length !== 12) throw new Error("Nonce must be 12 bytes");
}

export function encrypt(
  key: Uint8Array,
  iv: Uint8Array,
  plaintext: Uint8Array,
): Uint8Array {
  validateAes(key, iv);
  return gcm(key, iv).encrypt(plaintext);
}

export function decrypt(
  key: Uint8Array,
  iv: Uint8Array,
  ciphertext: Uint8Array,
): Uint8Array {
  validateAes(key, iv);
  return gcm(key, iv).decrypt(ciphertext);
}
