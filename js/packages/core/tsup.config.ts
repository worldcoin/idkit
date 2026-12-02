import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { portableUrlPlugin, redirectCoreModule } from "./build-plugins.mjs";
import { defineConfig } from "tsup";

const cryptoDependencies = ["@noble/hashes", "@noble/ciphers", "@scure/base"];
const urlDependencies = ["whatwg-url", "tr46", "punycode"];

const resolveDependency = createRequire(resolve("package.json")).resolve;
const whatwgManifest = resolveDependency("whatwg-url/package.json");
const tr46Manifest = createRequire(whatwgManifest).resolve("tr46/package.json");
const punycodeManifest = createRequire(tr46Manifest).resolve(
  "punycode/package.json",
);
const urlLicenses = [
  ["whatwg-url", whatwgManifest, "LICENSE.txt"],
  ["tr46", tr46Manifest, "LICENSE.md"],
  ["punycode", punycodeManifest, "LICENSE-MIT.txt"],
]
  .map(
    ([name, manifest, license]) =>
      `${name}\n${readFileSync(resolve(dirname(manifest), license), "utf8").trim()}`,
  )
  .join("\n\n");

const urlCodec = portableUrlPlugin(resolve("src/lib/url-encoding.ts"));
const runtime = redirectCoreModule(
  resolve("src/lib/runtime.ts"),
  "./runtime.cjs",
  true,
);
const portableUrl = redirectCoreModule(
  resolve("src/lib/url.ts"),
  "./url.cjs",
  true,
);
const browserUrl = redirectCoreModule(
  resolve("src/lib/url.ts"),
  resolve("src/lib/url-browser.ts"),
);

export default defineConfig([
  {
    entry: [
      "src/index.ts",
      "src/signing.ts",
      "src/hashing.ts",
      "src/session.ts",
      "src/expo.ts",
      "src/nullifier.ts",
    ],
    format: ["esm", "cjs"],
    platform: "browser",
    target: "es2020",
    noExternal: cryptoDependencies,
    external: ["expo-crypto"],
    esbuildPlugins: [portableUrl, runtime],
    dts: true,
    splitting: false,
    sourcemap: false,
    // Separate entry builds run concurrently. Each cleans only its own outputs.
    clean: [
      "index.*",
      "signing.*",
      "hashing.*",
      "session.*",
      "expo.*",
      "nullifier.*",
      "*.wasm",
      "idkit_wasm*",
    ],
    treeshake: true,
    outDir: "dist",
  },
  {
    entry: ["src/node.ts"],
    clean: ["node.*"],
    format: ["esm", "cjs"],
    platform: "browser",
    external: ["node:crypto"],
    target: "es2020",
    noExternal: cryptoDependencies,
    esbuildPlugins: [portableUrl, runtime],
    dts: false,
    splitting: false,
    sourcemap: false,
    treeshake: true,
    outDir: "dist",
  },
  {
    entry: { "browser-client": "src/index.ts" },
    clean: ["browser-client.*"],
    format: ["esm", "cjs"],
    platform: "browser",
    target: "es2020",
    noExternal: cryptoDependencies,
    esbuildPlugins: [browserUrl, runtime],
    dts: false,
    splitting: false,
    sourcemap: false,
    treeshake: true,
    outDir: "dist",
  },
  {
    // A CJS leaf has one module instance under both import() and require().
    // Portable bundlers can inline it; the separate IIFE keeps its own runtime.
    entry: { runtime: "src/lib/runtime.ts" },
    clean: ["runtime.*"],
    format: ["cjs"],
    platform: "browser",
    target: "es2020",
    dts: false,
    splitting: false,
    sourcemap: false,
    treeshake: true,
    outDir: "dist",
    outExtension: () => ({ js: ".cjs" }),
  },
  {
    // Share the pinned parser across portable, Node and Expo entry points.
    entry: { url: "src/lib/url.ts" },
    clean: ["url.*"],
    format: ["cjs"],
    platform: "browser",
    target: "es2020",
    noExternal: urlDependencies,
    banner: { js: `/*!\n${urlLicenses}\n*/` },
    esbuildPlugins: [urlCodec],
    dts: false,
    splitting: false,
    sourcemap: false,
    treeshake: true,
    outDir: "dist",
  },
  {
    entry: { idkit: "src/browser.ts" },
    clean: ["idkit.global.*"],
    format: ["iife"],
    globalName: "IDKitBundle",
    platform: "browser",
    target: "es2020",
    noExternal: cryptoDependencies,
    esbuildPlugins: [browserUrl],
    dts: false,
    splitting: false,
    sourcemap: false,
    treeshake: true,
    minify: true,
    outDir: "dist",
    outExtension: () => ({ js: ".global.js" }),
  },
]);
