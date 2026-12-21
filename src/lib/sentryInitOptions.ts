// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file sentryInitOptions -- the one place the page's crash-reporting
 * settings are written down (#1505).
 *
 * Crash reporting stays exactly as private as it was before the Sentry 11
 * upgrade (D-109 point 4). Version 11 collects more by default (cookies,
 * headers, request bodies, user details, console messages), so every such
 * switch is set here by hand, and a test pins the whole list. Every report
 * still goes through `scrubCrashReportEvent` before it leaves the machine.
 *
 * Only a type is imported from the library, so the test needs no network and
 * the library itself is still loaded on demand by `main.tsx`.
 */

import type { BrowserOptions } from '@sentry/browser';
import { scrubCrashReportEvent } from './crashReportRedaction';

/** The name Sentry 11 gives its console-message integration. */
export const CONSOLE_INTEGRATION_NAME = 'Console';

/**
 * Builds the options handed to `Sentry.init`.
 *
 * @param dsn - the reporting address from the build
 * @param version - the app's version
 * @param isDevelopment - true for a development build
 */
export function crashReportInitOptions(
  dsn: string,
  version: string,
  isDevelopment: boolean
): BrowserOptions {
  return {
    dsn,
    release: `meedyadl@${version}`,
    environment: isDevelopment ? 'development' : 'production',
    sampleRate: 1.0,
    tracesSampleRate: 0.2,
    // Same as before: no extra stack traces, ordinary breadcrumb count.
    attachStacktrace: false,
    maxBreadcrumbs: 100,
    // Nothing about the person, their browser session or their requests.
    dataCollection: {
      userInfo: false,
      cookies: false,
      httpHeaders: false,
      httpBodies: [],
      urlQueryParams: false,
      graphQL: { document: false, variables: false },
      genAI: { inputs: false, outputs: false },
      mcp: { inputs: false, outputs: false },
      databaseQueryData: false,
    },
    // Version 11 adds console messages as breadcrumbs; version 10 did not.
    integrations: (defaults) => defaults.filter((i) => i.name !== CONSOLE_INTEGRATION_NAME),
    // Settings promises a crash report never includes personal data, so
    // every event is cleaned just before it leaves the machine (see
    // `./crashReportRedaction.ts`).
    beforeSend: (event) => scrubCrashReportEvent(event),
  };
}
