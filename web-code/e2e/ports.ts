// A module of its own because helpers.ts re-exports from doclens-fixture.ts and
// both declare a port. tests/e2e/helpers.ts has the same two lines: this package
// installs and runs without the root suite.

// KB_E2E_PORT_OFFSET moves every port this suite listens on, so two runs can
// share a machine. Use a multiple of 100: a smaller offset can land on another
// fixed port.
export const PORT_OFFSET = Number(process.env.KB_E2E_PORT_OFFSET ?? 0);
export const e2ePort = (port: number): number => port + PORT_OFFSET;
