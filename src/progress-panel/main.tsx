// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file Entry point of the small progress panel window (#1603 step B).
 *
 * Sets up the translation system and the theme and accessibility styles the
 * main window uses, then draws `ProgressPanel`. Reads the settings once
 * (and again each time the panel is shown), so the theme, language,
 * high-contrast and colour-blind choices apply here too.
 */

import React from 'react';
import ReactDOM from 'react-dom/client';

import { setUpI18n } from '@/lib/i18n';
import { ProgressPanel } from './ProgressPanel';

import '@/styles/globals.css';
import '@/styles/themes/a11y-high-contrast.css';
import '@/styles/themes/a11y-colour-blind.css';

setUpI18n();

const root = document.getElementById('root');
if (root) {
  ReactDOM.createRoot(root).render(
    <React.StrictMode>
      <ProgressPanel />
    </React.StrictMode>
  );
}
