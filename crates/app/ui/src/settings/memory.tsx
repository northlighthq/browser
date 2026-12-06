// Memory, a section of General (general.tsx): the budget background tabs are kept
// within.

import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { SettingsSection } from "./registry";

/** Smallest memory budget, in MiB; matches `settings::MIN_MEMORY_BUDGET_MB`. */
const MIN_BUDGET_MB = 128;

/**
 * The memory budget, which exists only where the browser can measure and compress
 * memory: elsewhere no section.
 */
export const memorySections = (): SettingsSection[] =>
  ui.settings.memoryBudgetMb === null
    ? []
    : [
        {
          title: "Memory",
          items: [
            {
              kind: "range",
              id: "memory-budget",
              label: "Memory budget",
              note: "Above it, background tabs are compressed in memory, then unloaded, least recently used first",
              keywords: "ram tabs discard freeze unload",
              min: MIN_BUDGET_MB,
              max: 8192,
              step: 128,
              format: (mib) => (mib >= 1024 ? `${(mib / 1024).toFixed(1)} GiB` : `${mib} MiB`),
              value: () => ui.settings.memoryBudgetMb ?? 1024,
              default: () => ui.defaults?.memoryBudgetMb ?? undefined,
              set: (mib) => send({ cmd: "set_memory_budget", mib: Math.max(MIN_BUDGET_MB, Math.round(mib)) }),
              reset: () => send({ cmd: "set_memory_budget", mib: null }),
            },
          ],
        },
      ];
