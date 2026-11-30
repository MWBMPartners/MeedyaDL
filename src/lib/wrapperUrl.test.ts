// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE for details.

import { describe, expect, it } from 'vitest';
import { effectiveWrapperUrl, type WrapperEraName } from './wrapperUrl';

// These are the same cases as the tests in `utils/wrapper_address.rs`.
describe('effectiveWrapperUrl', () => {
  it('a typed address always wins, with spaces removed', () => {
    const eras: Array<WrapperEraName | null> = [null, 'v2_http', 'v2_session'];
    for (const era of eras) {
      expect(effectiveWrapperUrl(' http://10.0.0.5:80 ', era)).toBe('http://10.0.0.5:80');
      expect(effectiveWrapperUrl('http://127.0.0.1', era)).toBe('http://127.0.0.1');
    }
  });

  it('a blank address follows the wrapper that goes with the GAMDL', () => {
    expect(effectiveWrapperUrl('', 'v2_session')).toBe('http://127.0.0.1:8080');
    expect(effectiveWrapperUrl('  ', 'v2_socket')).toBe('http://127.0.0.1');
    expect(effectiveWrapperUrl('', 'v2_http')).toBe('http://127.0.0.1');
    expect(effectiveWrapperUrl('', null)).toBe('http://127.0.0.1');
    expect(effectiveWrapperUrl(undefined, undefined)).toBe('http://127.0.0.1');
  });
});
