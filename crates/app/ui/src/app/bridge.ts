// The UI page's only channel to the browser: CEF's message router (`cefQuery`), which
// the browser injects into this page and never into web content.

import type { Command } from "../bindings/Command";
import type { UiBackupCode } from "../bindings/UiBackupCode";
import type { UiDiagnostics } from "../bindings/UiDiagnostics";
import type { UiCopy } from "../bindings/UiCopy";
import type { UiHistory } from "../bindings/UiHistory";
import type { UiRemoteTabs } from "../bindings/UiRemoteTabs";
import type { UiBookmarks } from "../bindings/UiBookmarks";
import type { UiFavicons } from "../bindings/UiFavicons";
import type { UiPasswordCard } from "../bindings/UiPasswordCard";
import type { UiUploadMenu } from "../bindings/UiUploadMenu";
import type { UiPerform } from "../bindings/UiPerform";
import type { UiRevealed } from "../bindings/UiRevealed";
import type { UiSiteCard } from "../bindings/UiSiteCard";
import type { UiPluginMenu } from "../bindings/UiPluginMenu";
import type { UiPluginModal } from "../bindings/UiPluginModal";
import type { UiPluginTree } from "../bindings/UiPluginTree";
import type { UiState } from "../bindings/UiState";
import type { UiStatus } from "../bindings/UiStatus";
import type { UiPlugins } from "../bindings/UiPlugins";
import type { Region } from "../bindings/Region";
import type { UiImport } from "../bindings/UiImport";
import type { SearchCard } from "../layout/searchcard";
import type { UiSites } from "../bindings/UiSites";
import type { UiSurface } from "../bindings/UiSurface";

/** Messages the browser pushes through the subscription. */
export type UiMessage = UiState | UiBookmarks | { type: "bookmark-card"; url: string } | UiFavicons | UiStatus | UiSurface | UiPerform | UiCopy | UiHistory | UiRemoteTabs | UiSiteCard | UiPluginTree | UiPluginModal | UiPluginMenu | { type: "plugin_modal_closed"; token: number } | { type: "foreign_drag"; ids: number[] | null } | UiPasswordCard | UiUploadMenu | UiRevealed | UiBackupCode | UiDiagnostics | UiPlugins | UiImport | UiSites | { type: "settingsCategory"; id: string } | { type: "focus-address-bar" } | { type: "focus-find" } | { type: "escape" } | { type: "regions"; forward: boolean; interface: boolean } | { type: "focus-region"; region: Region } | { type: "caret-ask" } | { type: "hints-collect" } | { type: "hints-show"; labels: string[]; total: number; newTab: boolean } | { type: "hints-filter"; typed: string; left: number } | { type: "hints-activate"; index: number } | { type: "hints-end" } | { type: "hints-none" } | { type: "vim-insert"; on: boolean } | { type: "search_card"; card: SearchCard | null };

interface QueryOptions {
  request: string;
  persistent?: boolean;
  onSuccess: (response: string) => void;
  onFailure: (code: number, message: string) => void;
}

declare global {
  interface Window {
    cefQuery(options: QueryOptions): number;
  }
}

export function send(command: Command): void {
  window.cefQuery({
    request: JSON.stringify(command),
    onSuccess: () => {},
    onFailure: (code, message) => console.error(`command failed (${code}): ${message}`),
  });
}

/** Sends a command; resolves once the browser accepted it, rejects with its reason when it refused. */
export function ask(command: Command): Promise<void> {
  return new Promise((resolve, reject) => {
    window.cefQuery({
      request: JSON.stringify(command),
      onSuccess: () => resolve(),
      onFailure: (_code, message) => reject(new Error(message)),
    });
  });
}

/** Receives every message the browser pushes, starting with the current state. */
export function subscribe(onMessage: (message: UiMessage) => void): void {
  const command: Command = { cmd: "subscribe" };
  window.cefQuery({
    request: JSON.stringify(command),
    persistent: true,
    onSuccess: (response) => onMessage(JSON.parse(response) as UiMessage),
    onFailure: (code, message) => console.error(`subscription failed (${code}): ${message}`),
  });
}
