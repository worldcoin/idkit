import type { parseUrl as parsePortableUrl } from "./url";

const specialProtocols = new Set([
  "ftp:",
  "file:",
  "http:",
  "https:",
  "ws:",
  "wss:",
]);

/** The standalone browser entry can use the host's WHATWG URL implementation. */
export const parseUrl: typeof parsePortableUrl = (value) => {
  const { protocol, hostname, port, pathname, href } = new URL(value);
  return {
    protocol,
    hostname,
    hostKind: !hostname
      ? "none"
      : hostname.startsWith("[")
        ? "ipv6"
        : specialProtocols.has(protocol) && /^\d+(?:\.\d+){3}$/.test(hostname)
          ? "ipv4"
          : "domain",
    port,
    pathname,
    href,
    hasQuery: href.split("#", 1)[0].includes("?"),
    hasFragment: href.includes("#"),
  };
};

export function resolveBridgeEndpoint(bridge: string, path: string): string {
  return new URL(path, bridge).href;
}
