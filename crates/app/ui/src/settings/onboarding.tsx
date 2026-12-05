// The first-run flow: shown once, over the whole window, on a new profile (the browser
// opens the settings for it and records it as done when they close, see `show_settings`
// in shell/preferences.rs). One screen per step; every step is made of the settings'
// own items (registry.ts), so it changes exactly what the settings change, and each can
// be done later there. "Skip" ends it at once. Nothing is reported about it, not even
// whether it was skipped.

import { createMemo, createSignal, For, Show, type JSX } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { CheckIcon, ChipIcon, KeyIcon, TokenIcon } from "../components/icons";
import { Item } from "./items";
import { itemByKey, type SettingItem } from "./registry";

/** Ends the flow, finished or skipped alike: the browser shows the pages again. */
const finish = () => send({ cmd: "set_settings_open", open: false });

/** The settings items registered under `keys` (`category/item`) that exist now. */
function Items(props: { keys: string[] }) {
  const items = createMemo(() =>
    props.keys.flatMap((key) => {
      const item = itemByKey(key);
      return item ? [{ key, item }] : [];
    }),
  );
  return (
    <div class="settings-card">
      <For each={items()}>
        {(entry: { key: string; item: SettingItem }) => (
          // The same box as in the settings, so an item's context menu works here too.
          <div class="setting-slot" data-setting={entry.key}>
            <Item item={entry.item} />
          </div>
        )}
      </For>
    </div>
  );
}

const listOn = (list: string) => ui.settings.filters.lists.some((l) => l.list === list && l.enabled);
const listReady = (list: string) => ui.settings.filters.lists.some((l) => l.list === list && l.updated !== null);

/** The ways a keyring opens (Passwords & keys), so the step says what it sets up. */
const METHODS: { label: string; note: string; icon: () => JSX.Element }[] = [
  { label: "A password", note: "Typed when the keyring is locked", icon: () => <KeyIcon /> },
  { label: "A security key", note: "A FIDO2 key that you touch", icon: () => <TokenIcon /> },
  { label: "This computer's TPM", note: "Opened with a PIN on this computer", icon: () => <ChipIcon /> },
];

function Methods() {
  return (
    <ul class="settings-card onboarding-methods">
      <For each={METHODS}>
        {(m) => (
          <li class="setting">
            <span class="onboarding-icon" aria-hidden="true">
              {m.icon()}
            </span>
            <span class="setting-text">
              <span class="setting-label">{m.label}</span>
              <span class="setting-note">{m.note}</span>
            </span>
          </li>
        )}
      </For>
    </ul>
  );
}

/**
 * What is blocked or turned off now, read from the browser's state, in the words of the
 * privacy settings (docs/privacy.md, "Defaults"); nothing here changes it.
 */
const PROTECTIONS: { label: string; note: () => string; on: () => boolean }[] = [
  {
    label: "Ads and trackers",
    note: () =>
      listReady("easy_list") || listReady("easy_privacy")
        ? "EasyList and EasyPrivacy filter lists"
        : "EasyList and EasyPrivacy, downloading now",
    on: () => ui.settings.adBlocking && (listOn("easy_list") || listOn("easy_privacy")),
  },
  {
    label: "Known phishing sites",
    note: () => "Matched on this computer, never sent anywhere",
    on: () => ui.settings.adBlocking && listOn("phishing_filter"),
  },
  {
    label: "Third-party cookies",
    note: () => "Refused for sites embedded in a page",
    on: () => ui.settings.privacy.block_third_party_cookies,
  },
  {
    label: "Global Privacy Control",
    note: () => "Asks every site not to sell or share your data",
    on: () => ui.settings.privacy.gpc,
  },
  {
    label: "Tracking parameters",
    note: () =>
      ui.settings.privacy.strip_campaign
        ? "Removed from links, utm_ campaign tags included"
        : "Removed from links to other sites",
    on: () => ui.settings.privacy.strip_tracking,
  },
  {
    label: "Chromium's background requests",
    note: () => "No component downloads, time queries or preconnections",
    on: () => !ui.settings.privacy.component_updates,
  },
  {
    label: "Scam protections",
    note: () => "Look-alike addresses, reused passwords, pasted commands",
    on: () => Object.values(ui.settings.scam).every(Boolean),
  },
];

function Summary() {
  return (
    <ul class="settings-card onboarding-protections">
      <For each={PROTECTIONS}>
        {(p) => (
          <li class="setting" classList={{ off: !p.on() }}>
            <span class="onboarding-mark" aria-hidden="true">
              <Show when={p.on()}>
                <CheckIcon />
              </Show>
            </span>
            <span class="setting-text">
              <span class="setting-label">{p.label}</span>
              <span class="setting-note">{p.on() ? p.note() : "Off"}</span>
            </span>
          </li>
        )}
      </For>
    </ul>
  );
}

/**
 * "welcome" written by hand: the word set in Sacramento (Brian J. Bonislawsky, SIL Open
 * Font License 1.1, licenses/Sacramento-OFL-1.1.txt) and turned into one outline, so no
 * font is embedded for five letters. The page reveals it as if it were being written.
 */
const WELCOME_PATH =
  "M739 -278Q736 -226 725 -173.5Q714 -121 690.5 -79Q667 -37 629 -10.5Q591 16 535 16Q500 16 473.5 5.5Q447 -5 427.5 -22.5Q408 -40 395 -62.5Q382 -85 373 -110Q338 -52 290.5 -20.5Q243 11 196 11Q158 11 127.5 -3Q97 -17 75.5 -42.5Q54 -68 42 -104Q30 -140 30 -185Q30 -260 43.5 -314.5Q57 -369 73.5 -404Q90 -439 104 -456.5Q118 -474 118 -474Q123 -480 130.5 -483Q138 -486 146 -486Q162 -486 172.5 -474.5Q183 -463 183 -448Q183 -437 175 -424Q171 -418 159.5 -401Q148 -384 136 -355Q124 -326 114.5 -284Q105 -242 105 -185Q105 -126 129 -95.5Q153 -65 196 -65Q217 -65 242 -76.5Q267 -88 289 -112Q311 -136 327 -173Q343 -210 347 -260L360 -432Q361 -447 372.5 -457Q384 -467 399 -467Q416 -467 426 -454.5Q436 -442 436 -426L425 -261Q422 -208 428.5 -170Q435 -132 450 -107.5Q465 -83 487 -71.5Q509 -60 536 -60Q572 -60 597 -81Q622 -102 637 -138Q652 -174 658.5 -221.5Q665 -269 665 -322Q665 -385 658 -427Q651 -469 651 -483Q651 -498 662 -509.5Q673 -521 689 -521Q703 -521 713 -512.5Q723 -504 726 -490Q727 -486 732 -467Q737 -448 746 -421.5Q755 -395 769.5 -365.5Q784 -336 804.5 -311Q825 -286 851.5 -269.5Q878 -253 912 -253Q931 -253 944.5 -260.5Q958 -268 967 -278Q976 -288 980.5 -297Q985 -306 986 -308Q991 -319 1000.5 -325.5Q1010 -332 1021 -332Q1038 -332 1048.5 -319.5Q1059 -307 1059 -293Q1059 -281 1048.5 -261Q1038 -241 1019 -222.5Q1000 -204 972.5 -190.5Q945 -177 912 -177Q883 -177 858 -185.5Q833 -194 811.5 -208Q790 -222 772 -240Q754 -258 739 -278ZM1107 -110Q1128 -81 1161 -63.5Q1194 -46 1242 -46Q1291 -46 1331 -69.5Q1371 -93 1404 -131Q1437 -169 1463 -216Q1489 -263 1510 -310Q1515 -321 1524 -326.5Q1533 -332 1544 -332Q1561 -332 1571.5 -320Q1582 -308 1582 -294Q1582 -289 1581 -285.5Q1580 -282 1578 -278Q1509 -126 1427.5 -49Q1346 28 1243 30Q1177 30 1129 4.5Q1081 -21 1050 -61.5Q1019 -102 1004 -153Q989 -204 989 -255Q989 -306 1001.5 -349Q1014 -392 1037.5 -424Q1061 -456 1093.5 -474Q1126 -492 1165 -492Q1188 -492 1210.5 -482.5Q1233 -473 1251 -455.5Q1269 -438 1280 -413Q1291 -388 1291 -356Q1291 -315 1277 -279Q1263 -243 1238.5 -212Q1214 -181 1180 -155Q1146 -129 1107 -110ZM1077 -175Q1108 -188 1133.5 -208Q1159 -228 1177 -252Q1195 -276 1205 -302.5Q1215 -329 1215 -356Q1215 -386 1200 -401.5Q1185 -417 1165 -417Q1138 -417 1119 -402Q1100 -387 1088 -363Q1076 -339 1070.5 -309.5Q1065 -280 1065 -251Q1065 -233 1068.5 -213Q1072 -193 1077 -175ZM2079 -277Q2068 -254 2051.5 -222.5Q2035 -191 2014 -157Q1993 -123 1967 -89.5Q1941 -56 1910.5 -29.5Q1880 -3 1845.5 13.5Q1811 30 1772 30Q1712 30 1669 -7Q1626 -44 1596 -104Q1566 -164 1547.5 -240.5Q1529 -317 1519 -396.5Q1509 -476 1505.5 -551Q1502 -626 1502 -684Q1502 -768 1507.5 -858Q1513 -948 1525 -1034Q1537 -1120 1555.5 -1197Q1574 -1274 1599.5 -1332Q1625 -1390 1658 -1424Q1691 -1458 1733 -1458Q1766 -1458 1792.5 -1442.5Q1819 -1427 1837 -1392Q1855 -1357 1865 -1301Q1875 -1245 1875 -1164Q1875 -1064 1854 -957.5Q1833 -851 1797 -743Q1761 -635 1712 -527.5Q1663 -420 1607 -318Q1632 -191 1674 -118.5Q1716 -46 1775 -46Q1815 -46 1852 -77.5Q1889 -109 1920 -152Q1951 -195 1974.5 -239.5Q1998 -284 2011 -311Q2016 -321 2025 -326.5Q2034 -332 2045 -332Q2062 -332 2072.5 -320Q2083 -308 2083 -293Q2083 -287 2079 -277ZM1578 -679Q1578 -615 1581 -556Q1584 -497 1589 -443Q1631 -524 1669 -615.5Q1707 -707 1736 -800.5Q1765 -894 1782.5 -986.5Q1800 -1079 1800 -1163Q1800 -1281 1781 -1332Q1762 -1383 1730 -1383Q1709 -1383 1689.5 -1354Q1670 -1325 1653 -1275Q1636 -1225 1622 -1157Q1608 -1089 1598.5 -1011Q1589 -933 1583.5 -848Q1578 -763 1578 -679ZM2665 -277Q2659 -266 2644.5 -237Q2630 -208 2605.5 -171.5Q2581 -135 2547 -96Q2513 -57 2469 -24.5Q2425 8 2370.5 29Q2316 50 2252 50Q2195 50 2151 29.5Q2107 9 2076 -28.5Q2045 -66 2029 -117Q2013 -168 2013 -230Q2013 -290 2030 -342.5Q2047 -395 2076.5 -434Q2106 -473 2145 -495.5Q2184 -518 2228 -518Q2261 -518 2288 -506.5Q2315 -495 2333.5 -476Q2352 -457 2362.5 -434Q2373 -411 2373 -388Q2373 -366 2367.5 -347Q2362 -328 2353.5 -313.5Q2345 -299 2334 -290.5Q2323 -282 2312 -282Q2295 -282 2284.5 -293Q2274 -304 2274 -320Q2274 -328 2277.5 -334Q2281 -340 2285.5 -346.5Q2290 -353 2293.5 -362.5Q2297 -372 2297 -387Q2297 -408 2277.5 -425Q2258 -442 2228 -442Q2200 -442 2174.5 -425Q2149 -408 2130 -379.5Q2111 -351 2099.5 -312.5Q2088 -274 2088 -231Q2088 -190 2098 -153Q2108 -116 2128 -87.5Q2148 -59 2178.5 -42Q2209 -25 2251 -25Q2305 -25 2351 -44.5Q2397 -64 2435 -94Q2473 -124 2502 -159.5Q2531 -195 2551.5 -226.5Q2572 -258 2583.5 -281.5Q2595 -305 2597 -311Q2601 -321 2610.5 -326.5Q2620 -332 2631 -332Q2648 -332 2658.5 -320Q2669 -308 2669 -293Q2669 -287 2665 -277ZM3058 -110Q3033 -110 3014 -114Q2999 -84 2978 -58.5Q2957 -33 2929.5 -14Q2902 5 2868 16Q2834 27 2794 27Q2747 27 2708 10.5Q2669 -6 2640 -35.5Q2611 -65 2595 -106.5Q2579 -148 2579 -198Q2579 -262 2602 -309.5Q2625 -357 2655 -388.5Q2685 -420 2715 -435.5Q2745 -451 2760 -451Q2777 -451 2785.5 -442Q2794 -433 2794 -418Q2794 -401 2783.5 -392.5Q2773 -384 2757 -376Q2741 -368 2723 -353.5Q2705 -339 2689.5 -317Q2674 -295 2664 -265Q2654 -235 2654 -198Q2654 -165 2664 -136.5Q2674 -108 2693 -87.5Q2712 -67 2738 -55.5Q2764 -44 2796 -44Q2853 -44 2890.5 -70.5Q2928 -97 2948 -138Q2889 -169 2851 -226Q2813 -283 2813 -354Q2813 -411 2840.5 -447Q2868 -483 2913 -483Q2940 -483 2964 -470Q2988 -457 3006.5 -429Q3025 -401 3036 -357Q3047 -313 3047 -252Q3047 -220 3039 -185Q3045 -184 3051 -184Q3057 -184 3064 -184Q3098 -184 3125 -192Q3152 -200 3174 -216Q3196 -232 3213.5 -257Q3231 -282 3247 -315Q3250 -321 3260 -326.5Q3270 -332 3280 -332Q3293 -332 3304.5 -321.5Q3316 -311 3316 -294Q3316 -286 3312 -276.5Q3308 -267 3304 -259Q3287 -229 3264.5 -201.5Q3242 -174 3211.5 -153.5Q3181 -133 3143 -121Q3105 -109 3058 -110ZM2887 -362Q2887 -343 2892 -322Q2897 -301 2907.5 -280.5Q2918 -260 2933.5 -241.5Q2949 -223 2970 -210Q2973 -231 2973 -251Q2973 -278 2969 -306Q2965 -334 2957.5 -357.5Q2950 -381 2939 -395.5Q2928 -410 2913 -410Q2907 -410 2897 -401Q2887 -392 2887 -362ZM3475 -89Q3490 -119 3513.5 -163.5Q3537 -208 3562.5 -253Q3588 -298 3612.5 -338Q3637 -378 3654 -399Q3683 -434 3714 -449Q3745 -464 3771 -464Q3797 -464 3815.5 -453Q3834 -442 3846 -423.5Q3858 -405 3864 -380.5Q3870 -356 3870 -328Q3870 -312 3868.5 -286Q3867 -260 3865.5 -230Q3864 -200 3862.5 -168Q3861 -136 3860 -108Q3875 -138 3894 -174.5Q3913 -211 3932.5 -247Q3952 -283 3970 -314.5Q3988 -346 4003 -366Q4046 -425 4083.5 -445Q4121 -465 4150 -465Q4184 -465 4206 -452.5Q4228 -440 4240.5 -420.5Q4253 -401 4258 -377Q4263 -353 4263 -331Q4263 -297 4258 -260Q4253 -223 4253 -172Q4253 -151 4255 -130Q4257 -109 4263.5 -93Q4270 -77 4284 -67Q4298 -57 4322 -57Q4348 -57 4373 -70.5Q4398 -84 4421 -106Q4444 -128 4464.5 -156Q4485 -184 4502 -212Q4519 -240 4532 -265.5Q4545 -291 4553 -309Q4558 -320 4567 -326Q4576 -332 4587 -332Q4604 -332 4614.5 -319.5Q4625 -307 4625 -293Q4625 -286 4622 -279Q4618 -271 4606 -245.5Q4594 -220 4574 -187.5Q4554 -155 4527.5 -119Q4501 -83 4469 -52.5Q4437 -22 4400 -2.5Q4363 17 4322 17Q4278 17 4250.5 1.5Q4223 -14 4206.5 -40Q4190 -66 4184 -100Q4178 -134 4178 -171Q4178 -220 4183 -261.5Q4188 -303 4188 -326Q4188 -351 4183.5 -364Q4179 -377 4172.5 -382.5Q4166 -388 4160 -388.5Q4154 -389 4151 -389Q4127 -389 4100.5 -362.5Q4074 -336 4046 -292Q4018 -248 3988.5 -192Q3959 -136 3929 -78Q3912 -46 3900.5 -25Q3889 -4 3878.5 8Q3868 20 3858 25Q3848 30 3836 30Q3810 30 3796.5 12Q3783 -6 3783 -35Q3783 -50 3784 -75Q3785 -100 3786 -130Q3787 -160 3789 -192Q3791 -224 3792 -253.5Q3793 -283 3794 -306Q3795 -329 3795 -341Q3795 -367 3786 -378.5Q3777 -390 3765 -390Q3754 -390 3740.5 -382Q3727 -374 3709 -351Q3695 -333 3673.5 -298.5Q3652 -264 3628 -222Q3604 -180 3580.5 -136Q3557 -92 3540 -57Q3519 -15 3498 0.5Q3477 16 3457 16Q3428 16 3414 -1.5Q3400 -19 3400 -48Q3400 -51 3401.5 -84Q3403 -117 3405 -164.5Q3407 -212 3409.5 -266Q3412 -320 3414 -367Q3415 -392 3412 -413Q3409 -434 3404 -438Q3396 -436 3372.5 -401Q3349 -366 3313 -279Q3308 -268 3298 -262Q3288 -256 3277 -256Q3260 -256 3250 -267.5Q3240 -279 3240 -294Q3240 -301 3243 -309Q3288 -416 3329 -466.5Q3370 -517 3409 -517Q3432 -517 3447.5 -506.5Q3463 -496 3472 -479.5Q3481 -463 3485 -442Q3489 -421 3489 -401Q3489 -312 3484.5 -238Q3480 -164 3475 -89ZM4673 -110Q4694 -81 4727 -63.5Q4760 -46 4808 -46Q4857 -46 4897 -69.5Q4937 -93 4970 -131Q5003 -169 5029 -216Q5055 -263 5076 -310Q5081 -321 5090 -326.5Q5099 -332 5110 -332Q5127 -332 5137.5 -320Q5148 -308 5148 -294Q5148 -289 5147 -285.5Q5146 -282 5144 -278Q5075 -126 4993.5 -49Q4912 28 4809 30Q4743 30 4695 4.5Q4647 -21 4616 -61.5Q4585 -102 4570 -153Q4555 -204 4555 -255Q4555 -306 4567.5 -349Q4580 -392 4603.5 -424Q4627 -456 4659.5 -474Q4692 -492 4731 -492Q4754 -492 4776.5 -482.5Q4799 -473 4817 -455.5Q4835 -438 4846 -413Q4857 -388 4857 -356Q4857 -315 4843 -279Q4829 -243 4804.5 -212Q4780 -181 4746 -155Q4712 -129 4673 -110ZM4643 -175Q4674 -188 4699.5 -208Q4725 -228 4743 -252Q4761 -276 4771 -302.5Q4781 -329 4781 -356Q4781 -386 4766 -401.5Q4751 -417 4731 -417Q4704 -417 4685 -402Q4666 -387 4654 -363Q4642 -339 4636.5 -309.5Q4631 -280 4631 -251Q4631 -233 4634.5 -213Q4638 -193 4643 -175Z";

function Written() {
  return (
    <svg class="onboarding-written" viewBox="0 -1500 5180 1580" aria-hidden="true">
      <path d={WELCOME_PATH} />
    </svg>
  );
}

interface Step {
  id: string;
  /** Its name in the progress bar. */
  name: string;
  title: string;
  /** Drawn in the title's place; the title then only names the step to assistive
      technology. */
  heading?: () => JSX.Element;
  lead: string;
  body?: () => JSX.Element;
  /** The forward button's label, when not "Next". */
  next?: () => string;
}

const STEPS: Step[] = [
  {
    id: "welcome",
    name: "Welcome",
    title: "Welcome",
    heading: () => <Written />,
    lead: "Let's set up a few things. Each one can wait until later, in Settings.",
    next: () => "Get started",
  },
  {
    id: "passwords",
    name: "Passwords",
    title: "Saved passwords",
    lead:
      "Logins you save are encrypted with a keyring, opened with a password, a security key or this computer's TPM. " +
      "A recovery code is made with it and shown once.",
    body: () => (
      <>
        <Items keys={["passwords/unavailable", "passwords/message", "passwords/create", "passwords/keyring"]} />
        <Show when={!ui.passwords.created}>
          <Methods />
        </Show>
      </>
    ),
    next: () => (ui.passwords.created ? "Next" : "Not now"),
  },
  {
    id: "import",
    name: "Import",
    title: "Bring what you use from another browser",
    lead:
      "Bookmarks, passwords, open tabs, cookies and settings. Nothing is read until you review it. Passwords are saved " +
      "encrypted in Passwords & keys, set up in the previous step.",
    body: () => <Items keys={["import/import"]} />,
  },
  {
    id: "look",
    name: "Look",
    title: "Theme and layout",
    lead: "Every choice applies as you make it.",
    body: () => (
      <Items
        keys={[
          "appearance/themes",
          "appearance/theme",
          "appearance/accent",
          "appearance/address-bar",
          "appearance/sidebar-side",
        ]}
      />
    ),
  },
  {
    id: "session",
    name: "Startup",
    title: "Tabs at start",
    lead: "Which tabs come back when the browser starts again.",
    body: () => <Items keys={["startup/restore-session", "startup/session-status"]} />,
  },
  {
    id: "protections",
    name: "Privacy",
    title: "Blocked by default",
    lead: "What the browser does for you without asking. Each of these can be changed in Settings, Privacy.",
    body: () => <Summary />,
    next: () => "Start browsing",
  },
];

export function Onboarding() {
  const [index, setIndex] = createSignal(0);
  // Which way the steps move: forward slides the next one in from the end side.
  const [back, setBack] = createSignal(false);
  const step = createMemo(() => STEPS[index()] ?? STEPS[0]!);
  const last = () => index() === STEPS.length - 1;
  let primary!: HTMLButtonElement;
  const go = (to: number) => {
    if (to < 0 || to >= STEPS.length || to === index()) return;
    setBack(to < index());
    setIndex(to);
  };
  return (
    <div
      class="onboarding"
      classList={{ welcome: index() === 0 }}
      role="dialog"
      aria-modal="true"
      aria-labelledby="onboarding-title"
      onKeyDown={(e) => {
        // Escape never ends the flow by accident: only Skip and the last step do.
        if (e.key === "Escape") e.preventDefault();
      }}
    >
      <main class="onboarding-stage">
        <Show when={step()} keyed>
          {(s) => (
            <section class="onboarding-step" classList={{ back: back(), welcome: s.id === "welcome" }} data-step={s.id}>
              <h1
                id="onboarding-title"
                aria-label={s.heading ? s.title : undefined}
                tabindex="-1"
                ref={(h) => {
                  // A step takes the keyboard at its title, so Tab walks into it; the
                  // welcome has it on its button, so Enter starts the flow (also when
                  // Back, which it does not show, had it).
                  queueMicrotask(() => (s.id === "welcome" ? primary : h).focus({ preventScroll: true }));
                }}
              >
                <Show when={s.heading} fallback={s.title}>
                  {(heading) => heading()()}
                </Show>
              </h1>
              <p class="onboarding-lead">{s.lead}</p>
              <Show when={s.body}>{(body) => <div class="onboarding-body">{body()()}</div>}</Show>
            </section>
          )}
        </Show>
      </main>
      {/* One bar under the step, as wide as the panel: Skip, where the flow is, and the
          way on. Its order is the order Tab walks it in. */}
      <footer class="onboarding-actions" classList={{ welcome: index() === 0 }}>
        <button class="button onboarding-skip" id="onboarding-skip" onClick={finish}>
          Skip
        </button>
        <ol class="onboarding-progress" aria-label="Steps">
          <For each={STEPS}>
            {(s, i) => (
              <li>
                <button
                  class="onboarding-dot"
                  classList={{ current: i() === index(), done: i() < index() }}
                  aria-current={i() === index() ? "step" : undefined}
                  aria-label={`${s.name}, step ${i() + 1} of ${STEPS.length}`}
                  title={s.name}
                  data-step={s.id}
                  onClick={() => go(i())}
                />
              </li>
            )}
          </For>
        </ol>
        <div class="onboarding-way">
          {/* The welcome has nothing to go back to: only its button. */}
          <Show when={index() > 0}>
            <button class="button" id="onboarding-back" onClick={() => go(index() - 1)}>
              Back
            </button>
          </Show>
          <button
            ref={primary}
            class="button primary"
            id="onboarding-next"
            onClick={() => (last() ? finish() : go(index() + 1))}
          >
            {step().next?.() ?? "Next"}
          </button>
        </div>
      </footer>
    </div>
  );
}
