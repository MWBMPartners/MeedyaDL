// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file The Wrapper URL shown as automatic (#1458).
 *
 * An empty stored "Wrapper URL" means AUTOMATIC: the app works the address
 * out when it needs it, from the wrapper that goes with the installed GAMDL.
 * This helper only works out the same text for the placeholder and for the
 * Test Connection button; the real calculation is
 * `utils::wrapper_address::effective_wrapper_url` on the Rust side, and
 * both are tested against the same cases.
 *
 * This follows the maintainer's recommended answer to decision D2 of issue
 * #1458, which is awaiting confirmation. To revert, make the default
 * `http://127.0.0.1` again and drop this helper's automatic branch.
 */

/** Which wrapper the installed GAMDL works with (`GamdlCapabilities.wrapper_era`). */
export type WrapperEraName = 'v1' | 'v2_http' | 'v2_socket' | 'v2_session';

/** The wrapper's web address when nothing is typed, GAMDL 3.6 to 4.0.x (port 80). */
export const DEFAULT_WRAPPER_URL_V2 = 'http://127.0.0.1';

/** The wrapper's web address when nothing is typed, GAMDL 4.1 and newer (port 8080). */
export const DEFAULT_WRAPPER_URL_SESSION = 'http://127.0.0.1:8080';

/**
 * The wrapper address to use: what the person typed if anything, otherwise
 * the standard address for the wrapper that goes with the GAMDL in use. An
 * unknown GAMDL version (`null` or `undefined`) gets the older default.
 */
export function effectiveWrapperUrl(
  stored: string | undefined,
  era: WrapperEraName | null | undefined
): string {
  const typed = (stored ?? '').trim();
  if (typed) return typed;
  return era === 'v2_session' ? DEFAULT_WRAPPER_URL_SESSION : DEFAULT_WRAPPER_URL_V2;
}
