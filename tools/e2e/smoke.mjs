// End-to-end smoke test: launches the browser on a throwaway profile, drives the
// UI page and the tabs through the DevTools protocol, and checks the results.
//
// Usage: node tools/e2e/smoke.mjs [path/to/browser]
// On Windows pass the bundled browser.exe (see tools/windows/bundle.sh).
// Requires Node.js >= 22 (built-in WebSocket and fetch).
//
// On Linux the browser runs on a display of its own when Xvfb is installed (X11, with
// --ozone-platform=x11). The clipboard checks then use that display's clipboard, never
// the desktop's, and no tiling compositor resizes the window during a check. A headless
// Weston is not used: it has no input seat, so focus and drag checks cannot pass there.
// BROWSER_E2E_DISPLAY=shared uses the desktop instead; the clipboard checks then put
// back only the text the clipboard held.
//
// Every DevTools call and every check has a time limit, so a stuck check fails with a
// message and the run goes on.
//
// BROWSER_E2E_ONLY=<regular expression> runs only the checks whose name matches it;
// BROWSER_E2E_LIST=1 prints the names of the checks that would run, in order, without
// starting anything. A check whose environment lacks a program it needs is reported as
// SKIP; BROWSER_E2E_PORTAL=1 makes the fake file chooser portal's check fail instead
// (it needs dbus-daemon and Python's GObject bindings).
//
// Layout: lib/harness.mjs launches the browser and runs the checks, lib/fixtures.mjs holds
// the test data and the fixture servers, the other modules of lib/ drive input, the
// sidebar, the surface and the clipboard, and checks/ holds the checks by feature. The
// list below is the order in which they run. They share one browser, so a check sees what
// the checks before it left; the header of each module of checks/ says what its checks
// rely on and what they leave behind, and a change of order must respect it.

import { runSuite } from "./lib/harness.mjs";
import * as chromium from "./checks/chromium.mjs";
import * as devtools from "./checks/devtools.mjs";
import * as downloads from "./checks/downloads.mjs";
import * as dragdrop from "./checks/dragdrop.mjs";
import * as files from "./checks/files.mjs";
import * as focus from "./checks/focus.mjs";
import * as gestures from "./checks/gestures.mjs";
import * as groups from "./checks/groups.mjs";
import * as importer from "./checks/import.mjs";
import * as install from "./checks/install.mjs";
import * as keyboard from "./checks/keyboard.mjs";
import * as layout from "./checks/layout.mjs";
import * as marketplaces from "./checks/marketplaces.mjs";
import * as menus from "./checks/menus.mjs";
import * as navigation from "./checks/navigation.mjs";
import * as onboarding from "./checks/onboarding.mjs";
import * as backups from "./checks/backups.mjs";
import * as sync from "./checks/sync.mjs";
import * as passwords from "./checks/passwords.mjs";
import * as plugins from "./checks/plugins.mjs";
import * as widgets from "./checks/widgets.mjs";
import * as pluginRequests from "./checks/plugin-requests.mjs";
import * as pluginCapabilities from "./checks/plugin-capabilities.mjs";
import * as permissions from "./checks/permissions.mjs";
import * as privacy from "./checks/privacy.mjs";
import * as restore from "./checks/restore.mjs";
import * as search from "./checks/search.mjs";
import * as security from "./checks/security.mjs";
import * as notices from "./checks/notices.mjs";
import * as sessions from "./checks/sessions.mjs";
import * as settings from "./checks/settings.mjs";
import * as shield from "./checks/shield.mjs";
import * as shutdown from "./checks/shutdown.mjs";
import * as sitecards from "./checks/sitecards.mjs";
import * as sites from "./checks/sites.mjs";
import * as sponsorblock from "./checks/sponsorblock.mjs";
import * as surface from "./checks/surface.mjs";
import * as tabs from "./checks/tabs.mjs";
import * as updates from "./checks/updates.mjs";
import * as appimage from "./checks/appimage.mjs";
import * as windows from "./checks/windows.mjs";
import * as workspaces from "./checks/workspaces.mjs";

await runSuite([
  tabs.firstTabLoads,
  layout.startupCoverLifts,
  security.noComponentExtensionWorker,
  navigation.addressBarNavigates,
  navigation.backAndForward,
  navigation.addressDrawnWhole,
  navigation.hoverShowsLinkTarget,
  tabs.newTabOpensNextToActive,
  tabs.switchingTabs,
  dragdrop.pressKeepsFocus,
  dragdrop.dragReorders,
  dragdrop.rowsHoldStillForTab,
  tabs.selectWithCtrlAndShift,
  tabs.closeSelection,
  dragdrop.dragSelection,
  dragdrop.pickUpWithCtrl,
  dragdrop.pickUpWithCtrlNatively,
  dragdrop.dropPins,
  tabs.pinAndUnpin,
  tabs.reorderPinnedFirst,
  tabs.closeSelectsNeighbour,
  windows.ctrlNOpensWindow,
  windows.menuMovesToNewWindow,
  windows.tearOffKeepsPage,
  windows.dragBetweenWindows,
  navigation.windowOpenOpensTab,
  navigation.popupWindows,
  navigation.popupKeys,
  navigation.unreachableShowsErrorPage,
  navigation.reloadRetriesErrorPage,
  // Reads renderer processes from /proc.
  ...(process.platform === "win32" ? [] : [navigation.crashedTabShowsCrashPage]),
  security.noBridgeInWebContent,
  shield.adRequestsBlocked,
  shield.blockedRequestsCounted,
  sitecards.iconsDoNotEditAddress,
  shield.cosmeticHides,
  shield.siteException,
  shield.cosmeticUnderCsp,
  shield.cosmeticInFrames,
  shield.cosmeticInCrossSiteFrames,
  shield.cosmeticSurvivesAddressChanges,
  shield.cosmeticAddsNoGlobals,
  shield.allowAdsOnSite,
  shield.filterListsInSettings,
  shield.adBlockingToggle,
  shield.scriptletsOffUntilChosen,
  shield.scriptletsRefuseWrongHash,
  shield.scriptletsRunFirst,
  shield.scriptletsFirstLoad,
  shield.scriptletsFirstLoadFollowsChoices,
  shield.scriptletsFollowShield,
  shield.shieldCard,
  sitecards.lockCardHttp,
  sitecards.clearSiteData,
  // Before the first private tab, which makes a stock libcef add an observer twice.
  windows.noDuplicateObserver,
  sitecards.privateLockCard,
  shield.shieldCardSwitch,
  sitecards.cardsHangFromIcons,
  sitecards.noFocusAnimation,
  sitecards.deleteCookieAndCopyPem,
  sitecards.certificateFingerprint,
  sitecards.cardsFromTopBar,
  sitecards.escapeChordEverywhere,
  sitecards.escapeChordCompact,
  settings.settingsOverWindow,
  settings.settingsTakeFocus,
  settings.settingsSearch,
  settings.generalCategory,
  settings.blockingAndSecurity,
  settings.importAndBackups,
  security.noFedCm,
  security.newTabPhotoHidden,
  security.webStoreCannotInstall,
  navigation.pdfViewer,
  navigation.pdfViewerTheme,
  navigation.pdfAnnotations,
  navigation.pdfSavesAnnotations,
  tabs.newTabPage,
  navigation.findInPage,
  navigation.zoom,
  navigation.zoomPerSite,
  tabs.reopenClosedTab,
  navigation.pageDialogs,
  navigation.permissionRequests,
  permissions.answeredOnce,
  permissions.undescribedForTheVisit,
  permissions.rememberedAllow,
  permissions.rememberedBlock,
  permissions.privateRemembered,
  permissions.blockedPopups,
  sites.listsCookiesAndStorage,
  sites.deletesOneCookie,
  sites.deletesSiteData,
  sites.blockAndReset,
  sites.fromLockCard,
  sites.blockedForEverySite,
  privacy.gpcEverywhere,
  privacy.privacySettingsApply,
  privacy.privacySettingsPage,
  privacy.thirdPartyCookiesBlocked,
  privacy.trackingParametersStripped,
  sponsorblock.sponsorBlockOffSendsNothing,
  sponsorblock.sponsorBlockSkipsAndUndoes,
  sponsorblock.sponsorBlockButtonAndKey,
  sponsorblock.sponsorBlockMutes,
  sponsorblock.sponsorBlockSettings,
  sponsorblock.sponsorBlockFollowsSpaNavigation,
  sponsorblock.sponsorBlockHighlightAndLabel,
  sponsorblock.sponsorBlockWithoutPlayer,
  sponsorblock.sponsorBlockSessionsApart,
  layout.compactSidebar,
  layout.compactShortcutGlides,
  layout.compactSidebarPeeks,
  layout.topBarAndSidebarSide,
  layout.everyOwnLayout,
  workspaces.keepOwnTabs,
  workspaces.tabSearch,
  menus.tabMenuPins,
  menus.sidebarMenus,
  menus.keyboardMenus,
  surface.menuFinalSize,
  surface.warmMenuOnScreen,
  surface.suggestionsOpenUnderTheirVeil,
  surface.clicksAfterMenuCloses,
  surface.compactMenusOverPage,
  menus.settingItemMenus,
  menus.pageMenus,
  menus.pageSource,
  menus.copyImage,
  devtools.inspectDocks,
  menus.addressBarMenu,
  layout.splitView,
  layout.pageFullscreen,
  layout.windowFullscreen,
  layout.keyboardLockSaid,
  layout.keyboardLockRefused,
  search.historySuggestions,
  settings.lightTheme,
  settings.themeSwitch,
  settings.themeEditor,
  security.uiPageStays,
  search.javascriptIsSearched,
  search.credentialsNotOpened,
  search.customEngines,
  search.remoteSuggestions,
  search.defaultEngineRemoved,
  downloads.sanitizedName,
  files.noPortalNotice,
  files.portalChooses,
  downloads.printSavesPdf,
  downloads.savePageMhtml,
  downloads.pageKeepsSaveAndBookmarkChords,
  groups.groupLifecycle,
  groups.groupDrag,
  groups.rowsHoldStillForGroup,
  dragdrop.highlightFollowsDrag,
  groups.highlightStaysForGroup,
  groups.folderCollapse,
  groups.folderKeyboard,
  groups.folderDrags,
  groups.linksFormGroups,
  groups.linkSetting,
  groups.linkFromPinned,
  groups.linkFromPrivate,
  groups.linksNeedClick,
  groups.groupToNewWindow,
  workspaces.workspaceLifecycle,
  workspaces.tabDraggedToWorkspace,
  workspaces.groupDraggedToWorkspace,
  workspaces.deleteWorkspace,
  sessions.privateTabCookies,
  sessions.privateGroup,
  sessions.privateGroupTabToWindow,
  sessions.linkMenusKeepSession,
  sessions.deletedContainerData,
  sessions.containerCookies,
  sessions.workspaceContainer,
  sites.containersApart,
  sessions.protectedContainerRefused,
  notices.placements,
  notices.questionBeforeMessage,
  sessions.deleteContainer,
  sessions.shieldInSessions,
  sessions.dragsKeepSessionAddresses,
  gestures.eventsLogged,
  gestures.shortcuts,
  gestures.reloadBypassingCache,
  gestures.middleClickEmptySpace,
  security.uiClipboardOnlyOnInput,
  security.pagesCannotReadClipboard,
  security.pageCommandsLeaveClipboard,
  gestures.doubleClickEmptySpace,
  gestures.middleClickTab,
  // Not a check: puts back the clipboard and removes the gestures' workspace.
  gestures.cleanUpGestures,
  security.memoryClosed,
  security.lookalikeStopped,
  shield.threatListStops,
  security.dialogFloodStopped,
  sitecards.escapeChordLeavesDialogs,
  sitecards.escapeChordFreesThePage,
  downloads.disguisedPrograms,
  passwords.offerToSave,
  passwords.fillOnSite,
  passwords.manageFromDropdown,
  passwords.generatedPassword,
  passwords.crossOriginFrame,
  passwords.privateTabsNoPasswords,
  passwords.dropdownTakesRealClicks,
  passwords.keptDropdownCloses,
  passwords.fillFailureShown,
  passwords.unlockFromDropdown,
  passwords.passwordOnAnotherSiteLocked,
  passwords.passwordOnAnotherSite,
  passwords.dropdownAboveField,
  passwords.recoveryCode,
  passwords.savedWhileLocked,
  passwords.hintsWhileLocked,
  passwords.tpmAccess,
  passwords.protectedContainerOpens,
  permissions.protectedStreamForgotten,
  passwords.revealAndCopy,
  passwords.cardsStayInTheirWindow,
  passwords.clipboardClearedAfterItsWindow,
  passwords.settingsCardsInTheirColumn,
  passwords.listedNotExported,
  // The importer is Linux-only; it needs the Passwords keyring set up above.
  ...(process.platform === "win32" ? [] : [importer.chromiumProfile, importer.firefoxProfile, importer.startNeedsReview]),
  focus.afterPageMenu,
  focus.afterTabMenu,
  focus.afterSiteCard,
  focus.afterSaveCard,
  focus.afterDropdown,
  focus.afterCardOverLoginField,
  focus.afterSettingsVault,
  focus.afterTpmCard,
  keyboard.f6CyclesRegions,
  keyboard.tabListArrows,
  keyboard.caretBrowsing,
  keyboard.pageHints,
  keyboard.pageHintsUnderCsp,
  keyboard.uiHints,
  keyboard.vimMode,
  keyboard.vimSettings,
  keyboard.highContrast,
  // Plugin hosts exist on Linux only.
  ...(process.platform === "win32" ? [] : [
    plugins.nothingWithoutAGrant,
    plugins.eventsFollowTheGrant,
    plugins.idleUnloadAndWake,
    plugins.hostCgroup,
    plugins.revokedStopsEvents,
    widgets.widgetRendersFramed,
    widgets.textIsTextAndFollowsTheTheme,
    widgets.clickPatchesTheTree,
    widgets.textFieldNamesThePlugin,
    widgets.refusedPatchKeepsTheTree,
    widgets.grantsFollowTheLine,
    widgets.modalOpensFramed,
    widgets.menuChoiceReachesThePlugin,
    widgets.removedCopyIsGone,
    pluginRequests.answeredByGrant,
    pluginRequests.notifyAttributed,
    pluginRequests.settingsCategory,
    pluginRequests.revokedForbidden,
    pluginRequests.timerOutlivesHost,
    pluginCapabilities.menuEntryDelivers,
    pluginCapabilities.noMenuEntryInPrivateTabs,
    pluginCapabilities.pluginListBlocksOnlyWhenOn,
    pluginCapabilities.pluginRulesApplyWhileGranted,
    pluginCapabilities.noListsOrRulesInPrivateTabs,
    pluginCapabilities.pluginAppliesOnlyItsOwnTheme,
    pluginCapabilities.pluginStylesApplyWhileGranted,
    pluginCapabilities.pluginScriptsRunIsolatedWhileGranted,
    pluginCapabilities.pluginMainWorldScriptsNeedTheirOwnGrant,
    pluginCapabilities.pluginScriptsMakeFillsAsk,
    pluginCapabilities.keywordInputReachesOnlyItsPlugin,
    pluginCapabilities.pluginListsDownloadsButNoPrivateOnes,
    pluginCapabilities.pluginShortcutRunsOnlyOnceTurnedOn,
    install.buildAndInstall,
    install.grantsAndRevoke,
    install.sensitiveGrantHolds,
    install.offKeepsCategory,
    install.demoPackage,
    marketplaces.addBrowseInstall,
  ]),
  chromium.optionWaitsForRestart,
  shutdown.secondBrowser,
  // Last before the exit: a site Chromium records again at exit (shutdown.noSitesInPreferences).
  files.pickedBeforeExit,
  shutdown.cleanExit,
  shutdown.noPrivateTraces,
  shutdown.noChromiumHistory,
  shutdown.noSitesInPreferences,
  shutdown.noPlainPasswords,
  ...(process.platform === "win32" ? [] : [install.tamperWhileStopped]),
  // Not a check: puts an answer into Chromium's preferences while the browser is stopped.
  permissions.plantChromiumAnswer,
  // Not a check: writes chrome://flags choices into Local State while the browser is stopped.
  chromium.plantLabFlags,
  shutdown.restart,
  ...(process.platform === "win32" ? [] : [install.disabledAfterTamper, install.uninstallDeletes, marketplaces.notFetchedAtStart]),
  permissions.afterRestart,
  chromium.labFlagsAddNoSwitch,
  chromium.optionAppliedAfterRestart,
  sessions.containerCookiesAfterRestart,
  passwords.sealedContainerCookies,
  shutdown.windowCloseExits,
  shutdown.noSealedTraces,
  shutdown.restart,
  passwords.sealedContainerAfterRestart,
  passwords.lockingClosesSealedTabs,
  passwords.cookiesContainerMovesToEverything,
  passwords.everythingSealsSiteData,
  passwords.tooMuchSiteDataKeepsThePrevious,
  passwords.everythingSiteDataAtExit,
  shutdown.windowCloseExits,
  passwords.noSiteDataTraces,
  settings.oldAppearanceWritten,
  shutdown.restart,
  settings.oldAppearanceMigrated,
  passwords.everythingSiteDataAfterRestart,
  shutdown.windowCloseExits,
  // A start and a clean exit take a snapshot of the settings as they are now.
  shutdown.restart,
  shutdown.windowCloseExits,
  backups.settingsDamaged,
  shutdown.restart,
  backups.settingsRestored,
  backups.exported,
  backups.exportedWithRecoveryCode,
  shutdown.windowCloseExits,
  backups.freshProfile,
  backups.wrongPassphrase,
  backups.importStaged,
  shutdown.windowCloseExits,
  backups.restartImported,
  backups.importedAfterRestart,
  shutdown.windowCloseExits,
  backups.backToProfile,
  // Sync, on two new profiles of its own started in turn; the suite's comes back after.
  sync.start,
  sync.offUntilTurnedOn,
  sync.turnOnFolder,
  sync.wrongCode,
  sync.joinFolder,
  sync.choicesWritten,
  sync.tamperedReported,
  sync.stopAndDelete,
  sync.turnOnWebDav,
  sync.joinWebDav,
  sync.offAfterStop,
  shutdown.windowCloseExits,
  sync.end,
  // The first-run flow, on two new profiles of its own; the suite's comes back after.
  onboarding.newProfile,
  onboarding.shownOverThePages,
  onboarding.keyboard,
  onboarding.keyringPostponed,
  // The importer is Linux-only; it finds the fixture profiles of the importer checks.
  ...(process.platform === "win32" ? [] : [onboarding.importStep]),
  onboarding.themeApplies,
  onboarding.sessionModeSaved,
  onboarding.summaryEnds,
  shutdown.windowCloseExits,
  shutdown.restart,
  onboarding.shownOnce,
  shutdown.windowCloseExits,
  onboarding.secondProfile,
  shutdown.windowCloseExits,
  shutdown.restart,
  onboarding.shownAgainAfterQuit,
  onboarding.skipEnds,
  shutdown.windowCloseExits,
  onboarding.backToProfile,
  // Not a check: chooses a Chromium feature in settings.json while the browser is stopped.
  chromium.chooseWhileStopped,
  shutdown.restartInSafeMode,
  layout.safeModeOwnLayout,
  chromium.safeModeSkipsFeatures,
  sitecards.escapeChordInSafeMode,
  // Restarts and restores the session; needs the Passwords keyring and the Chromium
  // fixture the importer checks above left.
  ...(process.platform === "win32" ? [] : [importer.importedTabsAfterRestart]),
  restore.savedSealed,
  restore.restoredAfterCleanExit,
  restore.restoredAfterKill,
  restore.crashLoopSafeMode,
  restore.restoredWindows,
  // Starts the browser again with the update check pointed at the fixture server.
  updates.restartWithUpdateCheck,
  updates.upToDateShowsNothing,
  updates.refusedManifestsShowNothing,
  updates.newerReleaseShowsNotice,
  updates.requiredUpdateShowsEveryTime,
  updates.turnedOffMakesNoRequest,
  updates.withheldManifestIsReported,
  // Starts the browser again as a copy from an AppImage (simulated), with an
  // installation of the test's own; Linux only.
  ...(process.platform === "win32" ? [] : [
    appimage.prepare,
    appimage.noSandboxRefused,
    appimage.installCardOffered,
    appimage.portableRemembered,
    appimage.settingsShowInstallation,
  ]),
]);
