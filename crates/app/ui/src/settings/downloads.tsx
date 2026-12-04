// Downloads: where downloaded files are saved, and whether a download that is a program
// in disguise is marked (a scam protection, `set_scam_protection`).

import { send } from "../app/bridge";
import { DownloadIcon } from "../components/icons";
import { ui } from "../app/store";
import { registerCategory } from "./registry";

registerCategory({
  id: "downloads",
  title: "Downloads",
  icon: DownloadIcon,
  order: 47,
  sections: () => [
    {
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
    },
  ],
});
