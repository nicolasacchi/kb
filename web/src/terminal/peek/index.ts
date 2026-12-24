// TERMUI — the peek card's public face: a trigger hook for rows, tabs and rail
// marks, and the one host the app shell mounts. Everything else in this
// directory is private to the feature.

export { usePeekTrigger, type PeekTriggerProps } from "./usePeekTrigger";
export { PeekHost } from "./PeekHost";
export type { PeekSide } from "./peekControl";
