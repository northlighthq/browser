// Downloads, a section of General (general.tsx): where downloaded files are saved,
// whether a download that is a program in disguise is marked (a scam protection,
// `set_scam_protection`), and what a page's request for files shows.

import type { FileChooser } from "../bindings/FileChooser";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { SettingsSection } from "./registry";

/** Where downloads go, the mark on programs in disguise, and the upload menu. */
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
      choose: () => send({ cmd: "choose_download_dir" }),
      problem: () => {
        const p = ui.settings.folderProblem;
        return p && p.container === null ? p.message : undefined;
      },
      set: (path) => send({ cmd: "set_download_dir", path }),
    },
    {
      kind: "toggle",
      id: "scam-disguised-downloads",
      label: "Mark downloads that are programs in disguise",
      note: "Judged from the file's name and the site; the file is saved all the same and never opened",
      value: () => ui.settings.scam.disguised_downloads,
      default: () => ui.defaults?.scam.disguised_downloads,
      set: (disguised_downloads) =>
        send({ cmd: "set_scam_protection", scam: { ...ui.settings.scam, disguised_downloads } }),
    },
    {
      kind: "choice",
      id: "file-chooser",
      label: "When a page asks for files",
      layout: "list",
      options: [
        {
          value: "menu",
          label: "Show the upload menu",
          note: "Next to the page's button: a file from your computer, from a link or from your last downloads",
        },
        { value: "system", label: "Open the system's file chooser", note: "At once, as other browsers do" },
      ],
      value: () => ui.settings.fileChooser,
      default: () => ui.defaults?.fileChooser,
      set: (chooser) => send({ cmd: "set_file_chooser", chooser: chooser as FileChooser }),
    },
  ],
});
