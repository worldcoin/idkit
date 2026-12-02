// Restrict the authority to forms that fetch implementations interpret the
// same way. Staging can still supply a suffix, which bridge endpoints replace.
const authority =
  /^(https?):\/\/(\[[a-fA-F0-9:.]+\]|[a-zA-Z0-9.-]+)(?::([0-9]+))?(?=[/?#]|$)/;

function parseIpv4(host: string): number[] | undefined {
  const octets = host.split(".");
  if (
    octets.length !== 4 ||
    !octets.every(
      (octet) => /^(0|[1-9][0-9]{0,2})$/.test(octet) && Number(octet) <= 255,
    )
  )
    return;
  return octets.map(Number);
}

function isLocalIpv4([first, second]: number[]): boolean {
  return (
    first === 0 ||
    first === 10 ||
    first === 127 ||
    (first === 169 && second === 254) ||
    (first === 172 && second >= 16 && second <= 31) ||
    (first === 192 && second === 168)
  );
}

function parseIpv6(host: string): number[] {
  let address = host.slice(1, -1);
  if (address.includes(".")) {
    const tail = address.lastIndexOf(":") + 1;
    const ipv4 = parseIpv4(address.slice(tail));
    if (!ipv4 || tail === 0) throw new TypeError("Invalid IPv6 address");
    const high = (ipv4[0] << 8) | ipv4[1];
    const low = (ipv4[2] << 8) | ipv4[3];
    address =
      address.slice(0, tail) + high.toString(16) + ":" + low.toString(16);
  }
  const halves = address.split("::");
  const before = halves[0] ? halves[0].split(":") : [];
  const after = halves[1] ? halves[1].split(":") : [];
  const missing = 8 - before.length - after.length;
  if (
    halves.length > 2 ||
    (halves.length === 1 ? missing !== 0 : missing < 1) ||
    ![...before, ...after].every((word) => /^[a-f0-9]{1,4}$/.test(word))
  )
    throw new TypeError("Invalid IPv6 address");
  return [
    ...before.map((word) => parseInt(word, 16)),
    ...Array<number>(missing).fill(0),
    ...after.map((word) => parseInt(word, 16)),
  ];
}

function isLocalIpv6(words: number[]): boolean {
  const first = words[0];
  if ((first & 0xfe00) === 0xfc00 || (first & 0xffc0) === 0xfe80) return true;
  if (!words.slice(0, 5).every((word) => word === 0)) return false;
  if (words[5] === 0xffff) return isLocalIpv4([words[6] >> 8, words[6] & 0xff]);
  return words[5] === 0 && words[6] === 0 && words[7] <= 1;
}

function isLocalHost(host: string): boolean {
  if (host.startsWith("[")) return isLocalIpv6(parseIpv6(host));
  const ipv4 = parseIpv4(host);
  if (ipv4) return isLocalIpv4(ipv4);

  const labels = host.split(".");
  // A numeric final label can make fetch interpret the whole host as IPv4.
  if (
    host.length > 253 ||
    /^(?:[0-9]+|0x[0-9a-f]*)$/.test(labels[labels.length - 1]) ||
    !labels.every((label) =>
      /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label),
    )
  )
    throw new TypeError("Invalid bridge hostname");
  return (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host.endsWith(".local")
  );
}

function readAuthority(value: string) {
  const match = authority.exec(value);
  if (!match) throw new TypeError("Invalid bridge URL");
  const [prefix, scheme, hostname, portText] = match;
  const port = portText === undefined ? undefined : Number(portText);
  if (port !== undefined && port > 65535)
    throw new TypeError("Invalid bridge port");
  return {
    scheme,
    host: hostname.toLowerCase(),
    port: port === (scheme === "https" ? 443 : 80) ? undefined : port,
    suffix: value.slice(prefix.length),
  };
}

export function parseBridgeUrl(value: string) {
  if (
    typeof value !== "string" ||
    /[\u0000-\u0020\u007f\\]/.test(value) ||
    value !== value.trim()
  )
    throw new TypeError("Invalid bridge URL");
  const url = readAuthority(value);
  return { ...url, local: isLocalHost(url.host) };
}

/** Join an SDK-owned root-relative endpoint to a validated bridge's authority. */
export function resolveBridgeEndpoint(bridge: string, path: string): string {
  const { scheme, host, port } = readAuthority(bridge);
  return `${scheme}://${host}${port === undefined ? "" : `:${port}`}${path}`;
}
