# Plugins and widgets

Status: proposed design. Nothing in it is implemented unless it says so. Implemented
today: the event bus and the keymap, the sidebar gestures with the clipboard default,
context menus as data, and the shield card's contribution point
(`docs/plugins/events-and-contributions.md`, `docs/plugins/components.md`).

The design is split into the documents under `docs/plugins/`. This file is their index,
and it keeps the section numbers of the earlier single-file design so that code comments
and ADRs that cite them (for example "`docs/plugins.md`, section 10.2") still lead to the
right place.

Numbers in these documents (queue sizes, timeouts, quotas, budgets) are initial values
to be tuned by measurement, not measured results. Anything not yet verified against
CEF 158 or measured with the benchmark harness is marked UNVERIFIED.

## Documents

| Document | Contents |
|---|---|
| [overview](plugins/overview.md) | Requirements, principles, terms, the decisions the design rests on, architecture at a glance, what changed from the earlier design, risks, out of scope |
| [process-model](plugins/process-model.md) | The plugin host process, its sandbox, lifecycle, RAM and CPU budgets (targets), memory accounting, and the crate and module boundaries the refactor produces |
| [ipc](plugins/ipc.md) | The browser to plugin host protocol: transport, framing, handshake, messages, limits, failure behaviour |
| [host-api](plugins/host-api.md) | The WASM ABI and every host function, with the capability each one needs |
| [permissions](plugins/permissions.md) | Capabilities and grades, the sensitive tier and hold-to-confirm, consent, revocation, audit, admin policy |
| [packages](plugins/packages.md) | Manifest format, package format, signing and key pinning, install through the URL scheme, updates, uninstall, tamper detection |
| [marketplaces](plugins/marketplaces.md) | Marketplaces without servers: signed static index, the official registry and its CI, fetching, caching and privacy |
| [events-and-contributions](plugins/events-and-contributions.md) | Event bus and catalog, context menus, hotkeys and gestures, settings schemas (includes the implementation records of the bus, keymap and gestures) |
| [components](plugins/components.md) | The declarative component vocabulary, anti-spoofing, theming and motion, drag and drop, shield card sections, modals and menus on the surface |
| [widgets](plugins/widgets.md) | Hybrid widgets, the placement catalogue with size contracts, placing, moving and resizing, per-widget configuration, data refresh and budgets |
| [storage-and-network](plugins/storage-and-network.md) | Per-plugin storage, encryption and quotas; networking rules |
| [automation](plugins/automation.md) | The automation API for agent plugins, its safeguards, and the reference agent plugin |
| [passwords](plugins/passwords.md) | Saved passwords for plugins: opaque handles, fills on the exact site, credential providers |
| [porting-chrome-extensions](plugins/porting-chrome-extensions.md) | Porting guide and the `port` tool for Chrome extension authors |
| [developer-experience](plugins/developer-experience.md) | SDK, CLI, local development install, hot reload, logs and the plugin inspector |
| [threat-model](plugins/threat-model.md) | Assets, adversaries, threats and mitigations per capability, residual risks |
| [implementation-plan](plugins/implementation-plan.md) | Phased work packages with dependencies, acceptance criteria, tests and review requirements |
| [open-questions](plugins/open-questions.md) | Questions settled by the product decisions, and those still open |

Decision records: `docs/adr/0005-plugin-system.md` (superseded), the records 0018 to
0024 that this design adds, and 0034 to 0036 on system capabilities, page modification
and services between plugins (listed in [overview](plugins/overview.md)).

## Where the earlier sections went

| Earlier section | Now |
|---|---|
| 1. Requirements | [overview](plugins/overview.md), section 1 |
| 2. Design principles | [overview](plugins/overview.md), section 2 |
| 3. Terms | [overview](plugins/overview.md), section 3 |
| 4. Architecture overview | [overview](plugins/overview.md), section 5; [process-model](plugins/process-model.md) |
| 5. Packages and manifest | [packages](plugins/packages.md), sections 1 and 2 |
| 6. Execution tiers and isolation | [process-model](plugins/process-model.md); Tier 1 renderer pages and Tier 2 surfaces were dropped ([overview](plugins/overview.md), section 6) |
| 7. Permissions and consent (7.1 capabilities) | [permissions](plugins/permissions.md) (7.1 is its section 2) |
| 8. Plugin API | [host-api](plugins/host-api.md), [ipc](plugins/ipc.md) |
| 9. Event bus (9.5 implementation) | [events-and-contributions](plugins/events-and-contributions.md), section 1 (1.5) |
| 10. Interface components (10.2 vocabulary, 10.6 shield sections) | [components](plugins/components.md) (10.2 is its section 1, 10.6 its section 5); slots became placements in [widgets](plugins/widgets.md) |
| 11. Settings and configuration | [events-and-contributions](plugins/events-and-contributions.md), section 4 |
| 12. Storage | [storage-and-network](plugins/storage-and-network.md), section 1 |
| 13. Context menus | [events-and-contributions](plugins/events-and-contributions.md), section 2 |
| 14. Hotkeys and gestures (14.3 clipboard gesture, 14.4 implementation) | [events-and-contributions](plugins/events-and-contributions.md), section 3 |
| 15. Performance budgets and memory accounting | [process-model](plugins/process-model.md), sections 5 to 7 |
| 16. Built-in features as first-party plugins | [overview](plugins/overview.md), section 7 |
| 17. Distribution, signing and updates | [packages](plugins/packages.md), [marketplaces](plugins/marketplaces.md) |
| 18. Threat model addendum | [threat-model](plugins/threat-model.md) |
| 19. Roadmap | [implementation-plan](plugins/implementation-plan.md) |
| 20. Risks, 21. Out of scope | [overview](plugins/overview.md), sections 8 and 9 |
| 22. Open questions | [open-questions](plugins/open-questions.md) |
