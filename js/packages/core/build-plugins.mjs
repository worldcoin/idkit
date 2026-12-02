import { resolve } from "node:path";

/** Keep configuration state shared by ESM, CommonJS and Node package entries. */
export function sharedRuntimePlugin(runtimeModule) {
  return {
    name: "idkit-shared-runtime",
    setup(build) {
      build.onResolve({ filter: /\/runtime(?:\.ts)?$/ }, (args) => {
        const path = resolve(args.resolveDir, args.path);
        if (path === runtimeModule || `${path}.ts` === runtimeModule)
          return { path: "./runtime.cjs", external: true };
      });
    },
  };
}
