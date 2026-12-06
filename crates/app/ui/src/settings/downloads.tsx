// Downloads, a section of General (general.tsx): where downloaded files are saved, and
// whether a download that is a program in disguise is marked (a scam protection,
// `set_scam_protection`).

import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { SettingsSection } from "./registry";

/** Where downloads go, and the mark on programs in disguise. */
export const downloadsSection = (): SettingsSection => ({
  title: "Downloads",
  items: [
    {
      kind: "folder",
      id: "download-dir",
      label: "Download folder",
      note: () => (ui.settings.customDownloadDir ? "Chosen here" : "The system's download folder"),
      value: () => ui.settings.downloadDir,
      chosen: () => ui.settings.customDownloadDir,
      set: (path) => send({ cmd: "set_download_dir", path }),
    },
    {
      kind: "toggle",
      id: "scam-disguised-downloads",
      label: "Mark downloads that are programs in disguise",
      note: "Judged from the file's name and the site; the file is saved all the same and never opened",
      value: () => ui.settings.scam.disguised_downloads,
      set: (disguised_downloads) =>
        send({ cmd: "set_scam_protection", scam: { ...ui.settings.scam, disguised_downloads } }),
    },
  ],
});
