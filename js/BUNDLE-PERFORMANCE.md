# IDKit browser bundle measurements

This change implements the first three upstream steps of the
[IDKit bundle reduction plan](https://ampcode.com/artifacts/idkit-bundle-reduction-plan-fix-upstream-then-bump-in-the-ch-70ce6cfb-4b28-4180-af76-b9c65def5b6f).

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
- Vendor Project Nayuki's MIT-licensed TypeScript QR encoder at the commit
  recorded in its header. Keep medium error correction, styled dots and
  finder patterns. An independent ZXing decoder checks the payload and
  correction level. The encoder can choose a different symbol size and mask.
- Preserve the public package exports, including signing and session helpers.
  The server signer configures secp256k1 when called so client-only ESM
  bundles can discard it. The bridge still uses the shared nullifier parser.
  Package metadata preserves Node and Expo entropy initialization and the
  script-tag global.

## Bundle size

IDKit package files compare production builds at `c8cf471` with the candidate.
Challenge measurements use the challenge page's own production build at
`worldcoin/world-id-aws-waf@0dcf129`, esbuild 0.28.2, and React and React DOM
19.3.1. The baseline uses published IDKit 4.6.0 and server 1.2.0. The candidate
uses locally packed packages. Gzip uses level 9 and Brotli uses quality 11.

| Artifact                              |    Before | Candidate | Change |
| ------------------------------------- | --------: | --------: | -----: |
| Core `dist/index.js`, raw             | 449,760 B | 129,449 B | −71.2% |
| Core `dist/idkit.global.js`, minified | 329,470 B |  70,976 B | −78.5% |
| React `dist/index.js`, raw            |  92,389 B | 126,069 B | +36.5% |
| Challenge `loader.js`, minified       | 631,584 B | 354,152 B | −43.9% |
| Challenge `loader.js`, gzip           | 183,921 B | 108,471 B | −41.0% |
| Challenge `loader.js`, Brotli         | 137,116 B |  92,956 B | −32.2% |

The React file now contains the QR implementation. In the challenge build,
the published QR dependency contributed 20,407 bytes and the React SDK
contributed 42,111 bytes. The candidate combines them in 53,979 bytes. The
server signing entry fell from 12,246 bytes to zero. The shared nullifier
parser still contributes 1,319 bytes.

As a control, building the same challenge with locally packed `c8cf471` SDK
packages produced a 633,077-byte minified loader and a 137,655-byte Brotli
loader. The candidate and this control extracted byte-identical widget CSS.

## Runtime measurements

Chromium 158 ran the published and candidate challenge builds against the same
local start and bridge fixtures on an Apple Silicon Mac. Each cold run used a
fresh browser context, Brotli assets, 4× CPU throttling, 1.6 Mbps download,
0.8 Mbps upload, and 150 ms latency. Medians are from nine runs per build and
viewport after one warm-up, with build order alternated. Readiness means the
styled desktop QR or mobile handoff link was present and usable. These numbers
describe the fixture and throttle profile.

| Metric                                          | Published | Candidate |
| ----------------------------------------------- | --------: | --------: |
| Mobile handoff ready, 390 × 844                 |  1,540 ms |  1,277 ms |
| Desktop QR ready, 1440 × 900                    |  1,521 ms |  1,275 ms |
| Mobile loader response end to script load event |    100 ms |     66 ms |

Node 24.22.2 codec and QR timings are medians from 15 paired batches after
warm-up. The text inputs were roughly 2 KiB JSON payloads with ASCII and
mixed Unicode. QR timings measure symbol generation before React rendering.

| Operation                                   |           Before |      Candidate |
| ------------------------------------------- | ---------------: | -------------: |
| ASCII encode / strict decode                | 16.12 / 35.40 µs | 2.71 / 5.72 µs |
| Mixed Unicode encode / strict decode        | 30.22 / 36.74 µs | 3.53 / 6.24 µs |
| Request QR (41 → 45 modules per side)       |          0.29 ms |        0.79 ms |
| Invite QR (37 → 37 modules per side)        |          0.17 ms |        0.52 ms |
| Long override QR (57 → 61 modules per side) |          0.61 ms |        1.48 ms |

The candidate costs about 0.35–0.87 ms more per QR generation on this machine.
The actual styled desktop QR decoded from Chromium screenshots with both builds.

## Verification and release

Run `pnpm build`, `pnpm test`, `pnpm type-check`, `pnpm test:conformance`,
`pnpm test:packages`, and `pnpm test:portable`. The CI Hermes job also runs
the conformance corpus without host URL or text codec globals. To reproduce
the size comparison, pack the three SDK packages at each revision, install
the tarballs together in an isolated copy of the challenge page, and run its
`packages/page/build.ts` with the root TypeScript config. Record the output
file sizes and compress the same files with the settings above.

Publish the server package before core, then publish React against that core.
After publication the challenge page can pin the new React release and repeat
its flow and live World App checks. The standalone Preact widget is a
follow-up that requires agreement on its public API.
