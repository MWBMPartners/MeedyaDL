// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

import { describe, expect, it } from 'vitest';
import * as Sentry from '@sentry/browser';
import { crashReportInitOptions, CONSOLE_INTEGRATION_NAME } from './sentryInitOptions';

describe('crash reporting options keep the old privacy settings', () => {
  const o = crashReportInitOptions('https://k@example.invalid/1', '1.2.3', false);

  it('names exactly the settings that were sent before', () => {
    expect(o.release).toBe('meedyadl@1.2.3');
    expect(o.environment).toBe('production');
    expect(o.sampleRate).toBe(1.0);
    expect(o.tracesSampleRate).toBe(0.2);
    expect(o.attachStacktrace).toBe(false);
    expect(o.maxBreadcrumbs).toBe(100);
  });

  it('switches every "collect more" item off', () => {
    expect(o.dataCollection).toEqual({
      userInfo: false,
      cookies: false,
      httpHeaders: false,
      httpBodies: [],
      urlQueryParams: false,
      graphQL: { document: false, variables: false },
      genAI: { inputs: false, outputs: false },
      mcp: { inputs: false, outputs: false },
      databaseQueryData: false,
    });
  });

  it('cleans every event before it is sent', () => {
    const cleaned = (o.beforeSend as (e: unknown, h: unknown) => unknown)(
      { message: 'failed at /Users/jane/Music' },
      {}
    ) as { message: string };
    expect(cleaned.message).not.toContain('jane');
  });

  it('leaves out the console-message integration and keeps the rest', () => {
    const defaults = Sentry.getDefaultIntegrations({} as never);
    const names = defaults.map((i) => i.name);
    expect(names).toContain(CONSOLE_INTEGRATION_NAME);
    const kept = (o.integrations as (d: typeof defaults) => typeof defaults)(defaults);
    expect(kept.map((i) => i.name)).toEqual(names.filter((n) => n !== CONSOLE_INTEGRATION_NAME));
  });
});
