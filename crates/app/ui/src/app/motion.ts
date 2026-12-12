// The browser's motion durations and curve for the animations scripts run (Web
// Animations API) and the timers that wait for a CSS animation to end. They are the
// steps of styles/tokens.css (`--motion-*`, `--spring`); test/motion.test.ts checks that
// both say the same.

/** Durations in ms, from the shortest step to the longest. */
export const MOTION = {
  instant: 80,
  fast: 120,
  exit: 140,
  enter: 180,
  slow: 240,
  /** The sidebar changing width, with the pages beside it (`developer::dock::SIDEBAR_MS`). */
  sidebar: 260,
} as const;

/** The browser's curve (`--spring`): fast out, gentle settle, no overshoot. */
export const SPRING = "cubic-bezier(0.2, 0, 0, 1)";
