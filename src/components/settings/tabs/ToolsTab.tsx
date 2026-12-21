/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file ToolsTab.tsx -- External tool management settings tab.
 *
 * Renders the "Tools" tab within the {@link SettingsPage} component.
 * Provides a unified view for managing all external dependencies:
 *
 * ## Section 1: Core Dependencies
 *
 *   Shows the installation status of **Python** (portable runtime) and
 *   **GAMDL** (the Apple Music downloader package). Each has an Install
 *   or Update button. These are the minimum requirements for the app
 *   to function — the download page is gated on both being installed.
 *
 * ## Section 2: External Tools
 *
 *   Shows all external tool dependencies (FFmpeg, mp4decrypt, N_m3u8DL-RE,
 *   MP4Box) with:
 *     - Status icon (green check / red X / grey alert)
 *     - Tool name + Required/Optional badge + System badge
 *     - Version string (if installed)
 *     - Install button (if missing)
 *     - Reinstall button (if installed) -- asks first, then runs the same
 *       install as Install. See the comment above `reinstallTarget` below
 *       for why it exists.
 *     - Custom path override (FilePickerButton)
 *
 *   "Check All" refreshes statuses; "Install All Missing" installs
 *   missing tools sequentially (same pattern as the setup wizard's
 *   DependenciesStep).
 *
 * ## Section 3: Directories
 *
 *   Temp directory configuration (moved from the former PathsTab).
 *
 * ## Store Connections
 *
 * - **dependencyStore**: `python`, `gamdl`, `tools`, `checkAll`,
 *   `installPython`, `installGamdl`, `installTool`, operation flags.
 * - **settingsStore**: `settings.*_path` fields for tool path overrides,
 *   `settings.temp_path` for the temp directory.
 *
 * @see {@link ../SettingsPage.tsx}            -- Parent container
 * @see {@link @/stores/dependencyStore.ts}    -- Dependency status store
 * @see {@link @/stores/settingsStore.ts}      -- Settings store
 * @see {@link ../../setup/steps/DependenciesStep.tsx} -- Setup wizard equivalent
 */

import { useCallback, useEffect, useRef } from 'react';

import {
  CheckCircle,
  XCircle,
  Download,
  AlertCircle,
  RefreshCw,
  ChevronRight,
  RotateCcw,
} from 'lucide-react';

import {
  installGamdlVersion,
  gamdlInstalledWithoutCheck,
  getGamdlWrapperNote,
  getGamdlSupportWindow,
  type GamdlSupportWindow,
  createBackup,
  listBackups,
  restoreFromBackup,
  deleteBackup,
  type BackupEntry,
} from '@/lib/tauri-commands';
import { useDependencyStore } from '@/stores/dependencyStore';
import { useUiStore } from '@/stores/uiStore';
// `useSettingsStore` retained — the per-tool path map (TOOL_PATH_KEYS)
// uses RUNTIME-keyed lookups (`settings[key as keyof ...]`), which
// can't be expressed via `useSettingsField`'s compile-time-keyed
// signature. `useSettingsField` is used below for the one statically-
// keyed field (`temp_path`).
import { useSettingsStore } from '@/stores/settingsStore';
import { installGamdlWithConsent } from '@/stores/gamdlConsentStore';
import { useSettingsField } from '@/hooks/useSettingsField';
import { useConfirmation } from '@/lib/useConfirmation';
import { withErrorToast } from '@/lib/withErrorToast';
import { sourceLabel } from '@/lib/pm-source';

import {
  Button,
  ExpandChevron,
  IconButton,
  Input,
  LoadingSpinner,
  FilePickerButton,
  InlineError,
  SettingsSection,
  Modal,
} from '@/components/common';

import { useState } from 'react';
import { GAMDL_INSTALL_FAILED, explainError, showError } from '@/lib/errorMessages';
import { GamdlFourNote } from '@/components/settings/GamdlFourNote';
import { useGamdlCapabilities } from '@/hooks/useGamdlCapabilities';

/** Tools GAMDL 4 no longer uses; MeedyaDL itself still uses FFmpeg and MediaInfo. */
const NOT_USED_BY_GAMDL_FOUR = new Set(['mp4decrypt', 'N_m3u8DL-RE', 'MP4Box']);

/**
 * Maps tool names from the dependency store to their corresponding
 * settings path keys. Used to connect each tool's custom path override
 * FilePickerButton to the correct settings field.
 */
const TOOL_PATH_KEYS: Record<string, string> = {
  FFmpeg: 'ffmpeg_path',
  mp4decrypt: 'mp4decrypt_path',
  'N_m3u8DL-RE': 'nm3u8dlre_path',
  MP4Box: 'mp4box_path',
  MediaInfo: 'mediainfo_path',
};

/**
 * User-friendly descriptions for each tool's custom path override.
 */
const TOOL_PATH_DESCRIPTIONS: Record<string, string> = {
  // Plain words first (polish pass L8); each says what the tool does for
  // you, then where in Settings it is chosen, if anywhere.
  FFmpeg: 'Converts and packages audio and video. Needed for most downloads.',
  mp4decrypt: 'Unlocks the protected files Apple Music sends (part of Bento4).',
  'N_m3u8DL-RE':
    'Fetches audio and video. Used when Settings > Advanced > Download Mode is set to N_m3u8DL-RE.',
  MP4Box:
    'Packages music videos into their final file (part of GPAC). Used when Settings > Advanced > Remux Mode is set to MP4Box.',
  MediaInfo:
    'Works out exactly which format each downloaded file is in, such as Dolby Atmos, AC-3, ALAC or AAC.',
};

/**
 * ToolsTab -- Renders the Tools settings tab.
 *
 * Merges tool installation management (from DependenciesStep) with custom
 * path overrides (from the former PathsTab) into a single unified view.
 */
export function ToolsTab() {
  // --- Dependency store ---
  const python = useDependencyStore((s) => s.python);
  const { capabilities: gamdlCaps } = useGamdlCapabilities();
  const gamdl = useDependencyStore((s) => s.gamdl);
  const tools = useDependencyStore((s) => s.tools);
  const isChecking = useDependencyStore((s) => s.isChecking);
  const isInstalling = useDependencyStore((s) => s.isInstalling);
  const installingName = useDependencyStore((s) => s.installingName);
  const checkAll = useDependencyStore((s) => s.checkAll);
  const installPython = useDependencyStore((s) => s.installPython);
  const installGamdl = useDependencyStore((s) => s.installGamdl);
  const installTool = useDependencyStore((s) => s.installTool);
  const depError = useDependencyStore((s) => s.error);

  // --- Settings store ---
  // Full settings snapshot retained for the dynamic-keyed tool path
  // map (getToolPath/setToolPath below).
  const settings = useSettingsStore((s) => s.settings);
  const updateSettings = useSettingsStore((s) => s.updateSettings);
  // Statically-keyed Directories field.
  const tempPath = useSettingsField('temp_path');

  // --- Local state: which tools have their path override expanded ---
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(new Set());

  /** Toggle the custom path override section for a tool */
  const togglePathExpanded = (toolName: string) => {
    setExpandedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(toolName)) {
        next.delete(toolName);
      } else {
        next.add(toolName);
      }
      return next;
    });
  };

  /** Check all dependency statuses on mount */
  useEffect(() => {
    checkAll();
  }, [checkAll]);

  // --- Reinstall (#1225) ---
  //
  // Every installed tool row has a Reinstall button. Before this, a tool
  // that was present and started, but reported an error instead of its
  // version, counted as installed -- so its row had no button at all, and
  // the Updates page could only say "could not check" with nothing the
  // person could press to fix it.
  //
  // It runs exactly what Install runs (the store's `installTool`, which
  // does NOT pass `for_update`): the backend treats that as an install or
  // repair, so it may use a suitable copy already on the computer, or
  // fall back to the MeedyaSuite mirror. And because the backend now keeps
  // a working copy until the new one is shown to start, pressing it can
  // never leave someone worse off than before.
  //
  // It asks first because it can take a while and replaces something that
  // may be working -- not because it is dangerous.
  const [reinstallTarget, setReinstallTarget] = useState<string | null>(null);

  /** Runs the reinstall once confirmed, and says how it went. */
  const runReinstall = async (name: string) => {
    let succeeded = false;
    await withErrorToast(
      async () => {
        await installTool(name);
        succeeded = true;
      },
      {
        successMsg: `${name} has been reinstalled.`,
        // A working copy is never lost (#1225), so the message can say so.
        errorMsg: `MeedyaDL could not reinstall ${name}. If your copy was working, it has been kept. Check your internet connection, then try again.`,
      }
    );
    // `installTool` already refreshes the tool list after a success. After
    // a failure it does not, but the backend may have put the previous
    // copy back (or found it will not start), so ask again rather than
    // leave the rows showing whatever they showed before.
    if (!succeeded) {
      await checkAll();
    }
  };

  // A copy that came from a package manager (Homebrew, APT and so on) is
  // not downloaded again: the install may ask that package manager to
  // update it instead (install_tool_for, Step 0), and for APT, DNF, Snap
  // and MacPorts that can bring up a password prompt. The window says so
  // up front rather than describing a download that will not happen.
  // `sourceLabel` answers "System" for anything that is not a known
  // package manager, including MeedyaDL's own "managed" copies.
  const reinstallSource = tools.find((t) => t.name === reinstallTarget)?.source ?? null;
  const reinstallManager =
    reinstallSource && sourceLabel(reinstallSource) !== 'System'
      ? sourceLabel(reinstallSource)
      : null;

  const confirmReinstall = useConfirmation({
    title: reinstallTarget ? `Reinstall ${reinstallTarget}?` : 'Reinstall this tool?',
    description: reinstallManager ? (
      <p>
        This copy of {reinstallTarget ?? 'this tool'} came from {reinstallManager}. MeedyaDL may ask{' '}
        {reinstallManager} to update it, which can ask for your password. If your copy will not
        start afterwards, MeedyaDL tells you.
      </p>
    ) : (
      // "Kept" is promised only when it is true. The backend keeps the
      // current copy only when that copy starts and reports a version it
      // recognises (within 30 seconds) -- one that prints something else is
      // treated as not working and is not kept (install_tool_for in
      // dependency_manager.rs). This used to say "If the new copy will not
      // start, your current copy is kept", which was not true in that case.
      <p>
        MeedyaDL will download {reinstallTarget ?? 'this tool'} again, or use a suitable copy
        already on your computer. If your current copy starts and reports a version MeedyaDL
        recognises, and the new copy does not, your current copy is kept.
      </p>
    ),
    confirmLabel: 'Reinstall',
    // Started, not awaited: the confirmation closes straight away and the
    // row's own button shows the progress, as Install does. Awaiting here
    // would hold the dialog open for the whole download.
    onConfirm: () => {
      if (reinstallTarget) {
        void runReinstall(reinstallTarget);
      }
    },
    onCancel: () => setReinstallTarget(null),
  });

  /** Opens the confirmation for one tool's Reinstall button. */
  const requestReinstall = (name: string) => {
    setReinstallTarget(name);
    confirmReinstall.open();
  };

  /** Install all missing required tools sequentially. */
  const handleInstallAll = async () => {
    const missing = tools.filter((t) => !t.installed && t.required);
    for (const tool of missing) {
      try {
        await installTool(tool.name);
      } catch {
        /* Continue with next tool */
      }
    }
  };

  const missingCount = tools.filter((t) => !t.installed && t.required).length;

  /**
   * Gets the current custom path value for a tool from settings.
   * Returns the settings value or null if not configured.
   */
  const getToolPath = (toolName: string): string | null => {
    const key = TOOL_PATH_KEYS[toolName];
    if (!key) return null;
    const value = settings[key as keyof typeof settings];
    if (typeof value === 'string' && value.length > 0) return value;
    return null;
  };

  /**
   * Updates the custom path for a tool in settings.
   */
  const setToolPath = (toolName: string, path: string | null) => {
    const key = TOOL_PATH_KEYS[toolName];
    if (!key) return;
    updateSettings({ [key]: path });
  };

  return (
    <div className="space-y-3">
      {/* ============================================================ */}
      {/* Section: Core Dependencies                                    */}
      {/* ============================================================ */}
      <SettingsSection
        title="Core Dependencies"
        description="Python and GAMDL are required for the app to function. They are automatically installed during first-time setup."
      >
        {isChecking && !python && !gamdl ? (
          <LoadingSpinner label="Checking dependencies…" />
        ) : (
          <div className="space-y-2">
            {/* Python status. Fix 7 (a11y audit): colour alone used to
                carry the installed/missing signal -- add a
                visually-hidden word so it's not silent to a screen
                reader. */}
            {python && (
              <div className="flex items-center gap-3 p-3 rounded-platform border border-border-light bg-surface-elevated">
                {python.installed ? (
                  <>
                    <CheckCircle
                      size={18}
                      className="text-status-success flex-shrink-0"
                      aria-hidden="true"
                    />
                    <span className="sr-only">Installed: </span>
                  </>
                ) : (
                  <>
                    <XCircle
                      size={18}
                      className="text-status-error flex-shrink-0"
                      aria-hidden="true"
                    />
                    <span className="sr-only">Not installed: </span>
                  </>
                )}
                <div className="flex-1 min-w-0">
                  <span className="text-sm font-medium text-content-primary">Python</span>
                  {python.version && (
                    <p className="text-xs text-content-secondary">v{python.version}</p>
                  )}
                </div>
                {!python.installed && (
                  <Button
                    variant="secondary"
                    size="sm"
                    icon={<Download size={14} />}
                    loading={isInstalling && installingName === 'Python'}
                    disabled={isInstalling}
                    onClick={() => installPython()}
                  >
                    Install
                  </Button>
                )}
              </div>
            )}

            {/* GAMDL status. Fix 7 (a11y audit): same fix as Python above. */}
            {gamdl && (
              <div className="flex items-center gap-3 p-3 rounded-platform border border-border-light bg-surface-elevated">
                {gamdl.installed ? (
                  <>
                    <CheckCircle
                      size={18}
                      className="text-status-success flex-shrink-0"
                      aria-hidden="true"
                    />
                    <span className="sr-only">Installed: </span>
                  </>
                ) : (
                  <>
                    <XCircle
                      size={18}
                      className="text-status-error flex-shrink-0"
                      aria-hidden="true"
                    />
                    <span className="sr-only">Not installed: </span>
                  </>
                )}
                <div className="flex-1 min-w-0">
                  <span className="text-sm font-medium text-content-primary">GAMDL</span>
                  {gamdl.version && (
                    <p className="text-xs text-content-secondary">v{gamdl.version}</p>
                  )}
                </div>
                {!gamdl.installed && (
                  <Button
                    variant="secondary"
                    size="sm"
                    icon={<Download size={14} />}
                    loading={isInstalling && installingName === 'GAMDL'}
                    disabled={isInstalling}
                    onClick={() => installGamdl()}
                  >
                    Install
                  </Button>
                )}
              </div>
            )}
          </div>
        )}
      </SettingsSection>

      {/* ============================================================ */}
      {/* Section: GAMDL Version Management (#522)                      */}
      {/* ============================================================ */}
      {gamdl?.installed && (
        <GamdlVersionManagement
          installedVersion={gamdl.version ?? null}
          classification={gamdl.classification ?? null}
          knownBadMessage={gamdl.known_bad_message ?? null}
        />
      )}

      {/* ============================================================ */}
      {/* Section: External Tools                                       */}
      {/* ============================================================ */}
      <SettingsSection
        title="External Tools"
        description="Required tools must be installed for downloads to work. To use a copy of a tool that you installed yourself, open it with the arrow on its right."
      >
        {/* Action buttons */}
        <div className="flex gap-2 mb-3">
          <Button
            variant="secondary"
            size="sm"
            icon={<RefreshCw size={14} />}
            loading={isChecking}
            onClick={checkAll}
          >
            Check All
          </Button>
          {missingCount > 0 && (
            <Button
              variant="primary"
              size="sm"
              icon={<Download size={14} />}
              loading={isInstalling}
              onClick={handleInstallAll}
            >
              {isInstalling
                ? `Installing ${installingName}…`
                : `Install All (${missingCount} missing)`}
            </Button>
          )}
        </div>

        {/* Tool list */}
        {isChecking && tools.length === 0 ? (
          <LoadingSpinner label="Checking tools…" />
        ) : (
          <div className="space-y-2">
            {tools.map((tool) => {
              const pathKey = TOOL_PATH_KEYS[tool.name];
              const isExpanded = expandedPaths.has(tool.name);
              const customPath = getToolPath(tool.name);
              const description = TOOL_PATH_DESCRIPTIONS[tool.name] || '';
              const placeholder = 'Using managed version';

              return (
                <div
                  key={tool.name}
                  className="rounded-platform border border-border-light bg-surface-elevated overflow-hidden"
                >
                  {/* Tool row */}
                  <div className="flex items-center gap-3 p-3">
                    {/* Status icon. Fix 7 (a11y audit): same fix as
                        Python/GAMDL above -- colour alone used to
                        carry installed/missing/optional. */}
                    {tool.installed ? (
                      <>
                        <CheckCircle
                          size={18}
                          className="text-status-success flex-shrink-0"
                          aria-hidden="true"
                        />
                        <span className="sr-only">Installed: </span>
                      </>
                    ) : tool.required ? (
                      <>
                        <XCircle
                          size={18}
                          className="text-status-error flex-shrink-0"
                          aria-hidden="true"
                        />
                        <span className="sr-only">Missing (required): </span>
                      </>
                    ) : (
                      <>
                        <AlertCircle
                          size={18}
                          className="text-content-tertiary flex-shrink-0"
                          aria-hidden="true"
                        />
                        <span className="sr-only">Missing (optional): </span>
                      </>
                    )}

                    {/* Tool info */}
                    <div className="flex-1 min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-medium text-content-primary">
                          {tool.name}
                        </span>
                        {tool.required ? (
                          // Neutral, not the error colour (polish pass L3): it was red on
                          // every healthy tool. A missing tool is shown by the icon on the left.
                          <span className="text-2xs font-medium px-1.5 py-0.5 rounded-full bg-surface-secondary text-content-secondary">
                            Required
                          </span>
                        ) : (
                          <span className="text-2xs font-medium px-1.5 py-0.5 rounded-full bg-surface-secondary text-content-tertiary">
                            Optional
                          </span>
                        )}
                        {tool.source === 'system' && (
                          /* `bg-accent-primary` / `text-accent-primary`
                           * were never defined colours -- this badge had
                           * no background and unstyled text. `bg-accent`
                           * is the real token; `text-accent-hover` is its
                           * darkened-for-text sibling (plain `text-accent`
                           * falls short of 4.5:1 as small text). */
                          <span className="text-2xs font-medium px-1.5 py-0.5 rounded-full bg-accent/10 text-accent-hover">
                            System
                          </span>
                        )}
                        {customPath && (
                          <span className="text-2xs font-medium px-1.5 py-0.5 rounded-full bg-amber-500/10 text-amber-600 dark:text-amber-400">
                            Custom
                          </span>
                        )}
                      </div>
                      {tool.version && (
                        <p className="text-xs text-content-secondary">v{tool.version}</p>
                      )}
                    </div>

                    {/* Install button (missing required tools) or Set Path
                        (missing optional tools that have no auto-install) */}
                    {!tool.installed && tool.required && (
                      <Button
                        variant="secondary"
                        size="sm"
                        icon={<Download size={14} />}
                        loading={isInstalling && installingName === tool.name}
                        disabled={isInstalling}
                        onClick={() => installTool(tool.name)}
                      >
                        Install
                      </Button>
                    )}
                    {/* Reinstall: every installed tool, required or not --
                        see the comment on `reinstallTarget` above. */}
                    {tool.installed && (
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={<RotateCcw size={14} />}
                        loading={isInstalling && installingName === tool.name}
                        disabled={isInstalling}
                        onClick={() => requestReinstall(tool.name)}
                        aria-label={`Reinstall ${tool.name}`}
                      >
                        Reinstall
                      </Button>
                    )}
                    {!tool.installed && !tool.required && pathKey && (
                      <Button
                        variant="secondary"
                        size="sm"
                        icon={<ChevronRight size={14} />}
                        onClick={() => {
                          if (!expandedPaths.has(tool.name)) {
                            togglePathExpanded(tool.name);
                          }
                        }}
                      >
                        Set Path
                      </Button>
                    )}

                    {/* Expand/collapse for custom path.
                        Fix 6 (a11y audit): aria-expanded says whether
                        the panel below is open; aria-label mirrors the
                        title since the button has no visible text of
                        its own for its accessible name to fall back on. */}
                    {pathKey && (
                      <IconButton
                        size="sm"
                        onClick={() => togglePathExpanded(tool.name)}
                        label={`Use your own copy of ${tool.name}`}
                        aria-expanded={isExpanded}
                        icon={<ExpandChevron open={isExpanded} size={16} />}
                      />
                    )}
                  </div>

                  {/* Custom path override (expandable) */}
                  {isExpanded && pathKey && (
                    <div className="px-3 pb-3 pt-0 border-t border-border-light">
                      <p className="text-xs text-content-secondary mt-2 mb-2">{description}</p>
                      <GamdlFourNote
                        show={gamdlCaps.gamdl_v4 && NOT_USED_BY_GAMDL_FOUR.has(tool.name)}
                      >
                        Apple Music downloads do not use this tool; GAMDL 4 does this work itself.
                        Keep it installed if you might go back to GAMDL 3.
                      </GamdlFourNote>
                      <FilePickerButton
                        label="Your Own Copy"
                        description="Choose a copy of this tool that you installed yourself. Leave empty to use the copy MeedyaDL installs."
                        value={customPath}
                        onChange={(path) => setToolPath(tool.name, path)}
                        placeholder={placeholder}
                      />
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </SettingsSection>

      {/* Reinstall confirmation (one dialog, shared by every tool row). */}
      {confirmReinstall.modal}

      {/* ============================================================ */}
      {/* Section: Backups (#466)                                       */}
      {/* ============================================================ */}
      <BackupManagement />

      {/* ============================================================ */}
      {/* Section: Directories                                          */}
      {/* ============================================================ */}
      <SettingsSection title="Directories">
        <FilePickerButton
          label="Temp Directory"
          description="Directory for intermediate files during download and processing. Leave empty to use a MeedyaDL subdirectory within the OS default temp directory."
          value={tempPath.value || null}
          onChange={(path) => tempPath.set(path || '')}
          directory
          placeholder="Default: {OS temp}/MeedyaDL"
        />
      </SettingsSection>

      {/* ============================================================ */}
      {/* Error display                                                 */}
      {/* ============================================================ */}
      {depError && (
        <InlineError
          look="box"
          {...explainError(
            'MeedyaDL could not check or install a tool. Check your internet connection, then try again.',
            depError
          )}
        />
      )}
    </div>
  );
}

/**
 * Maps the backend's authoritative `DependencyStatus.classification`
 * value ("supported" | "untested" | "unsupported" | "known-bad") to the
 * badge shape this component renders. Returns `null` for a value this
 * component doesn't recognise (including `null`/`undefined` — e.g. an
 * older cached status from before this field existed, or a transient
 * failure to fetch it), so the caller can fall back to
 * {@link classifyLocally}.
 *
 * `known-bad` renders with the SAME `error` tone as `unsupported` —
 * per review, no new badge colour, reusing the existing warning/error
 * styling already in this file.
 */
function classifyFromBackend(
  classification: string | null | undefined
): { label: string; tone: 'success' | 'warning' | 'error' | 'neutral' } | null {
  switch (classification) {
    case 'supported':
      return { label: 'Supported', tone: 'success' };
    case 'untested':
      return { label: 'Untested', tone: 'warning' };
    case 'unsupported':
      return { label: 'Unsupported', tone: 'error' };
    case 'known-bad':
      return { label: 'Known Issue', tone: 'error' };
    default:
      return null;
  }
}

/**
 * Cheap client-side fallback classification, used ONLY when the
 * backend hasn't supplied `classification` (see {@link classifyFromBackend}).
 * Mirrors `gamdl_capabilities::classify`'s min/max comparison, but — by
 * construction — has no way to know about a specific known-bad release
 * like GAMDL 3.9, because "is this exact release broken" isn't a
 * min/max question. That gap is exactly why the backend classification
 * is preferred whenever it's present.
 */
function classifyLocally(
  v: string | null,
  minimum: string,
  maximumTested: string
): { label: string; tone: 'success' | 'warning' | 'error' | 'neutral' } {
  if (!v) return { label: 'Unknown', tone: 'neutral' };
  if (compareVersions(v, minimum) < 0) return { label: 'Unsupported', tone: 'error' };
  if (compareVersions(v, maximumTested) > 0) return { label: 'Untested', tone: 'warning' };
  return { label: 'Supported', tone: 'success' };
}

/** One install asked for in GAMDL Version Management. */
interface GamdlInstallChoice {
  version: string;
  /** True for the "Install recommended" button, false for a typed version. */
  isRecommended: boolean;
}

/**
 * GAMDL version management section (#522). Renders below Core
 * Dependencies when GAMDL is installed. Lets the user:
 *
 *   - See the support classification for the installed version
 *     (Supported / Untested / Unsupported / Known Issue) compared
 *     against the MeedyaDL-tested window from `tool-versions.toml`.
 *     The classification itself comes from the backend
 *     (`DependencyStatus.classification`, set by `check_gamdl_status`)
 *     rather than being recomputed here — see {@link classifyFromBackend}.
 *     A known-bad release (e.g. GAMDL 3.9, which cannot download
 *     Apple's web AAC formats) additionally shows the backend's
 *     plain-English `known_bad_message` explaining the fault and what
 *     to install instead.
 *   - Click "Install recommended (vX.Y.Z)" to force-reinstall the
 *     recommended version (works for both upgrades AND downgrades —
 *     uses `pip install --force-reinstall` under the hood, unlike the
 *     setup-wizard install button which uses `--upgrade` and can't
 *     downgrade).
 *   - Type a specific version (e.g., "2.9.3") and force-install it.
 *     Goes outside the tested range on purpose — for power-user
 *     rollback / manual-validation scenarios.
 *
 * Both installs first ask the backend whether the chosen version suits the
 * person's wrapper; if it may not, they are warned and asked before anything
 * is installed (`docs/decisions/D-004`). Nothing is blocked.
 *
 * The backend (`install_gamdl_version`) warns rather than refuses for
 * anything the user is entitled to judge for themselves: an older
 * release, or a newer one nobody has tested yet. It DOES refuse two
 * things, because neither is a judgement call — a release we have
 * checked and found broken, and a release that cannot be installed on
 * this machine at all (some platforms are held at an older version
 * because something a newer GAMDL needs is not published for them).
 * Both refusals arrive as an ordinary error toast explaining what to
 * install instead.
 *
 * The version numbers shown here are for THIS machine: on a held-back
 * platform the ceiling and the recommended version both read lower, so
 * the "Install recommended" button always names something installable.
 */
function GamdlVersionManagement({
  installedVersion,
  classification,
  knownBadMessage,
}: {
  installedVersion: string | null;
  /** Backend-computed `DependencyStatus.classification` for GAMDL. */
  classification: string | null;
  /** Backend-computed `DependencyStatus.known_bad_message` for GAMDL. */
  knownBadMessage: string | null;
}) {
  const fetchAll = useDependencyStore((s) => s.checkAll);
  const addToast = useUiStore((s) => s.addToast);
  const [supportWindow, setSupportWindow] = useState<GamdlSupportWindow | null>(null);
  const supportWindowRef = useRef<GamdlSupportWindow | null>(null);
  supportWindowRef.current = supportWindow;
  const [versionInput, setVersionInput] = useState('');
  const [isInstallingRecommended, setIsInstallingRecommended] = useState(false);
  const [isInstallingSpecific, setIsInstallingSpecific] = useState(false);
  /** The install waiting for a yes after a wrapper warning; `null` = none. */
  const [pendingInstall, setPendingInstall] = useState<
    (GamdlInstallChoice & { note: string }) | null
  >(null);

  /** Marks the button that started this install as busy, or not. */
  const setBusy = (choice: GamdlInstallChoice, busy: boolean) => {
    if (choice.isRecommended) setIsInstallingRecommended(busy);
    else setIsInstallingSpecific(busy);
  };

  /** Installs the chosen version and refreshes the status shown. */
  const runInstall = async (choice: GamdlInstallChoice) => {
    setBusy(choice, true);
    try {
      const installed = await installGamdlWithConsent((yes) =>
        installGamdlVersion(choice.version, yes)
      );
      if (!installed) return;
      const label = choice.isRecommended ? ' (recommended)' : '';
      addToast(`GAMDL v${installed}${label} installed successfully.`, 'success');
      if (!choice.isRecommended) setVersionInput('');
      await fetchAll();
    } catch (e) {
      showError(GAMDL_INSTALL_FAILED, e);
    } finally {
      setBusy(choice, false);
    }
  };

  /** Asks about the wrapper first, and installs straight away if there is nothing to ask. */
  const requestInstall = async (choice: GamdlInstallChoice) => {
    setBusy(choice, true);
    let note: string | null;
    try {
      note = await getGamdlWrapperNote(choice.version);
    } catch (e) {
      console.warn('Failed to check the wrapper for GAMDL', e);
      note =
        'MeedyaDL could not check whether your wrapper suits this GAMDL version. If you use ' +
        'the wrapper and it does not suit it, downloads that use the wrapper will stop. If ' +
        'you do not use the wrapper, this does not matter.';
    }
    if (note) {
      // The button stays busy until the person answers.
      setPendingInstall({ ...choice, note });
      confirmWrapper.open();
    } else {
      await runInstall(choice);
    }
  };

  const confirmWrapper = useConfirmation({
    title: 'Check your Wrapper first',
    description: <p>{pendingInstall?.note}</p>,
    confirmLabel: 'Install anyway',
    onConfirm: () => {
      // Not awaited: the dialog closes and the button shows the progress.
      if (pendingInstall) void runInstall(pendingInstall);
      setPendingInstall(null);
    },
    onCancel: () => {
      if (pendingInstall) setBusy(pendingInstall, false);
      setPendingInstall(null);
    },
  });

  /** Asks before swapping a too-new GAMDL for the recommended one (#1585). */
  const confirmPutBack = useConfirmation({
    title: 'Put back the recommended GAMDL?',
    description: (
      <p>
        The GAMDL on this computer is newer than this MeedyaDL can use. MeedyaDL will replace it
        with the recommended version. Nothing is installed unless you say yes.
      </p>
    ),
    confirmLabel: 'Put back',
    onConfirm: () => {
      if (supportWindowRef.current) {
        void requestInstall({ version: supportWindowRef.current.recommended, isRecommended: true });
      } else {
        addToast(
          'MeedyaDL could not find out which GAMDL version it recommends. Check your internet connection and try again.',
          'error'
        );
      }
    },
  });

  /** True when the installed files were never checked against MeedyaDL's list. */
  const [unchecked, setUnchecked] = useState(false);
  useEffect(() => {
    let cancelled = false;
    if (!installedVersion) {
      setUnchecked(false);
      return;
    }
    gamdlInstalledWithoutCheck(installedVersion)
      .then((value) => {
        if (!cancelled) setUnchecked(value === true);
      })
      .catch(() => {
        /* The note is extra information; leave it out if it cannot be read. */
      });
    return () => {
      cancelled = true;
    };
  }, [installedVersion, isInstallingRecommended, isInstallingSpecific]);

  // Fetch the support window once on mount.
  useEffect(() => {
    getGamdlSupportWindow()
      .then(setSupportWindow)
      .catch((e) => console.warn('Failed to load GAMDL support window', e));
  }, []);

  if (!supportWindow) {
    return null;
  }

  const { minimum, maximum_tested, recommended } = supportWindow;

  // Prefer the backend's authoritative classification. Only fall back
  // to the local min/max approximation when the backend hasn't
  // supplied one (e.g. this status was fetched before the field
  // existed) — see both helpers' doc comments above.
  const status =
    classifyFromBackend(classification) ??
    classifyLocally(installedVersion, minimum, maximum_tested);
  const isKnownBad = classification === 'known-bad';

  // A GAMDL 5 or later cannot be run by this build (mirrors the backend's
  // HIGHEST_DRIVABLE_MAJOR): offer the way back instead of a manual reinstall.
  const installedMajor = parseInt((installedVersion ?? '').replace(/^v/i, ''), 10);
  const tooNew = !Number.isNaN(installedMajor) && installedMajor > HIGHEST_DRIVABLE_MAJOR;

  const handleInstallRecommended = () =>
    tooNew ? confirmPutBack.open() : requestInstall({ version: recommended, isRecommended: true });

  const handleInstallSpecific = () => {
    const trimmed = versionInput.trim();
    if (trimmed) void requestInstall({ version: trimmed, isRecommended: false });
  };

  const badgeClass =
    status.tone === 'success'
      ? 'bg-status-success-bg text-status-success-text border-status-success'
      : status.tone === 'warning'
        ? 'bg-status-warning-bg text-status-warning-text border-status-warning'
        : status.tone === 'error'
          ? 'bg-status-error-bg text-status-error-text border-status-error'
          : 'bg-surface-elevated text-content-secondary border-border-light';

  const anyBusy = isInstallingRecommended || isInstallingSpecific;

  return (
    <SettingsSection
      title="GAMDL Version Management"
      description="Roll back to a previous GAMDL version or pin to a specific release. Useful when an upstream upgrade introduces a regression or for manual validation."
    >
      <div className="space-y-3">
        {/* Installed version + support badge */}
        <div className="flex items-center gap-3 p-3 rounded-platform border border-border-light bg-surface-elevated">
          <div className="flex-1 min-w-0">
            <p className="text-sm font-medium text-content-primary">
              Installed: v{installedVersion ?? 'unknown'}
            </p>
            <p className="text-xs text-content-secondary mt-0.5">
              Tested range: v{minimum} – v{maximum_tested} &middot; Recommended: v{recommended}
            </p>
          </div>
          <span className={`text-xs px-2 py-0.5 rounded-full border ${badgeClass}`}>
            {status.label}
          </span>
        </div>

        {/*
         * Known-bad message -- the backend's plain-English explanation
         * of what is actually broken and what to install instead. Only
         * rendered for a genuine "known-bad" classification (never
         * invented client-side); reuses the same error styling as the
         * page's other error box below rather than a new colour.
         */}
        {unchecked && (
          <p className="text-xs text-content-secondary">
            Installed without MeedyaDL&apos;s file check.
          </p>
        )}

        {isKnownBad && knownBadMessage && (
          <div className="p-3 rounded-platform border border-status-error bg-status-error-bg text-sm text-status-error-text">
            {knownBadMessage}
          </div>
        )}

        {tooNew && (
          <div className="p-3 rounded-platform border border-status-warning bg-status-warning-bg text-sm text-status-warning-text">
            This GAMDL is newer than this MeedyaDL can use, so downloads will not start. Use the
            button below to put back the recommended version.
          </div>
        )}

        {/* Install recommended button */}
        <div className="flex items-center gap-2">
          <Button
            variant={installedVersion === recommended ? 'secondary' : 'primary'}
            size="sm"
            icon={<Download size={14} />}
            loading={isInstallingRecommended}
            disabled={anyBusy}
            onClick={handleInstallRecommended}
          >
            {installedVersion === recommended
              ? `Reinstall (v${recommended})`
              : tooNew
                ? `Put back GAMDL v${recommended}`
                : `Install recommended (v${recommended})`}
          </Button>
          {installedVersion === recommended && (
            <span className="text-xs text-content-secondary">
              Already on the recommended version.
            </span>
          )}
        </div>

        {confirmWrapper.modal}
        {confirmPutBack.modal}

        {/* Install specific version input */}
        <div>
          <div className="flex items-end gap-2">
            {/* The shared Input (polish pass M17), in a flex-1 box beside
                the Install button. */}
            <div className="flex-1">
              <Input
                id="gamdl-version-input"
                label="Advanced: install specific version"
                type="text"
                value={versionInput}
                onChange={(e) => setVersionInput(e.target.value)}
                placeholder="e.g. 3.9.1"
                disabled={anyBusy}
                aria-describedby="gamdl-version-help"
              />
            </div>
            <Button
              variant="secondary"
              size="sm"
              loading={isInstallingSpecific}
              disabled={anyBusy || !versionInput.trim()}
              onClick={handleInstallSpecific}
            >
              Install
            </Button>
          </div>
          <p id="gamdl-version-help" className="mt-1 text-xs text-content-tertiary">
            Any PyPI-compatible GAMDL version. Versions outside the tested range install with a
            warning.
          </p>
        </div>
      </div>
    </SettingsSection>
  );
}

/**
 * The newest GAMDL major version this build can run (the backend's
 * `HIGHEST_DRIVABLE_MAJOR` in `gamdl_capabilities.rs`). A Rust test
 * (`the_page_and_the_backend_agree_on_the_highest_drivable_major`) reads this
 * line and fails if the two numbers differ.
 */
const HIGHEST_DRIVABLE_MAJOR = 4;

/**
 * Tiny semver-ish comparator for the support-window badge classification.
 * Returns negative / zero / positive — like `String.localeCompare` but
 * numerically aware so "v3.10" > "v3.9". Mirrors the Rust
 * `gamdl_capabilities::classify` semantics for the visual badge only;
 * the authoritative classification runs server-side on every install.
 */
function compareVersions(a: string, b: string): number {
  const parts = (s: string): number[] =>
    s
      .replace(/^v/i, '')
      .split(/[.\-+]/)
      .map((p) => parseInt(p, 10))
      .filter((n) => !Number.isNaN(n));
  const pa = parts(a);
  const pb = parts(b);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const da = pa[i] ?? 0;
    const db = pb[i] ?? 0;
    if (da !== db) return da - db;
  }
  return 0;
}

/**
 * Backups section (#466). Auto-backup on app exit runs in the
 * background (see `lib.rs::on_window_event`); this UI surfaces the
 * resulting snapshots and lets the user create / restore / delete
 * snapshots on demand.
 *
 * UX rules:
 *   - "Create snapshot" button always available.
 *   - Snapshot list shows newest first, with timestamp / file count /
 *     size and per-entry Restore / Delete buttons.
 *   - Restore prompts a confirmation modal (destructive — overwrites
 *     live state) AND surfaces a "restart MeedyaDL to apply" toast
 *     after success because the in-memory SettingsCache + active
 *     queue lock would otherwise diverge from disk.
 */
function BackupManagement() {
  const addToast = useUiStore((s) => s.addToast);
  const [snapshots, setSnapshots] = useState<BackupEntry[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [restoreTarget, setRestoreTarget] = useState<BackupEntry | null>(null);
  /**
   * Delete confirmation target. This used to be missing entirely: the
   * Delete button (an icon-only "X", right beside Restore) deleted a
   * snapshot on the very first click, while Restore -- sitting right
   * next to it -- already asks first. Only the 10 most recent
   * snapshots are kept, and each one holds settings, queue AND
   * history, so a slipped click aimed at Restore could permanently
   * destroy the one snapshot someone needed, with no way to get it
   * back. `null` = modal closed, mirroring `restoreTarget` above.
   */
  const [deleteTarget, setDeleteTarget] = useState<BackupEntry | null>(null);

  const refresh = useCallback(async () => {
    try {
      const list = await listBackups();
      setSnapshots(list);
    } catch (e) {
      showError('MeedyaDL could not list the saved snapshots. Open this tab again to retry.', e);
      setSnapshots([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleCreate = async () => {
    setBusy(true);
    try {
      const summary = await createBackup();
      addToast(
        `Snapshot created with ${summary.files.length} file${summary.files.length === 1 ? '' : 's'}`,
        'success'
      );
      await refresh();
    } catch (e) {
      showError(
        'MeedyaDL could not take a snapshot. Check there is free space on this computer, then try again.',
        e
      );
    } finally {
      setBusy(false);
    }
  };

  const handleRestoreConfirmed = async () => {
    if (!restoreTarget) return;
    const target = restoreTarget;
    setRestoreTarget(null);
    setBusy(true);
    try {
      const summary = await restoreFromBackup(target.path);
      addToast(
        `Restored ${summary.restored.length} file${summary.restored.length === 1 ? '' : 's'} — please restart MeedyaDL to apply.`,
        'warning'
      );
    } catch (e) {
      showError(
        'MeedyaDL could not restore that snapshot. Try again; the details say what went wrong.',
        e
      );
    } finally {
      setBusy(false);
    }
  };

  /**
   * Runs the actual delete, once the user has confirmed it in the
   * modal below. Deleting a snapshot cannot be undone -- unlike
   * Restore, there's no "restart to apply" step that gives a moment
   * to reconsider; the file on disk is just gone. See the comment on
   * `deleteTarget` above for why this needed a confirmation at all.
   */
  const handleDeleteConfirmed = async () => {
    if (!deleteTarget) return;
    const target = deleteTarget;
    setDeleteTarget(null);
    setBusy(true);
    try {
      await deleteBackup(target.path);
      addToast('Snapshot deleted.', 'info');
      await refresh();
    } catch (e) {
      showError('MeedyaDL could not delete that snapshot. Try again in a moment.', e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsSection
      title="Automatic Snapshots"
      description="MeedyaDL keeps a snapshot of your settings, queue and history each time it closes, and you can take one at any time. Only the 10 most recent are kept."
    >
      <div className="space-y-3">
        <div className="flex items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            icon={<Download size={14} />}
            loading={busy && snapshots !== null}
            disabled={busy}
            onClick={handleCreate}
          >
            Create snapshot now
          </Button>
          <Button
            variant="ghost"
            size="sm"
            icon={<RefreshCw size={14} />}
            onClick={() => refresh()}
          >
            Refresh
          </Button>
        </div>

        {snapshots === null ? (
          <LoadingSpinner label="Loading snapshots…" />
        ) : snapshots.length === 0 ? (
          <p className="text-sm text-content-tertiary">
            No snapshots yet. Click "Create snapshot now" or quit MeedyaDL to take one
            automatically.
          </p>
        ) : (
          <div className="space-y-1.5 max-h-72 overflow-y-auto">
            {snapshots.map((s) => (
              <div
                key={s.path}
                className="flex items-center gap-3 p-2 rounded-platform border border-border-light bg-surface-elevated"
              >
                <div className="flex-1 min-w-0">
                  <p className="text-sm font-medium text-content-primary">
                    {formatSnapshotName(s.name)}
                  </p>
                  <p className="text-xs text-content-tertiary mt-0.5">
                    {s.file_count} file{s.file_count === 1 ? '' : 's'} &middot;{' '}
                    {formatBytes(s.size_bytes)}
                  </p>
                </div>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  onClick={() => setRestoreTarget(s)}
                >
                  Restore
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<XCircle size={14} />}
                  disabled={busy}
                  onClick={() => setDeleteTarget(s)}
                  aria-label={`Delete snapshot ${s.name}`}
                />
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Restore confirmation modal.
          a11y audit Fix 2: this used to be a hand-built `role="dialog"`
          div with no accessible name, no focus moved into it, no Tab
          trap, and no Escape handling -- `aria-modal="true"` told
          assistive tech to treat everything else on the page as hidden
          while the keyboard was still stuck on whatever was behind the
          overlay. The shared `<Modal>` component already handles all of
          that (focus-in on open, Tab trap, Escape, focus restored on
          close, a real accessible name via its title). */}
      <Modal
        open={restoreTarget !== null}
        onClose={() => setRestoreTarget(null)}
        title="Restore from snapshot?"
      >
        {restoreTarget && (
          <>
            <p className="text-sm text-content-secondary mb-4">
              This will overwrite your current settings, queue, and history with the contents of{' '}
              <span className="font-mono">{formatSnapshotName(restoreTarget.name)}</span>. Your
              current state will be lost (unless you create a snapshot first). You'll need to
              restart MeedyaDL for the restore to take effect.
            </p>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setRestoreTarget(null)}>
                Cancel
              </Button>
              <Button variant="primary" onClick={handleRestoreConfirmed}>
                Restore
              </Button>
            </div>
          </>
        )}
      </Modal>

      {/* Delete confirmation modal -- see the comment on `deleteTarget`
          above for why this was missing and why that mattered: this
          button sits right beside Restore, looks nothing like it (an
          icon with no visible text versus a labelled button), and used
          to act on the very first click with nothing to stop a
          mis-click from destroying a snapshot for good. */}
      <Modal
        open={deleteTarget !== null}
        onClose={() => setDeleteTarget(null)}
        title="Delete snapshot?"
      >
        {deleteTarget && (
          <>
            <p className="text-sm text-content-secondary mb-4">
              This will permanently delete{' '}
              <span className="font-mono">{formatSnapshotName(deleteTarget.name)}</span>. This
              cannot be undone.
            </p>
            <p className="text-sm text-content-secondary mb-6">
              Only the 10 most recent snapshots are kept, and each one holds your settings, queue,
              and history together. If this was the snapshot you'd need to undo a mistake, deleting
              it removes that option.
            </p>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setDeleteTarget(null)}>
                Cancel
              </Button>
              <Button variant="primary" onClick={handleDeleteConfirmed}>
                Delete
              </Button>
            </div>
          </>
        )}
      </Modal>
    </SettingsSection>
  );
}

/** Pretty-print a snapshot directory name (YYYYMMDD-HHMMSS) as a
 *  human-friendly local timestamp. Falls back to the raw name on
 *  any parse failure. */
function formatSnapshotName(name: string): string {
  // Expect "YYYYMMDD-HHMMSS"
  const m = /^(\d{4})(\d{2})(\d{2})-(\d{2})(\d{2})(\d{2})$/.exec(name);
  if (!m) return name;
  const [, y, mo, d, h, mi, s] = m;
  // Construct as UTC (matches backup_service::snapshot_dir_name).
  const dt = new Date(Date.UTC(+y, +mo - 1, +d, +h, +mi, +s));
  if (Number.isNaN(dt.getTime())) return name;
  return dt.toLocaleString();
}

/** Format byte count as KB / MB. */
function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
