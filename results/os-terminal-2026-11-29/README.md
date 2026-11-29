# os-terminal: compression when the browser is started from a terminal

Question: does memory compression reach renderers when the browser is started from a
shell, whose cgroup also holds other processes?

Method (2026-11-29, about 10:50 local time): each variant was started directly from a
shell (no `systemd-run`), on a throwaway profile, with `--memory-budget-mb=400`. The
shell's cgroup, a session scope, held 24 other processes. The five pages of
`tools/bench/tabsets/mixed-5.txt` were opened twice (10 tabs, one every 1.5 s) through
the UI command channel, the first tab was activated, and after 45 s the cgroup, PSS and
`SwapPss` of every browser process were read from `/proc`. Baseline first, then the new
build, with a local helper script that is not part of `tools/`. Debug builds of commit
`602a89d` and of the uncommitted change (the variant kept in `os-d-final-mixed`). One
run each; preliminary. Environment as in `os-b-baseline-mixed-2026-11-29/README.md`;
zram had 5.3 GB free before.

| Variant | Where renderers ran | Pss_Anon total | SwapPss total | SwapPss in renderers |
|---|---|---|---|---|
| baseline | the shell's session scope | 776 MiB | 0 MiB | 0 MiB |
| new | `<browser scope>/renderers/<pid>` | 600 MiB | 104 MiB | 104 MiB |

The baseline printed `warning: memory compression failed: no cgroup contains only
browser processes` and compressed nothing; both ended with one live tab and nine
discarded or frozen. With its own scope, the browser compressed a background tab's
renderer. The test shows that compression now works in this launch mode, not how many
tabs it keeps alive.
