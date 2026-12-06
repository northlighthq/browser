// Security: lists of malicious sites and the protections against scams (see
// docs/privacy.md and docs/security/claims.md). The threat lists are filter lists, so
// their state comes from blocking.tsx.

import type { ScamChoices } from "../bindings/ScamChoices";
import { send } from "../app/bridge";
import { WarningIcon } from "../components/icons";
import { ui } from "../app/store";
import { listToggle } from "./blocking";
import { registerCategory } from "./registry";

/** Changes one scam protection; the browser gets them all at once. */
const setScam = (change: Partial<ScamChoices>) => send({ cmd: "set_scam_protection", scam: { ...ui.settings.scam, ...change } });

const threatLists = () => ui.settings.filters.lists.filter((entry) => entry.threat);

registerCategory({
  id: "security",
  title: "Security",
  description: "Malicious sites and scams.",
  icon: () => <WarningIcon />,
  order: 35,
  sections: () => [
    {
      title: "Malicious sites",
      items: [
        ...threatLists().map((entry) => listToggle(entry)),
        {
          kind: "custom",
          id: "safe-browsing",
          label: "Safe Browsing",
          note: "Not available",
          keywords: "google phishing malware",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">Safe Browsing is not available</span>
                <span class="setting-note">Google refuses its updates in this browser; the lists above block some malicious sites</span>
              </span>
            </div>
          ),
        },
      ],
      // Each list's source and terms, which its licence asks to name.
      footer: threatLists()
        .filter((entry) => entry.terms)
        .map((entry) => `${entry.name}: ${entry.terms}.`)
        .join(" "),
    },
    {
      title: "Scam protection",
      items: [
        {
          kind: "toggle",
          id: "scam-clipboard-commands",
          label: "Remove commands that pages copy to run",
          note: "Only commands that hide what they do; the sidebar says what was removed",
          keywords: "clipboard clickfix powershell paste",
          value: () => ui.settings.scam.clipboard_commands,
          default: () => ui.defaults?.scam.clipboard_commands,
          set: (clipboard_commands) => setScam({ clipboard_commands }),
        },
        {
          kind: "toggle",
          id: "scam-lookalikes",
          label: "Warn about addresses that imitate sites you use",
          note: "Compared with your bookmarks, saved passwords and this session's history; nothing is sent",
          keywords: "phishing lookalike homograph",
          value: () => ui.settings.scam.lookalikes,
          default: () => ui.defaults?.scam.lookalikes,
          set: (lookalikes) => setScam({ lookalikes }),
        },
        {
          kind: "toggle",
          id: "scam-dialog-floods",
          label: "Stop pages that flood you with dialogs",
          note: "After 3 dialogs in 10 seconds, or a request you refused asked again in the tab",
          keywords: "alert popup",
          value: () => ui.settings.scam.dialog_floods,
          default: () => ui.defaults?.scam.dialog_floods,
          set: (dialog_floods) => setScam({ dialog_floods }),
        },
      ],
    },
  ],
});
