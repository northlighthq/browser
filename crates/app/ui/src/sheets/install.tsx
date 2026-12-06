// The card offering to install a copy started from an AppImage, and the notice asking
// for a restart once a newer version was installed under the running one (ADR 0058).
// Both wait in the notice tray (`notices::arrange`, kinds `install_offer` and
// `restart_update`).

import { createSignal, Match, Switch } from "solid-js";
import type { UiInstallOffer } from "../bindings/UiInstallOffer";
import type { UiRestart } from "../bindings/UiRestart";
import type { UpdateMode } from "../bindings/UpdateMode";
import { InfoIcon, SparkleIcon, WarningIcon } from "../components/icons";
import { NoticeActions, NoticeCard, NoticeHead, NoticeText } from "../notices/card";
import { installation, ModeChoice } from "../settings/installation";

/** "Install <name>": the update mode, Install and Run without installing. */
export function InstallSheet(props: { offer: UiInstallOffer; more?: number | undefined }) {
  const [mode, setMode] = createSignal<UpdateMode>("silent");
  const [remember, setRemember] = createSignal(false);
  return (
    <NoticeCard
      class="install-sheet"
      tone={props.offer.step === "failed" ? "danger" : "accent"}
      role="dialog"
      label={`Install ${props.offer.name}`}
    >
      <Switch>
        <Match when={props.offer.step === "offered" || props.offer.step === "installing"}>
          <NoticeHead icon={<InfoIcon size={16} />} tone="accent" title={`Install ${props.offer.name}`} sub="Recommended" />
          <NoticeText>
            Installed, the browser keeps its sandbox on every system and receives security fixes. Installing asks for the
            administrator's password. It checks this file's signature with the key the file itself carries, so it is only
            as trustworthy as where you downloaded it; the project publishes signatures and fingerprints to compare.
          </NoticeText>
          <ModeChoice name="install-mode" mode={mode()} disabled={props.offer.step === "installing"} onChange={setMode} />
          <label class="notice-remember">
            <span>Do not offer again for this copy</span>
            <input type="checkbox" class="switch-input" checked={remember()} onChange={(e) => setRemember(e.currentTarget.checked)} />
          </label>
          <NoticeActions more={props.more}>
            <button
              class="button"
              disabled={props.offer.step === "installing"}
              onClick={() => installation({ do: "run_portable", remember: remember() })}
            >
              Run without installing
            </button>
            <button
              class="button primary"
              disabled={props.offer.step === "installing"}
              onClick={() => installation({ do: "install", mode: mode() })}
            >
              {props.offer.step === "installing" ? "Installing…" : "Install"}
            </button>
          </NoticeActions>
        </Match>
        <Match when={props.offer.step === "installed"}>
          <NoticeHead icon={<InfoIcon size={16} />} tone="accent" title={`${props.offer.name} is installed`} />
          <NoticeText>
            It is in your applications menu. The installed copy has a profile of its own; this copy's tabs and settings
            stay with this file.
          </NoticeText>
          <NoticeActions more={props.more}>
            <button class="button" onClick={() => installation({ do: "run_portable", remember: true })}>
              Keep using this copy
            </button>
            <button class="button primary" onClick={() => installation({ do: "open_installed" })}>
              Open the installed copy
            </button>
          </NoticeActions>
        </Match>
        <Match when={props.offer.step === "failed"}>
          <NoticeHead icon={<WarningIcon size={16} />} tone="danger" title="Not installed" />
          <NoticeText error>{props.offer.error}</NoticeText>
          <NoticeActions more={props.more}>
            <button class="button" onClick={() => installation({ do: "run_portable", remember: false })}>
              Run without installing
            </button>
            <button class="button primary" onClick={() => installation({ do: "install", mode: mode() })}>
              Try again
            </button>
          </NoticeActions>
        </Match>
      </Switch>
    </NoticeCard>
  );
}

/** A newer version was installed under the running one. */
export function RestartSheet(props: { restart: UiRestart; more?: number | undefined }) {
  const later = () => installation({ do: "restart_later" });
  return (
    <NoticeCard class="restart-sheet" tone="accent" role="status" label="Restart to update" onEscape={later}>
      <NoticeHead
        icon={<SparkleIcon size={16} />}
        tone="accent"
        title="Restart to update"
        sub={props.restart.version ? `Version ${props.restart.version} is installed` : undefined}
        onClose={later}
        closeLabel="Later"
      />
      <NoticeText>A newer version was installed. Restart the browser to use it; your tabs are kept.</NoticeText>
      <NoticeActions more={props.more}>
        <button class="button primary" onClick={() => installation({ do: "restart" })}>
          Restart
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}
