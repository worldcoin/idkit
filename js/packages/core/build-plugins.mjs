import { basename, resolve } from "node:path";

/** Redirect an internal module at build time without changing public imports. */
export function redirectCoreModule(source, target, external = false) {
  const stem = basename(source, ".ts");
  return {
    name: `idkit-core-${stem}`,
    setup(build) {
      build.onResolve({ filter: new RegExp(`/${stem}(?:\\.ts)?$`) }, (args) => {
        const path = resolve(args.resolveDir, args.path);
        if (path === source || `${path}.ts` === source)
          return { path: target, external };
      });
    },
  };
}

/**
 * whatwg-url 14.2's parser is JS, but its encoding leaf constructs host codecs.
 * Substitute only that leaf with the SDK's portable, standards-tested UTF-8
 * implementation when bundling. No consumer aliases or global patches are needed.
 * Keep the parser pinned and validate this substitution in the Hermes artifact test.
 */
export function portableUrlPlugin(encodingModule) {
  return {
    name: "idkit-portable-url-encoding",
    setup(build) {
      build.onResolve({ filter: /^\.\/encoding(?:\.js)?$/ }, (args) => {
        if (
          args.importer
            .replaceAll("\\", "/")
            .includes("/node_modules/whatwg-url/lib/")
        )
          return { path: encodingModule };
      });
    },
  };
}
