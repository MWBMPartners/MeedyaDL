// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Tests for Settings > General > Progress Outside the Window (#1603):
 * drawn on a Mac only, off by default, and the choice reaches the settings.
 */

import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useSettingsStore } from '@/stores/settingsStore';
import { ProgressOutsideSection } from './ProgressOutsideSection';

const platform = vi.hoisted(() => ({ current: 'macos' }));
vi.mock('@/hooks/usePlatform', () => ({
  usePlatform: () => ({ platform: platform.current, isLoading: false }),
}));

// Answers each key with its own English text so the test reads the real words.
vi.mock('react-i18next', async () => {
  const en = (await import('../../../../public/locales/en/translation.json')).default as {
    liveProgress: Record<string, string>;
  };
  return {
    useTranslation: () => ({
      t: (key: string) => en.liveProgress[key.replace('liveProgress.', '')] ?? key,
    }),
  };
});

describe('ProgressOutsideSection', () => {
  beforeEach(() => {
    platform.current = 'macos';
  });

  it('is not drawn on Windows or Linux', () => {
    platform.current = 'linux';
    const { container } = render(<ProgressOutsideSection />);
    expect(container).toBeEmptyDOMElement();
    platform.current = 'windows';
    const again = render(<ProgressOutsideSection />);
    expect(again.container).toBeEmptyDOMElement();
  });

  it('is off by default and offers the three choices in plain words', () => {
    render(<ProgressOutsideSection />);
    expect(screen.getByText('Progress Outside the Window')).toBeInTheDocument();
    const select = screen.getByLabelText('Download progress in the menu bar') as HTMLSelectElement;
    expect(select.value).toBe('off');
    const labels = Array.from(select.options).map((o) => o.textContent);
    expect(labels).toEqual(['Off', 'Percentage (42%)', 'Percentage and items left (42% · 3 left)']);
  });

  it('changes the setting on the page', () => {
    render(<ProgressOutsideSection />);
    fireEvent.change(screen.getByLabelText('Download progress in the menu bar'), {
      target: { value: 'percent_and_count' },
    });
    expect(useSettingsStore.getState().settings.menu_bar_progress).toBe('percent_and_count');
  });

  it('offers the progress panel switch, off by default, and it changes the setting', () => {
    render(<ProgressOutsideSection />);
    const toggle = screen.getByRole('switch', {
      name: /Show a small progress panel while downloading/,
    });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    expect(useSettingsStore.getState().settings.progress_panel).toBe(true);
  });
});
