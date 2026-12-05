// The card offering to install a copy started from an AppImage, and the sheet asking
// for a restart once a newer version was installed under the running one (ADR 0058).

import { createSignal, Match, Switch } from "solid-js";
import type { UiInstallOffer } from "../bindings/UiInstallOffer";
import type { UiRestart } from "../bindings/UiRestart";
import type { UpdateMode } from "../bindings/UpdateMode";
import { InfoIcon, WarningIcon } from "../components/icons";
import { installation, ModeChoice } from "../settings/installation";
import { SheetHead } from "./prompt";

/** "Install <name>": the update mode, Install and Run without installing. */
export function InstallSheet(props: { offer: UiInstallOffer }) {
  const [mode, setMode] = createSignal<UpdateMode>("silent");
  const [remember, setRemember] = createSignal(false);
  return (
    <section class="sheet prompt install-sheet" role="dialog" aria-label={`Install ${props.offer.name}`}>
      <span class="grabber" aria-hidden="true" />
      <Switch>
        <Match when={props.offer.step === "offered" || props.offer.step === "installing"}>
          <SheetHead icon={<InfoIcon size={18} />} title={`Install ${props.offer.name}`} sub="Recommended" />
          <p class="prompt-message">
            Installed, the browser keeps its sandbox on every system and receives security fixes. Installing asks for the
            administrator's password. It checks this file's signature with the key the file itself carries, so it is only
            as trustworthy as where you downloaded it; the project publishes signatures and fingerprints to compare.
          </p>
          <ModeChoice name="install-mode" mode={mode()} disabled={props.offer.step === "installing"} onChange={setMode} />
          <label class="prompt-remember">
            <input type="checkbox" checked={remember()} onChange={(e) => setRemember(e.currentTarget.checked)} />
            Do not offer again for this copy
          </label>
          <div class="prompt-actions">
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
          </div>
        </Match>
        <Match when={props.offer.step === "installed"}>
          <SheetHead icon={<InfoIcon size={18} />} title={`${props.offer.name} is installed`} />
          <p class="prompt-message">
            It is in your applications menu. The installed copy has a profile of its own; this copy's tabs and settings
            stay with this file.
          </p>
          <div class="prompt-actions">
            <button class="button" onClick={() => installation({ do: "run_portable", remember: true })}>
              Keep using this copy
            </button>
            <button class="button primary" onClick={() => installation({ do: "open_installed" })}>
              Open the installed copy
            </button>
          </div>
        </Match>
        <Match when={props.offer.step === "failed"}>
          <SheetHead icon={<WarningIcon size={18} />} danger title="Not installed" />
          <p class="prompt-message">{props.offer.error}</p>
          <div class="prompt-actions">
            <button class="button" onClick={() => installation({ do: "run_portable", remember: false })}>
              Run without installing
            </button>
            <button class="button primary" onClick={() => installation({ do: "install", mode: mode() })}>
              Try again
            </button>
          </div>
        </Match>
      </Switch>
    </section>
  );
}

/** A newer version was installed under the running one. */
export function RestartSheet(props: { restart: UiRestart }) {
  return (
    <section class="sheet prompt notice restart-sheet" role="status">
      <span class="grabber" aria-hidden="true" />
      <SheetHead
        icon={<InfoIcon size={18} />}
        title="Restart to update"
        sub={props.restart.version ? `Version ${props.restart.version} is installed` : ""}
      />
      <p class="prompt-message">A newer version was installed. Restart the browser to use it; your tabs are kept.</p>
      <div class="prompt-actions">
        <button class="button primary" onClick={() => installation({ do: "restart" })}>
          Restart
        </button>
      </div>
    </section>
  );
}
