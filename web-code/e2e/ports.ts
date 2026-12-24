// A module of its own because helpers.ts re-exports from doclens-fixture.ts and
// both declare a port. tests/e2e/helpers.ts has the same lines: this package
// installs and runs without the root suite.

// KB_E2E_PORT_OFFSET moves every port this suite listens on, so two runs can
// share a machine. A multiple of 100, because a smaller step can land on another
// fixed port, and below the ephemeral range (from 32768).
export const PORT_OFFSET = Number(process.env.KB_E2E_PORT_OFFSET ?? 0);
if (!(PORT_OFFSET >= 0 && PORT_OFFSET < 28000 && PORT_OFFSET % 100 === 0)) {
  throw new Error("KB_E2E_PORT_OFFSET must be a multiple of 100 below 28000");
}
export const e2ePort = (port: number): number => port + PORT_OFFSET;
