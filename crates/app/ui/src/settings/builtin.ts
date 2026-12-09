// The browser's own settings: its sections (sections.tsx) and pages, laid out in
// tree.ts. Each page registers itself when loaded; Passwords & keys
// (overlays/passwords/settings.tsx), Shortcuts and Vim mode (shortcuts.tsx) and the
// plugins' pages (plugins/settings.tsx, plugins.tsx) are loaded by main.tsx.

import "./sections";
import "./appearance";
import "./newtab";
import "./general";
import "./search";
import "./privacy";
import "./sites";
import "./blocking";
import "./sponsorblock";
import "./security";
import "./containers";
import "./chromium";
import "./externallinks";
import "./diagnostics";
import "./backups";
import "./sync";
