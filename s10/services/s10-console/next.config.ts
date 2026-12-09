import { dirname } from "node:path";
import { fileURLToPath } from "node:url";

import type { NextConfig } from "next";

// The app lives inside a larger monorepo; pin the tracing root to this package
// so `next build` emits a flat `.next/standalone/server.js` instead of nesting
// the output under the detected workspace root.
const appDir = dirname(fileURLToPath(import.meta.url));

const nextConfig: NextConfig = {
  output: "standalone",
  outputFileTracingRoot: appDir,
  // The roadmap page reads content/roadmap.md at request time; trace it into
  // the standalone bundle so it survives the Docker copy.
  outputFileTracingIncludes: {
    "/roadmap": ["./content/**/*"],
  },
};

export default nextConfig;
