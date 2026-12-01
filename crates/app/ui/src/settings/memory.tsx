// Memory: the budget background tabs are kept within.

import { send } from "../app/bridge";
import { LayersIcon } from "../components/icons";
import { ui } from "../app/store";
import { registerCategory } from "./registry";

/** Smallest memory budget, in MiB; matches `settings::MIN_MEMORY_BUDGET_MB`. */
const MIN_BUDGET_MB = 128;

registerCategory({
  id: "memory",
  title: "Memory",
  description: "How background tabs are kept within a budget.",
  icon: LayersIcon,
  order: 50,
  // The memory budget exists only where the browser can measure and compress memory.
  sections: () =>
    ui.settings.memoryBudgetMb === null
      ? []
      : [
          {
            items: [
              {
                kind: "range",
                id: "memory-budget",
                label: "Memory budget",
                note: "Above it, background tabs are compressed in memory and then unloaded, least recently used first",
                min: MIN_BUDGET_MB,
                max: 8192,
                step: 128,
                format: (mib) => (mib >= 1024 ? `${(mib / 1024).toFixed(1)} GiB` : `${mib} MiB`),
                value: () => ui.settings.memoryBudgetMb ?? 1024,
                set: (mib) => send({ cmd: "set_memory_budget", mib: Math.max(MIN_BUDGET_MB, Math.round(mib)) }),
                reset: () => send({ cmd: "set_memory_budget", mib: null }),
              },
            ],
          },
        ],
});
