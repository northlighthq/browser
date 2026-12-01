# site-data-spike-2026-12-01

Spike measurements for `docs/spikes/site-data-sealing.md`, written by
`tools/spike-sitedata/drive.mjs`. They do not follow the memory benchmark protocol of
`results/README.md`: timings are taken by a Node driver over a loopback DevTools
WebSocket, an approximation of the in-process `execute_dev_tools_method`, and nothing
here is a memory figure.

## Files

| File | Command | Content |
|---|---|---|
| `disk-memory.json` | `drive.mjs disk memory <dir>` | storage written in a memory-only context (private tab); marker search of the profile, `/tmp`, `$XDG_RUNTIME_DIR`, `/dev/shm`, `~/.cache`, live and after exit; read-back of the 64 MiB Blob |
| `disk-memory-strace.json` | `drive.mjs disk memory <dir> --strace` | the same under `strace -f`, plus the paths the browser opened for writing (`strace`) |
| `disk-default.json` | `drive.mjs disk default <dir>` | positive control: the same in the on-disk default context |
| `roundtrip-5x600000-run{1,2,3}.json` | `drive.mjs roundtrip <dir> --label runN` | 5 origins of about 600 KB each: DevTools probes, service worker interception, export, restore, fingerprint differences, process memory search |
| `roundtrip-5x15000000.json` | `drive.mjs roundtrip <dir> --bulk 4000000 --blob 3000000 --ab 3000000 --big 5000000` | the same with about 15 MB per origin |

The files hold paths, counts, sizes, digests (first 16 hex digits of SHA-256) and
timings; no stored value, marker or cookie. Profiles were throwaway directories under
`/tmp`, deleted afterwards.

## Environment

- Build: debug build of commit b515a3c (the spike adds no Rust), CEF 158.0.6,
  Chrome/158.0.8127.89, DevTools protocol 1.3; `CEF_PATH=$HOME/.cache/cef`.
- Machine: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 w/ Radeon 860M,
  30 GiB RAM, swap `/dev/zram0` (15.2 GiB, zram only), zswap off, CPU governor
  `performance`, on AC power.
- Display: a private Xvfb (`--ozone-platform=x11`). Flags: `--user-data-dir=<tmp>`,
  `--remote-debugging-port=<port>`.
- Fixture origins: `http://sd<random>-<n>.localhost:<port>` and `http://127.0.0.1:<port>`
  served by the driver on loopback.
- Each figure comes from one run; the three `5x600000` runs show the spread. No
  percentiles or confidence intervals were computed.
