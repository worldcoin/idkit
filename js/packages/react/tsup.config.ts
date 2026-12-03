import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { defineConfig, type Options } from "tsup";

const preactLicense = join(
  dirname(createRequire(import.meta.url).resolve("preact/package.json")),
  "LICENSE",
);

const common: Options = {
  format: ["esm", "cjs"],
  dts: true,
  splitting: false,
  sourcemap: true,
  treeshake: true,
  loader: {
    ".css": "text",
    ".svg": "dataurl",
  },
  outDir: "dist",
};

const reactEntries = [
  "index",
  "signing",
  "hashing",
  "session",
  "hooks",
  "expo",
  "nullifier",
];

export default defineConfig((options) => [
  {
    ...common,
    entry: reactEntries.map((name) => `src/${name}.ts`),
    clean: options.watch ? false : reactEntries.map((name) => `${name}.*`),
    external: ["react", "react-dom"],
  },
  {
    ...common,
    entry: ["src/standalone.tsx"],
    clean: options.watch ? false : ["standalone.*"],
    platform: "browser",
    banner: {
      js: `/*! Preact\n${readFileSync(preactLicense, "utf8")}*/`,
    },
    noExternal: [/^(react|react-dom|preact)(\/|$)/, /^@worldcoin\/idkit-core$/],
    esbuildPlugins: [
      {
        name: "idkit-standalone-browser-core",
        setup(build) {
          build.onResolve({ filter: /^@worldcoin\/idkit-core$/ }, () => ({
            path: "@worldcoin/idkit-core/browser",
            external: true,
          }));
        },
      },
    ],
    esbuildOptions(options) {
      options.alias = {
        react: "preact/compat",
        "react-dom": "preact/compat",
      };
    },
  },
]);
