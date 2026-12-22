// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Library Scan page (Phase 5 scaffold, #717).
 *
 * Surfaces the existing `scan_folder_for_manifests` IPC + smart-retry
 * planner infrastructure as a first-class UI flow:
 *
 *   1. User picks a root folder (typically their Music library).
 *   2. The backend recursively scans for `manifest.meedyadl` files
 *      (depth-bounded to 10 — see `scan_folder_for_manifests`).
 *   3. For each found manifest, MeedyaDL diffs the recorded
 *      track list against what's actually on disk and against the
 *      Apple Music API's current `lastModifiedDate`.
 *   4. Items with gaps (missing tracks, format upgrades available,
 *      content updates from Apple) get a "Re-download" action.
 *   5. **MV gap-fill prompt**: when the user clicks Re-download,
 *      a modal asks whether to include music videos:
 *      - if `music_video_companion` is ENABLED in settings, the
 *        prompt confirms "Music videos may be downloaded/updated.
 *        Include?" (Yes = inherit settings; No = audio only for
 *        this item, settings unchanged for others)
 *      - if `music_video_companion` is DISABLED in settings, the
 *        prompt asks "Include music videos in this gap-fill?"
 *        (Yes = enable for this one item only; No = audio only)
 *
 * **This file is the Phase 5a scaffold** — page shell + folder
 * picker + scan results table. The smart-retry diff display
 * (5b/5c), MV gap-fill prompts (5d), per-item override plumbing
 * (5e), and queue-wiring (5f) land in subsequent commits per the
 * tracker (#717). Stub behaviour today: clicking Scan invokes the
 * existing IPC and renders the raw `ScannedManifest` records.
 *
 * @see scan_folder_for_manifests in src-tauri/src/commands/gamdl.rs
 * @see smart_retry_planner in src-tauri/src/services/smart_retry_planner.rs
 * @see check_redownload_status in src-tauri/src/commands/gamdl.rs
 */

import { useState } from 'react';
import {
  FolderOpen,
  AlertCircle,
  CheckCircle2,
  HelpCircle,
  Download,
  Sparkles,
  Layers,
} from 'lucide-react';

import {
  scanFolderForManifests,
  scanEnrichmentGaps,
  type EnrichmentGapReport,
  diffLibraryScanManifest,
  checkLibraryScanFreshness,
  startDownload,
  type ScannedManifest,
  type LibraryScanDiff,
  type LibraryScanFreshness,
} from '@/lib/tauri-commands';
import { useUiStore } from '@/stores/uiStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { MvGapFillModal } from './MvGapFillModal';
import { FillAllGapsButton, FillGapsButton } from './FillGapsButton';
import { LegacyFolderMergeSection } from './LegacyFolderMergeSection';
import { PageHeader } from '@/components/layout';
import { Button } from '@/components/common';
import {
  FOLDER_SCAN_FAILED,
  isCancellation,
  showBackendError,
  showError,
} from '@/lib/errorMessages';
import {
  SECOND_COPY_WARNING,
  buildLibraryRedownloadRequest,
  decideLibraryRedownload,
  shouldWarnAboutSecondCopy,
  type LibraryRedownloadDecision,
} from '@/lib/libraryRedownload';
import { useConfirmation } from '@/lib/useConfirmation';

/**
 * Human-readable label for a canonical codec-registry ID. Used by
 * `DiffBadge`'s `partial_codecs` tooltip so the user sees
 * "AAC, AAC Legacy" rather than the raw `aac-hq, aac-mq` IDs.
 * Falls back to the raw ID for codecs not in the map (forward-compat).
 */
const CODEC_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  alac: 'ALAC',
  'eac3-atmos': 'Dolby Atmos',
  ac3: 'AC3',
  'aac-binaural': 'AAC Binaural',
  'aac-downmix': 'AAC Downmix',
  'aac-hq': 'AAC',
  'aac-mq': 'AAC Legacy',
  'aac-he-mq': 'HE-AAC Legacy',
  'aac-he-hq': 'HE-AAC',
  'aac-he-binaural': 'HE Binaural',
  'aac-he-downmix': 'HE Downmix',
};

/**
 * Turns a codec id from the manifest into a readable name, or returns the id
 * unchanged when it is not in `CODEC_DISPLAY_NAMES`.
 */
function displayCodecName(id: string): string {
  return CODEC_DISPLAY_NAMES[id] ?? id;
}

/**
 * Renders the per-row diff badge for a scanned manifest.
 *
 * Four visual states matching the `LibraryScanDiff` tagged union:
 * - `plan`: amber badge "X of Y missing" — at least one track absent
 * - `partial_codecs` (#766): amber badge "N codec(s) missing" — every
 *   track present in *some* codec but companion-tier variants timed
 *   out and never landed. Tooltip lists the missing codecs.
 * - `all_present`: green badge "All present" — nothing to re-fetch
 * - `not_applicable`: neutral badge "Cannot diff" — manifest old/missing
 * - `undefined` (still loading): subtle "…" placeholder
 *
 * Phase 5c (Apple Music API lastModifiedDate compare) and Phase 5d
 * (MV gap-fill prompt branches) extend this with additional badge
 * states; tracked in #717.
 */
function DiffBadge({ diff }: { diff: LibraryScanDiff | undefined }) {
  if (!diff) {
    return <span className="text-content-tertiary text-xs">…</span>;
  }
  if (diff.kind === 'plan') {
    return (
      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs font-medium bg-status-warning/15 text-status-warning-text">
        <AlertCircle size={12} />
        {diff.missing_tracks} of {diff.total_tracks} missing
      </span>
    );
  }
  if (diff.kind === 'partial_codecs') {
    const codecLabels = diff.missing_codecs.map(displayCodecName).join(', ');
    return (
      <span
        className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs font-medium bg-status-warning/15 text-status-warning-text"
        title={`Every track is present, but the manifest's companion-codec plan still expected: ${codecLabels}. Re-download will fill the codec gaps without re-downloading the primary files.`}
      >
        <Layers size={12} />
        {diff.missing_codecs.length} codec
        {diff.missing_codecs.length === 1 ? '' : 's'} missing
      </span>
    );
  }
  if (diff.kind === 'all_present') {
    return (
      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs font-medium bg-status-success/15 text-status-success-text">
        <CheckCircle2 size={12} />
        All present
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs text-content-tertiary">
      <HelpCircle size={12} />
      Cannot diff
    </span>
  );
}

/**
 * Renders the per-row Apple Music `lastModifiedDate` freshness badge
 * (#717 sub-feature 5c). Only renders for the `updated` case — the
 * `fresh` and `unknown` cases produce no visual element so the
 * Status column doesn't fill with noise for users without MusicKit
 * credentials (the dominant case in practice).
 *
 * Tooltip surfaces the manifest's old date alongside Apple's new
 * one so users can correlate "content updated" with their manual
 * re-download decision.
 */
function FreshnessBadge({ freshness }: { freshness: LibraryScanFreshness | undefined }) {
  if (!freshness || freshness.kind !== 'updated') {
    return null;
  }
  return (
    <span
      className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs font-medium bg-accent/15 text-accent ml-1"
      title={`Apple Music reports a newer lastModifiedDate (${freshness.current_date}) than your manifest (${freshness.manifest_date}). The album may have new tracks, an Atmos mix, or Apple Digital Master certification.`}
    >
      <Sparkles size={12} />
      Content updated
    </span>
  );
}

/**
 * Per-row enrichment-completeness badge (#759 Phase 1). Shows
 * `M/T complete` (green when M == T, amber when M < T) with a
 * tooltip listing every missing stage by display name.
 *
 * Three states:
 * - `undefined` (gap scan still in flight) → faint ellipsis
 * - `missing_count == 0 && unknown_count == 0` → "All complete"
 * - otherwise → "M/T complete" with a missing/unknown breakdown
 *
 * "Unknown" stages are counted separately so a legacy download
 * with no manifest record doesn't get falsely flagged as missing.
 */
function EnrichmentBadge({ report }: { report: EnrichmentGapReport | undefined }) {
  if (!report) {
    return <span className="text-content-tertiary text-xs">…</span>;
  }
  const { missing_count, complete_count, unknown_count, stages } = report;
  const offList = stages
    .filter((s) => s.status === 'off')
    .map((s) => s.label)
    .join('\n  • ');
  const off_count = report.off_count ?? 0;
  const total = stages.length;
  const isComplete = missing_count === 0 && unknown_count === 0;
  if (isComplete) {
    return (
      <span
        className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs font-medium bg-status-success/15 text-status-success-text"
        title={
          off_count > 0
            ? `Every stage that is switched on is complete. Switched off (${off_count}):\n  • ${offList}`
            : `All ${total} enrichment stages complete.`
        }
      >
        <CheckCircle2 size={12} />
        All complete
      </span>
    );
  }
  const missingList = stages
    .filter((s) => s.status === 'missing')
    .map((s) => s.label)
    .join('\n  • ');
  const unknownList = stages
    .filter((s) => s.status === 'unknown')
    .map((s) => s.label)
    .join('\n  • ');
  const tooltip = [
    missing_count > 0 ? `Missing (${missing_count}):\n  • ${missingList}` : null,
    unknown_count > 0
      ? `Cannot be told from the files or the download record (${unknown_count}):\n  • ${unknownList}`
      : null,
    off_count > 0 ? `Switched off, so left alone (${off_count}):\n  • ${offList}` : null,
    `Complete: ${complete_count}/${total}`,
  ]
    .filter(Boolean)
    .join('\n\n');
  return (
    <span
      className="inline-flex items-center gap-1 px-2 py-0.5 rounded-platform-sm text-xs font-medium bg-status-warning/15 text-status-warning-text"
      title={tooltip}
    >
      <AlertCircle size={12} />
      {complete_count}/{total} stages
    </span>
  );
}

/**
 * The Library page: pick a folder, scan it for download records, then show
 * one row per album with badges for missing tracks or codecs, newer Apple
 * Music versions and enrichment gaps, plus a Re-download action.
 *
 * Badges fill in lazily after the scan so the table appears at once.
 */
export function LibraryScanPage() {
  const addToast = useUiStore((s) => s.addToast);
  const mvCompanionEnabled = useSettingsStore((s) => s.settings.music_video_companion);
  // The saved "Overwrite Existing Files" setting: what the download will
  // actually use for an album that was only updated by Apple Music.
  const overwriteSetting = useSettingsStore((s) => s.savedSettings.overwrite);
  const [scanning, setScanning] = useState(false);
  const [results, setResults] = useState<ScannedManifest[] | null>(null);
  /**
   * Per-manifest diff results, keyed by `manifest_path` (which is
   * unique per row). Populated lazily after the scan finishes — each
   * row dispatches its own `diffLibraryScanManifest` call so the
   * table renders immediately and badges fill in as IPCs return.
   */
  const [diffs, setDiffs] = useState<Record<string, LibraryScanDiff>>({});
  /**
   * Per-manifest Apple Music API freshness results (#717/5c).
   * Filled in lazily after the diff IPCs return — each row dispatches
   * its own `checkLibraryScanFreshness` call, but throttled to a
   * concurrency cap so a 1000-album library doesn't fire 1000
   * concurrent HTTP requests at Apple. Map keyed by `manifest_path`.
   */
  const [freshness, setFreshness] = useState<Record<string, LibraryScanFreshness>>({});
  /**
   * Per-row "Re-download gaps" modal state (#717/5d). When set, the
   * MvGapFillModal renders for that manifest. Cleared on confirm /
   * cancel. Single-modal-at-a-time keeps the UX flow predictable.
   */
  /** The row waiting on the "may add a second copy" warning. */
  const [secondCopyFor, setSecondCopyFor] = useState<ScannedManifest | null>(null);
  const secondCopyWarning = useConfirmation({
    title: SECOND_COPY_WARNING.title,
    description: SECOND_COPY_WARNING.description,
    confirmLabel: SECOND_COPY_WARNING.confirmLabel,
    onConfirm: () => {
      setPendingGapFill(secondCopyFor);
      setSecondCopyFor(null);
    },
    onCancel: () => setSecondCopyFor(null),
  });
  const [pendingGapFill, setPendingGapFill] = useState<ScannedManifest | null>(null);
  /**
   * Per-manifest enrichment-gap reports (#759 Phase 1). Filled in
   * lazily after the scan finishes — each row dispatches its own
   * `scanEnrichmentGaps` IPC. The detector is pure filesystem
   * (no network), so all rows can run in parallel. Map keyed by
   * `manifest_path`.
   */
  const [gaps, setGaps] = useState<Record<string, EnrichmentGapReport>>({});
  /**
   * Scans one album's gaps again, e.g. after "Fill gaps" finished. Looks the
   * row up by its folder, since the fill works on folders.
   */
  const rescanGaps = async (albumDir: string) => {
    const row = results?.find((m) => m.album_dir === albumDir);
    if (!row) return;
    try {
      const report = await scanEnrichmentGaps(albumDir);
      setGaps((prev) => ({ ...prev, [row.manifest_path]: report }));
    } catch (err) {
      console.warn(`Gap scan failed for ${albumDir}: ${err instanceof Error ? err.message : err}`);
    }
  };

  /**
   * Concurrency cap for the per-row Apple Music freshness check
   * (#717/5c). Each call is a single HTTP request to Apple's Catalog
   * API; running more than a handful in parallel risks rate-limit
   * pushback. 5 is a defensible compromise — large libraries (~1000
   * manifests) finish in well under a minute on a typical broadband
   * connection while staying well clear of any documented limit.
   */
  const FRESHNESS_CONCURRENCY = 5;

  /**
   * Throttled per-row freshness dispatcher (#717/5c). Walks the
   * manifests list with at most `FRESHNESS_CONCURRENCY` outstanding
   * IPCs; results merge into the `freshness` state map as each
   * resolves. Per-row failures degrade to a noisy console.warn but
   * don't toast — the IPC already returns `unknown` cleanly for the
   * expected "no MusicKit credentials" case.
   */
  const runFreshnessChecks = async (manifests: ScannedManifest[]) => {
    let cursor = 0;
    const workers = Array.from({ length: FRESHNESS_CONCURRENCY }, async () => {
      while (cursor < manifests.length) {
        const i = cursor++;
        const m = manifests[i];
        if (!m || m.urls.length === 0) continue;
        try {
          const result = await checkLibraryScanFreshness(m.urls[0], m.last_modified_date);
          setFreshness((prev) => ({ ...prev, [m.manifest_path]: result }));
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          console.warn(`Freshness check failed for ${m.album_dir}: ${msg}`);
        }
      }
    });
    await Promise.allSettled(workers);
  };

  /**
   * Confirm-handler for the MV gap-fill modal (#717 sub-feature 5f).
   *
   * Called with the user's chosen `mv_companion_override` value:
   * - `null` → inherit settings (default for normal queue paths)
   * - `true` → force-enable MV companion for this re-download only
   * - `false` → force-disable MV companion for this re-download only
   *
   * Calls `startDownload` with the manifest's source URL plus the
   * override. The backend's enrichment task captures the override at
   * spawn time (#717/5e plumbing) and gates Step 6 / 6b on it.
   *
   * Toast on success/failure; clears the modal state regardless.
   */
  const decisionFor = (m: ScannedManifest): LibraryRedownloadDecision => {
    const diffKind = diffs[m.manifest_path]?.kind;
    return decideLibraryRedownload(
      {
        hasGaps: diffKind === 'plan' || diffKind === 'partial_codecs',
        updated: freshness[m.manifest_path]?.kind === 'updated',
      },
      overwriteSetting
    );
  };

  /**
   * The row's Re-download button. A row enabled only because Apple Music
   * updated the album, with "Overwrite Existing Files" off, queues nothing
   * — the download would fetch nothing — and says why instead.
   */
  const handleRedownloadClick = (m: ScannedManifest) => {
    const decision = decisionFor(m);
    if (decision.kind === 'explain') {
      addToast(decision.message, 'info');
      return;
    }
    // Names changed after the first download: the download writes the
    // plain names, so it may add a second copy. Say so first.
    if (shouldWarnAboutSecondCopy(decision, m.has_labelled_names)) {
      setSecondCopyFor(m);
      secondCopyWarning.open();
      return;
    }
    setPendingGapFill(m);
  };

  // Runs after the music-video question: starts the re-download for the chosen row
  // with the answer as its music-video override, or explains why nothing is needed.
  const handleGapFillConfirm = async (override: boolean | null) => {
    const manifest = pendingGapFill;
    setPendingGapFill(null);
    if (!manifest || manifest.urls.length === 0) {
      return;
    }
    const decision = decisionFor(manifest);
    if (decision.kind === 'explain') {
      addToast(decision.message, 'info');
      return;
    }
    try {
      // Missing songs or copies: fill the gaps only, never replacing a
      // file already there. Only an update: follow the Overwrite setting.
      const result = await startDownload(
        buildLibraryRedownloadRequest(manifest.urls[0], override, decision.kind)
      );
      if (!result.download_id) {
        // Nothing was queued (most often: it is already in the queue).
        addToast(result.duplicate_warning ?? 'Already in the queue — nothing added', 'info');
        return;
      }
      const mvNote =
        override === true ? ' (with music videos)' : override === false ? ' (audio only)' : '';
      addToast(`Re-download queued for ${manifest.album ?? 'this album'}${mvNote}`, 'success');
      if (decision.kind === 'fill_gaps' && decision.note) {
        addToast(decision.note, 'info');
      }
    } catch (err) {
      showBackendError(
        'MeedyaDL could not add that album to the queue again. Try again in a moment.',
        err
      );
    }
  };

  // Picks a folder, scans it, then fills in the diff, freshness and gap badges row by row.
  const handleScan = async () => {
    setScanning(true);
    setDiffs({});
    setFreshness({});
    setGaps({});
    try {
      const manifests = await scanFolderForManifests();
      setResults(manifests);
      addToast(`Scan complete — found ${manifests.length} manifest(s)`, 'success');

      // Phase 5b: dispatch diff IPC for every manifest. Concurrent —
      // the IPC only reads the local disk, it never calls out over the
      // network, so there's nothing on the other end that a burst of
      // requests could overwhelm (no server to rate-limit us, no queue
      // to back up). That's why every row is fired off at once here,
      // unlike the freshness check just below, which does call the
      // Apple Music API per row and is deliberately capped at 5 at a
      // time so it doesn't hammer Apple's servers. Results merge into
      // `diffs` map as each promise resolves.
      void Promise.allSettled(
        manifests.map(async (m) => {
          if (m.urls.length === 0) return;
          try {
            const diff = await diffLibraryScanManifest(m.album_dir, m.urls[0]);
            setDiffs((prev) => ({ ...prev, [m.manifest_path]: diff }));
          } catch (err) {
            // Treat per-row diff failures as `not_applicable`. The
            // user still sees the row + manifest data; missing badge
            // doesn't block them from acting on it.
            const msg = err instanceof Error ? err.message : String(err);
            console.warn(`Diff failed for ${m.album_dir}: ${msg}`);
            setDiffs((prev) => ({
              ...prev,
              [m.manifest_path]: { kind: 'not_applicable' },
            }));
          }
        })
      );

      // Phase 5c: dispatch the Apple Music `lastModifiedDate`
      // freshness check too. UNLIKE the diff IPC, this hits the
      // Apple Music API per row — so we throttle to FRESHNESS_CONCURRENCY
      // simultaneous requests at a time to avoid hammering Apple.
      // The IPC degrades to `unknown` cleanly when the user has no
      // MusicKit credentials (the dominant case in practice), so this
      // is also a no-op for most users.
      void runFreshnessChecks(manifests);

      // #759 Phase 1: per-row enrichment-gap detection. Pure
      // filesystem reads — no network — so all rows run in parallel
      // without throttling. Results merge into `gaps` map as they
      // resolve.
      void Promise.allSettled(
        manifests.map(async (m) => {
          try {
            const report = await scanEnrichmentGaps(m.album_dir);
            setGaps((prev) => ({ ...prev, [m.manifest_path]: report }));
          } catch (err) {
            const msg = err instanceof Error ? err.message : String(err);
            console.warn(`Gap scan failed for ${m.album_dir}: ${msg}`);
          }
        })
      );
    } catch (err) {
      // User cancelled the folder picker, or I/O failure.
      // "cancelled" is the expected user-cancelled-folder-picker
      // path; no message for it (matching the convention used by
      // `useDownloadStore.startDownload`).
      if (!isCancellation(err)) {
        showError(FOLDER_SCAN_FAILED, err);
      }
    } finally {
      setScanning(false);
    }
  };

  return (
    <div className="flex flex-col h-full overflow-y-auto">
      {/* The shared page header, like every other screen. This page used to
          draw its own: a bigger title, different spacing, and its own <h1>. */}
      {/* A one-line subtitle like every other page (polish pass L1). The
          full explanation used to be the subtitle; it ran to four lines at
          the smallest window and pushed the header's divider down, so it
          now opens the page body instead. */}
      <PageHeader
        title="Library Scan"
        subtitle="Find gaps and updates in music MeedyaDL has already downloaded"
      />
      <div className="p-6">
        <p className="mb-4 max-w-prose text-sm text-content-secondary">
          Point MeedyaDL at an existing music library to find downloads that are missing tracks,
          have a higher quality available, or have been updated by Apple Music since you last
          fetched them. Re-download asks only for what is missing and keeps the songs already in the
          folder. An album Apple Music has updated is downloaded again only when “Overwrite Existing
          Files” is on in Settings; files with the same names are then replaced.
        </p>

        <div className="mb-6 flex items-center gap-3">
          {/* The shared Button (polish pass M17); its spinner replaces the
            icon while scanning. Fix 5 (a11y audit): the name starts with
            the exact visible words ("Choose folder & scan") so a
            voice-control command matches, with the extra detail after. */}
          <Button
            variant="primary"
            icon={<FolderOpen size={16} />}
            loading={scanning}
            onClick={handleScan}
            aria-label="Choose folder & scan — opens a folder picker and scans it for manifest files"
          >
            {scanning ? 'Scanning…' : 'Choose folder & scan'}
          </Button>
          {results && (
            <span className="text-sm text-content-secondary">
              {results.length} manifest(s) found
            </span>
          )}
          {results && (
            <FillAllGapsButton
              albumDirs={results
                .filter((m) => (gaps[m.manifest_path]?.missing_count ?? 0) > 0)
                .map((m) => m.album_dir)}
              onDone={(dir) => void rescanGaps(dir)}
            />
          )}
        </div>

        {results === null ? (
          <div className="flex-1 flex items-center justify-center text-content-tertiary text-sm">
            No scan run yet. Click <em className="mx-1">Choose folder &amp; scan</em> to begin.
          </div>
        ) : results.length === 0 ? (
          <div className="flex-1 flex items-center justify-center text-content-tertiary text-sm">
            No <code className="font-mono text-xs">manifest.meedyadl</code> files were found in the
            selected folder. MeedyaDL only writes manifests for downloads it has performed —
            third-party downloads aren't recognised.
          </div>
        ) : (
          <div className="border border-border rounded-platform overflow-hidden">
            <table className="w-full text-sm">
              <thead className="bg-surface-secondary text-content-secondary">
                <tr>
                  <th className="text-left px-4 py-2 font-medium">Artist</th>
                  <th className="text-left px-4 py-2 font-medium">Album</th>
                  <th className="text-right px-4 py-2 font-medium">Tracks</th>
                  <th className="text-right px-4 py-2 font-medium">Files</th>
                  <th className="text-left px-4 py-2 font-medium">Codec</th>
                  <th className="text-left px-4 py-2 font-medium">Enrichment</th>
                  <th className="text-left px-4 py-2 font-medium">Status</th>
                  <th className="text-left px-4 py-2 font-medium">Last download</th>
                  <th className="text-right px-4 py-2 font-medium">Action</th>
                </tr>
              </thead>
              <tbody>
                {results.map((m) => (
                  <tr
                    key={m.manifest_path}
                    className="border-t border-border/40 hover:bg-surface-secondary/50"
                  >
                    <td className="px-4 py-2 truncate max-w-[200px]">{m.artist ?? '—'}</td>
                    <td className="px-4 py-2 truncate max-w-[280px]">{m.album ?? '—'}</td>
                    <td className="px-4 py-2 text-right tabular-nums">{m.track_count}</td>
                    <td className="px-4 py-2 text-right tabular-nums">{m.audio_file_count}</td>
                    <td className="px-4 py-2 uppercase text-xs text-content-secondary">
                      {m.current_codec ?? '—'}
                    </td>
                    <td className="px-4 py-2">
                      <EnrichmentBadge report={gaps[m.manifest_path]} />
                    </td>
                    <td className="px-4 py-2">
                      <DiffBadge diff={diffs[m.manifest_path]} />
                      <FreshnessBadge freshness={freshness[m.manifest_path]} />
                    </td>
                    <td className="px-4 py-2 text-xs text-content-tertiary">
                      {m.downloaded_at ? new Date(m.downloaded_at).toLocaleDateString() : '—'}
                    </td>
                    <td className="px-4 py-2 text-right">
                      {(gaps[m.manifest_path]?.missing_count ?? 0) > 0 && (
                        <span className="mr-2 inline-block">
                          <FillGapsButton
                            albumDir={m.album_dir}
                            albumName={m.album ?? m.album_dir}
                            onDone={(dir) => void rescanGaps(dir)}
                          />
                        </span>
                      )}
                      {/*
                      Re-download action (#717 sub-feature 5f). Three
                      cases enable it:
                      - The disk-vs-manifest diff came back `plan` (at
                        least one track missing locally).
                      - The disk-vs-manifest diff came back
                        `partial_codecs` (every track present but a
                        companion-tier variant the user configured at
                        download time has no matching files on disk —
                        e.g. companion AAC tiers timed out after
                        primary Atmos landed; #766).
                      - The Apple Music API freshness check came back
                        `updated` (content has changed upstream — added
                        tracks, Atmos mix, ADM certification, etc.).
                      `all_present` + `unknown`/`fresh` rows have
                      nothing actionable and stay quiet.
                      Click opens the MV gap-fill modal (5d) which then
                      enqueues with the chosen mv_companion_override (5e).
                    */}
                      {(diffs[m.manifest_path]?.kind === 'plan' ||
                        diffs[m.manifest_path]?.kind === 'partial_codecs' ||
                        freshness[m.manifest_path]?.kind === 'updated') && (
                        <Button
                          variant="primary"
                          size="xs"
                          icon={<Download size={12} />}
                          onClick={() => handleRedownloadClick(m)}
                          aria-label={`Re-download ${m.album ?? 'this album'}`}
                        >
                          Re-download
                        </Button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {/*
        MV gap-fill confirmation modal (#717/5d). Single instance for
        the page; `pendingGapFill` controls visibility + which manifest
        is being acted on. Branches on the user's global
        `music_video_companion` setting to ask the right question.
      */}
        <MvGapFillModal
          open={pendingGapFill !== null}
          onClose={() => setPendingGapFill(null)}
          onConfirm={handleGapFillConfirm}
          mvCompanionEnabledInSettings={mvCompanionEnabled}
          manifest={pendingGapFill}
          mode={
            pendingGapFill && decisionFor(pendingGapFill).kind === 'refresh'
              ? 'refresh'
              : 'fill_gaps'
          }
        />
        {secondCopyWarning.modal}

        {/*
        Phase 5 follow-ups tracked in #717:
        - 5b: Smart-retry diff per row (compare manifest tracks vs disk)
        - 5c: lastModifiedDate diff against Apple Music API (content-update detection)
        - 5d: MV gap-fill modal (two prompt branches per settings)
        - 5e: Per-item music_video_companion override on QueueItem
        - 5f: "Re-download gaps" action button per row → enqueue with override
      */}

        {/* #789: legacy sibling-folder merge for pre-#528 downloads.
          Independent of the manifest scan above — owns its own
          folder picker + state because the merge flow runs whether
          or not the user has any .meedyadl manifests. */}
        <LegacyFolderMergeSection />
      </div>
    </div>
  );
}
