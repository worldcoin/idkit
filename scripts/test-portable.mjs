import assert from "node:assert/strict";
import { createCipheriv } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { candidatePackages, installConsumer } from "./package-consumer.mjs";
import {
  bridgeUrlCases,
  opaqueRequestId,
  serializedPollingPath,
} from "./bridge-url-fixtures.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const require = createRequire(resolve(root, "js/packages/core/package.json"));
const { build } = require("tsup");
const runtimeRequire = createRequire(
  resolve(root, "tools/runtime/package.json"),
);
const { chromium } = runtimeRequire("playwright");
const { Miniflare } = runtimeRequire("miniflare");
const candidate = candidatePackages();
const consumer = installConsumer(candidate);
const coreDirectory = resolve(consumer, "node_modules/@worldcoin/idkit-core");
const directory = mkdtempSync(join(tmpdir(), "idkit-portable-"));
const config = {
  app_id: "app_staging_test",
  action: "test",
  allow_legacy_proofs: false,
  rp_context: {
    rp_id: "rp_1234567890abcdef",
    nonce: "0x" + "00".repeat(31) + "01",
    created_at: 1,
    expires_at: 2,
    signature: "0x" + "00".repeat(64) + "1b",
  },
};
const check = `
function check(value, message) { if (!value) throw new Error(message); }
async function smoke(IDKit) {
  const config = ${JSON.stringify(config)};
  const request = await IDKit.request(config).preset({type:"ProofOfHuman",signal:"🌍"});
  check(request.connectorURI.startsWith("https://world.org/verify?t=wld"), "connector URI");
  check((await request.pollOnce()).type === "waiting_for_connection", "poll state");
  const invite = await IDKit.requestWithInviteCode(config).preset({type:"ProofOfHuman"});
  check(/&c=[A-Z0-9]{6}&a=app_staging_test$/.test(invite.connectorURI), "invite code");
  check(typeof invite.expiresAt === "number", "invite expiry");
  check(request.getDebugReport().request_payload.proof_request.id.length === 36, "request UUID");
  check(request.getDebugReport().request_payload.package_version === ${JSON.stringify(candidate.manifest.packages.core.version)}, "packed version metadata");
  for (const [bridge_url, app_id, origin] of ${JSON.stringify(bridgeUrlCases)}) {
    const start = bridgeRequests.length;
    const custom = await IDKit.request({...config, bridge_url, app_id}).preset({type:"ProofOfHuman"});
    check((await custom.pollOnce()).type === "waiting_for_connection", "custom bridge poll state");
    const [post, poll] = bridgeRequests.slice(start);
    check(post === origin + "/request", "custom bridge request URL");
    check(poll === origin + ${JSON.stringify(serializedPollingPath)}, "serialized custom bridge poll URL");
  }
  return {ok:true, requests:2, customBridges:${bridgeUrlCases.length}};
}
const bridgeRequests = [];
const fakeFetch = async (url,init) => {
  bridgeRequests.push(url);
  if(init?.method === "POST") {
    const body = JSON.parse(init.body);
    check(typeof body.iv === "string" && typeof body.payload === "string", "encrypted POST");
    const requestId = url === "https://bridge.worldcoin.org/request"
      ? "test-request"
      : ${JSON.stringify(opaqueRequestId)};
    return new Response(JSON.stringify({request_id:body.request_id ?? requestId}));
  }
  return new Response(JSON.stringify({status:"initialized"}));
};
`;
const entry = join(consumer, "portable.ts");
writeFileSync(
  entry,
  `
import { IDKit, configureIDKitRuntime, hashSignal } from "@worldcoin/idkit-core";
import { useIDKitRequest } from "@worldcoin/idkit/hooks";
${check}
export async function run() {
  check(typeof useIDKitRequest === "function", "headless hooks import");
  check(hashSignal("hello") === "0x001c8aff950685c2ed4bc3174f3472287b56d9517b9c948127319a09a7a36dea", "hash vector");
  configureIDKitRuntime({fetch:fakeFetch});
  return smoke(IDKit);
}
export default { async fetch() { return Response.json(await run()); } };
`,
);
// Synthetic response for checking the widget's host-verification gate.
const iv = Buffer.alloc(12);
const cipher = createCipheriv("aes-256-gcm", Buffer.alloc(32, 7), iv);
const proofResponse = {
  id: "test-request",
  version: 1,
  responses: [
    {
      identifier: "proof_of_human",
      issuer_schema_id: 1,
      proof: "01".repeat(160),
      nullifier: `nil_${"00".repeat(31)}01`,
      expires_at_min: 1,
    },
  ],
};
const ciphertext = Buffer.concat([
  cipher.update(JSON.stringify(proofResponse)),
  cipher.final(),
  cipher.getAuthTag(),
]);
const completed = {
  status: "completed",
  response: {
    iv: iv.toString("base64"),
    payload: ciphertext.toString("base64"),
  },
};
const standaloneEntry = join(consumer, "standalone.ts");
writeFileSync(
  standaloneEntry,
  `
import { configureIDKitRuntime } from "@worldcoin/idkit-core";
import { openInviteCodeRequest, openRequest } from "@worldcoin/idkit/standalone";
${check}
export function open(invite, onClose) {
  configureIDKitRuntime({ fetch: (url, init) => {
    check(url.startsWith("https://xn--bcher-kva.example/"), "canonical standalone bridge URL");
    return fakeFetch(url, init);
  }});
  const options = { ...${JSON.stringify(config)}, bridge_url: "HTTPS://bücher.example", preset: { type: "ProofOfHuman" }, onSuccess() {}, onClose };
  const widget = invite ? openInviteCodeRequest(options) : openRequest(options);
  return {
    close: widget.close,
    updateOnClose(onClose) { widget.update({ ...options, onClose }); },
  };
}
export function openCompleted(handleVerify, onSuccess) {
  configureIDKitRuntime({
    getRandomValues: (bytes) => bytes.fill(7),
    fetch: (url, init) => init?.method === "POST"
      ? fakeFetch(url, init)
      : Promise.resolve(Response.json(${JSON.stringify(completed)})),
  });
  return openRequest({
    ...${JSON.stringify(config)},
    preset: { type: "ProofOfHuman" },
    autoClose: false,
    handleVerify,
    onSuccess,
  });
}
`,
);
let browser;
let worker;
try {
  const bundleInputs = new Map();
  await build({
    entry: [entry, standaloneEntry],
    config: false,
    format: ["esm"],
    platform: "browser",
    target: "es2020",
    noExternal: [/.*/],
    outDir: directory,
    dts: false,
    splitting: false,
    treeshake: true,
    silent: true,
    outExtension: () => ({ js: ".js" }),
    esbuildOptions(options) {
      options.metafile = true;
    },
    esbuildPlugins: [
      {
        name: "inspect-browser-inputs",
        setup(builder) {
          builder.onEnd(({ metafile }) => {
            for (const output of Object.values(metafile?.outputs ?? {})) {
              if (output.entryPoint)
                bundleInputs.set(
                  basename(output.entryPoint),
                  Object.keys(output.inputs),
                );
            }
          });
        },
      },
    ],
  });
  for (const name of ["portable.ts", "standalone.ts"]) {
    const inputs = bundleInputs.get(name) ?? [];
    assert(
      inputs.some((path) => path.endsWith("/dist/browser-client.js")) &&
        inputs.every(
          (path) => !/idkit-core\/dist\/(?:index\.js|url\.cjs)$/.test(path),
        ),
      `${name} must use the browser core without the portable parser`,
    );
  }
  const module = readFileSync(join(directory, "portable.js"), "utf8");
  assert.doesNotMatch(
    module,
    /(?:from\s*|require\()["']node:|WebAssembly\.|idkit_wasm/,
  );
  assert.doesNotMatch(
    module,
    /signRequest can only be used in Node\.js environments/,
    "client-only imports must tree-shake the server signer",
  );
  worker = new Miniflare({
    modules: true,
    script: module,
    compatibilityDate: "2025-01-01",
    cf: false,
  });
  assert.deepEqual(
    await (await worker.dispatchFetch("https://idkit.test")).json(),
    { ok: true, requests: 2, customBridges: bridgeUrlCases.length },
  );
  console.log(
    "workerd: browser export + hooks, hashing, bridge, invite PASS (no nodejs_compat)",
  );
  browser = await chromium.launch(
    process.env.PLAYWRIGHT_CHANNEL
      ? { channel: process.env.PLAYWRIGHT_CHANNEL }
      : {},
  );
  const page = await browser.newPage();
  // A local secure origin supplies browser entropy without any external service.
  await page.route("https://idkit.test/**", (route) =>
    route.fulfill({
      status: 200,
      contentType: "text/html",
      body: "<!doctype html><title>IDKit compatibility</title>",
    }),
  );
  await page.goto("https://idkit.test/");
  await page.evaluate(() => {
    globalThis.WebAssembly = undefined;
  });
  const result = await page.evaluate(async (source) => {
    const url = URL.createObjectURL(
      new Blob([source], { type: "text/javascript" }),
    );
    try {
      return await (await import(url)).run();
    } finally {
      URL.revokeObjectURL(url);
    }
  }, module);
  assert.deepEqual(result, {
    ok: true,
    requests: 2,
    customBridges: bridgeUrlCases.length,
  });
  console.log(
    "Chromium: browser ESM + hooks, hashing, bridge, invite PASS (WebAssembly absent)",
  );
  await page.addScriptTag({
    content: `${check}\nglobalThis.fetch = fakeFetch; globalThis.checkIife = smoke;`,
  });
  await page.addScriptTag({
    content: readFileSync(
      resolve(coreDirectory, "dist/idkit.global.js"),
      "utf8",
    ),
  });
  assert.deepEqual(
    await page.evaluate(() => globalThis.checkIife(globalThis.IDKit)),
    { ok: true, requests: 2, customBridges: bridgeUrlCases.length },
  );
  console.log(
    "Chromium: distributed IIFE bridge + invite PASS (WebAssembly absent)",
  );
  const standaloneInputs = bundleInputs.get("standalone.ts");
  assert(
    standaloneInputs.every(
      (path) => !/\/node_modules\/(?:\.pnpm\/)?react(?:-dom)?[@/]/.test(path),
    ),
    "standalone widget must bundle only the Preact renderer",
  );
  const standalone = readFileSync(join(directory, "standalone.js"), "utf8");
  assert.doesNotMatch(
    standalone,
    /(?:from\s*|require\()["']react(?:-dom)?(?:[/"'])/,
  );

  await page.reload();
  await page.evaluate(async (source) => {
    const url = URL.createObjectURL(
      new Blob([source], { type: "text/javascript" }),
    );
    try {
      const api = await import(url);
      globalThis.closedWidgets = 0;
      globalThis.openStandalone = (invite) => {
        globalThis.standaloneWidget = api.open(invite, () => {
          globalThis.closedWidgets++;
        });
      };
      globalThis.openStandalone(false);
      globalThis.openCompletedWidget = () => {
        globalThis.standaloneWidget = api.openCompleted(
          () =>
            new Promise((resolve) => {
              globalThis.finishHostVerification = resolve;
            }),
          (result) => {
            globalThis.standaloneProof = result;
          },
        );
      };
    } finally {
      URL.revokeObjectURL(url);
    }
  }, standalone);

  const host = page.locator("[data-idkit-shadow-host]");
  await host.locator("[data-test-id='qr-code']").first().waitFor();
  await page.evaluate(() => {
    globalThis.standaloneWidget.close();
    globalThis.standaloneWidget.close();
  });
  await host.waitFor({ state: "detached" });
  assert.equal(await page.evaluate(() => globalThis.closedWidgets), 1);

  await page.evaluate(() => globalThis.openStandalone(true));
  const link = host.locator('.idkit-deeplink-btn[href*="&c="]');
  await link.waitFor({ state: "attached" });
  assert.match(
    await link.getAttribute("href"),
    /&c=[A-Z0-9]{6}&a=app_staging_test$/,
  );
  await page.evaluate(() => {
    globalThis.standaloneWidget.updateOnClose(() => {
      globalThis.updatedWidgetClosed = true;
    });
  });
  await host.getByRole("button", { name: "Close" }).click();
  await host.waitFor({ state: "detached" });
  assert.equal(await page.evaluate(() => globalThis.closedWidgets), 1);
  assert.equal(await page.evaluate(() => globalThis.updatedWidgetClosed), true);
  await page.evaluate(() => globalThis.openCompletedWidget());
  await page.waitForFunction(
    () => typeof globalThis.finishHostVerification === "function",
  );
  assert.equal(
    await page.evaluate(() => globalThis.standaloneProof),
    undefined,
  );
  await page.evaluate(() => globalThis.finishHostVerification());
  await page.waitForFunction(() => Boolean(globalThis.standaloneProof));
  assert.equal(
    await page.evaluate(
      () => globalThis.standaloneProof.responses[0].identifier,
    ),
    "proof_of_human",
  );
  await page.evaluate(() => globalThis.standaloneWidget.close());
  await host.waitFor({ state: "detached" });
  console.log(
    "Chromium: packed standalone widget request, invite, update, host verification and close PASS",
  );
} finally {
  await browser?.close();
  await worker?.dispose();
  rmSync(directory, { recursive: true, force: true });
}
