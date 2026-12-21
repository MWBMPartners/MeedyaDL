// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file ProgressOutsideSection.tsx -- Settings > General > "Progress Outside
 * the Window" (#1603, D-124, D-145).
 *
 * Mac only. On other systems the two settings still load and save (so a
 * settings file can move between computers) but nothing is drawn and the
 * backend ignores them. Two switches: the menu-bar figure (step A) and the
 * small progress panel (step B).
 */

import { useTranslation } from 'react-i18next';
import { usePlatform } from '@/hooks/usePlatform';
import { useSettingsField } from '@/hooks/useSettingsField';
import { Select, SettingsSection, Toggle } from '@/components/common';
import type { MenuBarProgress } from '@/types';

/** The Progress Outside the Window section of Settings > General. */
export function ProgressOutsideSection() {
  const { t } = useTranslation();
  const { platform } = usePlatform();
  const menuBar = useSettingsField('menu_bar_progress');
  const panel = useSettingsField('progress_panel');

  if (platform !== 'macos') return null;

  const options: { value: MenuBarProgress; label: string }[] = [
    { value: 'off', label: t('liveProgress.optionOff') },
    { value: 'percent', label: t('liveProgress.optionPercent') },
    { value: 'percent_and_count', label: t('liveProgress.optionPercentAndCount') },
  ];

  return (
    <SettingsSection
      title={t('liveProgress.sectionTitle')}
      description={t('liveProgress.sectionDescription')}
    >
      <Select
        label={t('liveProgress.menuBarLabel')}
        description={t('liveProgress.menuBarDescription')}
        options={options}
        value={menuBar.value ?? 'off'}
        onChange={(e) => menuBar.set(e.target.value as MenuBarProgress)}
      />
      <Toggle
        label={t('liveProgress.panelLabel')}
        description={t('liveProgress.panelDescription')}
        checked={panel.value}
        onChange={panel.set}
      />
    </SettingsSection>
  );
}
