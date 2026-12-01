// Downloads: where downloaded files are saved.

import { send } from "../app/bridge";
import { DownloadIcon } from "../components/icons";
import { ui } from "../app/store";
import { registerCategory } from "./registry";

registerCategory({
  id: "downloads",
  title: "Downloads",
  description: "Where downloaded files are saved.",
  icon: DownloadIcon,
  order: 30,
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
      ],
    },
  ],
});
