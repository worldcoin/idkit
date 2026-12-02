# IDKit browser bundle measurements

## Decisions

- Validate the bridge authority and join SDK-owned endpoints without relying on
  host URL globals. The default bridge and conventional HTTPS custom origins
  keep working. The JavaScript SDK rejects ambiguous syntax such as credentials,
  uppercase schemes, Unicode hostnames, trailing dots, and noncanonical IPv4.
  Use an ASCII (Punycode) hostname for IDNs. Staging apps retain the ability to
  use local bridges over HTTP and non-default ports. The differential tests
  explicitly identify URL forms intentionally rejected by JavaScript that Rust
  still accepts.
- Use one portable UTF-8 decoder with strict and replacement modes. Encrypted
  protocol JSON rejects malformed UTF-8. Diagnostics and bridge response
  processing retain their existing replacement behavior. The encoder uses
  Unicode scalar replacement for unpaired UTF-16 surrogates.
- Pin the zero-dependency, MIT-licensed Lean QR 2.7.4. Keep medium error
  correction, styled dots and finder patterns. An independent ZXing decoder
  checks the payload and correction level. The encoder can choose a different
  mask. Lean QR matched the original symbol dimensions for the three tested
  connector payloads.
- Preserve the public package exports, including signing and session helpers.
  The server signer configures secp256k1 when called so client-only ESM
  bundles can discard it. The bridge still uses the shared nullifier parser.
  Package metadata preserves Node and Expo entropy initialization and the
  script-tag global.

- Add a standalone entry that builds the shared request, invite-code and
  session widgets against Preact. The React entry uses the host app's React
  runtime.

## Browser bundles

Each fixture exports SDK APIs and bundles their dependencies using esbuild
0.28.2. The fixtures include the widget's inline styles and the QR encoder.
The baseline installs published IDKit and core 4.6.0 and server 1.2.0. The
candidate installs locally packed SDK packages. Gzip uses level 9. Brotli
uses quality 11.

### Complete widget bundle

Each complete bundle includes the request, invite-code, and session
widgets, their public helpers, inline styles, the QR encoder, and the rendering
runtime. The React builds include React and React DOM 19.3.1. The standalone
build includes Preact. Both baselines use the same esbuild settings and
include no host application code.

| Encoding | Published React | Updated React | Standalone Preact | Reduction vs. published |
| -------- | --------------: | ------------: | ----------------: | ----------------------: |
| Minified |       630.9 KiB |     355.2 KiB |     **153.8 KiB** |               **75.6%** |
| Gzip     |       181.5 KiB |     107.1 KiB |      **47.4 KiB** |               **73.9%** |
| Brotli   |       135.6 KiB |      92.2 KiB |      **40.9 KiB** |               **69.8%** |

### Other integration sizes

| Browser bundle                                       | Published minified | Candidate minified | Candidate gzip | Candidate Brotli |
| ---------------------------------------------------- | -----------------: | -----------------: | -------------: | ---------------: |
| Core script-tag client                               |          328,456 B |           70,976 B |       23,122 B |         20,267 B |
| React request widget, app supplies React             |          413,833 B |          131,685 B |       39,812 B |         34,560 B |
| All three React widgets, app supplies React          |          420,655 B |          138,593 B |       40,975 B |         35,468 B |
| React request widget with React and React DOM 19.3.1 |          638,718 B |          356,359 B |      108,514 B |         93,516 B |
| Standalone request widget with Preact                |                  — |          150,427 B |       47,396 B |         41,054 B |

The complete standalone entry exposes the request, invite-code and session
widgets and their public helpers. The React entry uses the rendering runtime
provided by the host. Each app's imports and bundler determine which SDK
exports it ships. The compressed columns show payload sizes when a host
serves the asset with the corresponding HTTP content encoding.

### Reproducing the comparison

Pack the three workspace packages and install them together in an isolated
consumer. Use npm releases for the published baseline and tarball overrides
for the candidate. Bundle each fixture as a minified browser ESM file with
esbuild 0.28.2, production React settings, and targets ES2022, Chrome 110,
Firefox 110, and Safari 16. Keep license comments at the end of the bundle.

- The request fixtures export the request widget or `openRequest`, plus
  `any`, `CredentialRequest`, and `IDKitErrorCodes`.
- The complete React widget fixture exports the three widgets and
  `all`, `any`, `CredentialRequest`, `enumerate`, and `IDKitErrorCodes`.
  Externalize React and React DOM for a host that already loads them.
  Include `createRoot` from `react-dom/client` and bundle both packages
  to measure the complete or request-only React widget with its runtime.
- The complete standalone fixture exports everything from
  `@worldcoin/idkit/standalone` and bundles all its dependencies.
- Measure the distributed `dist/idkit.global.js` directly for the core
  script-tag entry.

### npm package archives

These are the compressed files downloaded for the three SDK packages during
installation. The browser bundles above measure the JavaScript shipped by a
widget integration.

| npm tarball               | Published | Candidate |
| ------------------------- | --------: | --------: |
| `@worldcoin/idkit`        | 137,983 B | 368,327 B |
| `@worldcoin/idkit-core`   | 737,422 B | 241,408 B |
| `@worldcoin/idkit-server` |  52,800 B |  53,610 B |
| Combined                  | 928,205 B | 663,345 B |

## Codec and QR performance

Node 24.22.2 codec timings are medians from 15 paired batches after warm-up.
The text inputs were roughly 2 KiB JSON payloads with ASCII and mixed Unicode.
QR timings measure symbol generation ahead of widget rendering.

| Operation                              |           Before |      Candidate |
| -------------------------------------- | ---------------: | -------------: |
| ASCII encode / strict decode           | 16.12 / 35.40 µs | 2.71 / 5.72 µs |
| Mixed Unicode encode / strict decode   | 30.22 / 36.74 µs | 3.53 / 6.24 µs |
| Request QR (41 modules per side)       |         0.268 ms |       0.195 ms |
| Invite QR (37 modules per side)        |         0.154 ms |       0.146 ms |
| Long override QR (57 modules per side) |         0.571 ms |       0.433 ms |

QR results are medians of 11 alternated batches of 100 calls per connector
after warm-up. Lean QR encoded these fixtures 5–27% faster than the original.

## Verification and release

Run `pnpm build`, `pnpm test`, `pnpm type-check`, `pnpm test:conformance`,
`pnpm test:packages`, and `pnpm test:portable`. The packed browser test covers
request and invite startup, option updates, host verification before success,
and dismissal. The QR tests independently decode the rendered module grid and
check medium error correction. The CI Hermes job runs the conformance corpus
with host URL and text codec globals absent.

Publish the server package before core, then publish the React package with
its React and standalone browser entries.
