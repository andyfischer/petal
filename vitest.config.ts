import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["test/vitest/**/*.test.ts"],
    testTimeout: 30000,
    // Two workers keep the suite at about 200% CPU. Each test file runs in
    // one worker, and a worker waits on the `petal` process it starts.
    // PETAL_VITEST_WORKERS overrides the limit.
    maxWorkers: Number(process.env.PETAL_VITEST_WORKERS) || 2,
    minWorkers: 1,
    // Concurrent tests each start a `petal` process, so run one at a time
    // in each worker.
    maxConcurrency: 1,
    globalSetup: ["test/vitest/global-setup.ts"],
    setupFiles: ["test/vitest/setup-yield.ts"],
  },
});
