# Spike: scriptlets on YouTube

Date: 2026-12-06. Status: one snapshot of a site that changes its ad delivery and tests
variants per visitor; it says what happened in these visits, not what YouTube does.

**Security-sensitive.** Scriptlets are downloaded code running in pages
(`docs/adr/0054-scriptlets-downloaded-on-request.md`). The loader fix that came out of
this spike needs review by both maintainers.

## Question

With scriptlets on (ADR 0054), does YouTube show pre-roll ads or its anti-blocking wall,
does the video play, and which of uBlock Origin's rules for YouTube actually run?

## Setup

- Debug build of this branch, a throwaway profile, on Xvfb (`--ozone-platform=x11`), no
  login. YouTube's consent page was answered with "Reject all".
- Lists as the browser downloaded them on 2026-12-06: EasyList, EasyPrivacy, uBlock
  filters (SHA-256 `a501346d547805d83a456ab18a3f16dd209500cd707507e10e7af3d4458f836d`,
  455,220 bytes) and Quick fixes (`4d0341a314d0eacb07bbb4c145a858ecda8b34726d6c03bf1d9679441d098f15`,
  78,031 bytes), the same in every run. Scriptlet code: uBlock Origin 1.77.4, commit
  `107ff911f2c091fb38ef9b3d3c7e84e2d0eb18fa`, the 35 pinned files.
- Seven page loads in all: the home page, a watch page and a Shorts page with
  scriptlets on (old loader); the watch and Shorts pages with scriptlets off; the
  watch and Shorts pages with scriptlets on after the loader fix.
- After each load a script of the probe started the video with a user gesture
  (`play()`) and sampled the page every 2.5 s for 20 s: the ad fields of
  `ytInitialPlayerResponse` (`adPlacements`, `playerAds`, `adSlots`), the player's
  `ad-showing` and `ad-interrupting` classes, ad overlay and skip-button elements,
  `ytd-enforcement-message-view-model` (the wall), ad slot renderers in the feed and in
  Shorts, and the video's time and state. The probe is not committed: it drives a
  third-party site and is not a test.

## Results

| Page | Scriptlets | `adPlacements` in the initial player response | Ad shown | Wall | Video |
| --- | --- | --- | --- | --- | --- |
| Watch | off | 1 entry | no | no | `play()` resolved, paused at 0.02 s |
| Shorts | off | absent | no | no | not measured (the probe picked an empty `video` element) |
| Home | on, old loader | no player | no feed ad slots | no | none |
| Watch | on, old loader | absent | no | no | not started (no `play()` in that run) |
| Shorts | on, old loader | absent | no | no | not started (no `play()` in that run) |
| Watch | on, fixed loader | absent | no | no | `play()` resolved, paused at 0.02 s |
| Shorts | on, fixed loader | absent | no | no | played, 0 to 17.5 s in 17.5 s |

- The scriptlets ran in the watch page's main world: with them on, the initial player
  response had no `adPlacements`; with them off it had one. That is the work of `set`
  (`set-constant.js`) and `json-prune` rules, which the old loader already read. The
  probe read the field after the page loaded, and `set` makes it read as undefined
  whenever it was installed, so this shows that they ran, not that they ran before the
  page's first script. Whether the shield's script ran early in YouTube's main frame
  was not checked: no run logged the injection itself.
- No run showed an ad, scriptlets on or off, so these visits cannot show that the
  scriptlets remove visible ads; with them off YouTube had an ad placement but did not
  play it in 20 s.
- No run showed the anti-blocking wall.
- The watch page's video paused itself at 0.02 s in both modes, so the pause is not
  caused by the scriptlets; its cause is not known (Xvfb has no audio device, which
  may matter).
- Every YouTube page logged `warning: the clipboard guard could not be installed in a
  page`, in both modes; not investigated here.

## Rules for YouTube

uBlock filters and Quick fixes of 2026-12-06 have 39 `+js` rules whose domains include a
YouTube host (`www.youtube.com` in 33, `m.youtube.com` 9, `tv.youtube.com` 8,
`music.youtube.com` 7, `youtube-nocookie.com` 7, `youtube.com` 2); no generic `+js` rule
applies. 22 of them are trusted
(`trusted-edit-inbound-object` 8, `trusted-replace-xhr-response` 6, `trusted-rpfr` 6,
`trusted-prevent-dom-bypass` 2); they come from uBlock Origin's own lists, so they carry
the `TRUSTED` bit and run.

17 of the 39 named scriptlets that uBlock Origin 1.77.4 registers with
`builtinScriptlets.push`, which the loader did not read, so they did nothing:
`trusted-replace-xhr-response`, `trusted-rpfr`, `trusted-prevent-dom-bypass`, `nano-stb`
(`adjust-setTimeout.js`), `rmnt` (`remove-node-text.js`) and `rpnt`
(`trusted-replace-node-text.js`). Examples:

```
www.youtube.com##+js(trusted-rpfr, '"adPlacements"', '"no_ads"', player?)
www.youtube.com##+js(trusted-replace-xhr-response, /"adPlacements.*?("adSlots"|"adBreakHeartbeatParams")/gms, $1, /\/player(?:\?.+)?$/)
www.youtube.com##+js(trusted-prevent-dom-bypass, Node.prototype.appendChild, fetch)
www.youtube.com##+js(nano-stb, [native code], 17000, 0.001)
```

That was a bug of ours (the loader), now fixed. With the same lists and files, the
engine's script for `https://www.youtube.com/watch?v=…` has 28 calls (69,942 bytes)
instead of 19 (60,699 bytes), the index path gives the same calls, and the arguments
checked (`trusted-rpfr`, `trusted-replace-xhr-response` with its `\,` escapes and an
empty argument, `nano-stb`) are those of the rule text. The new calls rewrite the
`/player` and `/get_watch` responses YouTube fetches when moving between videos inside
the page; a first load reads the inline response the older rules already edit, so the
fix made no difference these visits could see.

Two rules still do nothing: `rmnt` and `rpnt` (both in Quick fixes, for
`www.youtube.com`) name scriptlets registered for the isolated world, which ADR 0054
leaves out. They remove or rewrite inline scripts; none of these visits showed the wall
or ads without them. This is a limit of the design, not a missing resource.

On `m.youtube.com` the engine injects 10 calls, none of them from the older
registrations. No rule in the two lists uses a `youtube.*` domain.

## What would make this repeatable

A local fixture serving a page with an inline `ytInitialPlayerResponse` and a `/player`
endpoint, driven by the end-to-end test with the real 1.77.4 files, would check the
mechanism without visiting YouTube; whether YouTube shows ads stays a manual check.
