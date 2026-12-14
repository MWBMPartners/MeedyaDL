// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Tests for the GAMDL upgrade button and wrapper warning (`docs/decisions/D-004`):
 * no warning and no question for people without a wrapper note; a note and a
 * confirmation first when the update changes which wrapper is needed.
 */

import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { GamdlUpgradeButton, WrapperChangeNote } from './GamdlUpgradeButton';
import type { ComponentUpdate } from '@/types';

const NOTE =
  'GAMDL 4.1.1 needs Wrapper v2 1.0.0. Your wrapper reports version 0.0.2. Downloads that use the wrapper will stop until the wrapper is updated to match.';

function makeUpdate(overrides: Partial<ComponentUpdate> = {}): ComponentUpdate {
  return {
    name: 'GAMDL',
    current_version: '4.0.2',
    latest_version: '4.1.1',
    update_available: true,
    is_compatible: true,
    is_untested: false,
    no_compatible_wheel: false,
    description: null,
    release_url: null,
    release_body: null,
    is_prerelease: false,
    tag_name: null,
    pip_package: 'gamdl',
    tool_id: null,
    ...overrides,
  };
}

describe('WrapperChangeNote', () => {
  it('shows the warning text when there is one', () => {
    render(<WrapperChangeNote update={makeUpdate({ wrapper_note: NOTE })} />);
    expect(screen.getByRole('note').textContent).toContain('needs Wrapper v2 1.0.0');
    expect(screen.getByRole('note').textContent).toContain('reports version 0.0.2');
  });

  it('shows nothing for someone without a wrapper note', () => {
    const { container } = render(<WrapperChangeNote update={makeUpdate()} />);
    expect(container.textContent).toBe('');
  });
});

describe('GamdlUpgradeButton', () => {
  it('upgrades straight away when there is no wrapper note', () => {
    const onUpgrade = vi.fn();
    render(<GamdlUpgradeButton update={makeUpdate()} loading={false} onUpgrade={onUpgrade} />);
    fireEvent.click(screen.getByRole('button', { name: /upgrade/i }));
    expect(onUpgrade).toHaveBeenCalledWith(null);
    expect(screen.queryByText(/different Wrapper/i)).toBeNull();
  });

  it('asks first when the update changes which wrapper is needed, and upgrades on confirm', async () => {
    const onUpgrade = vi.fn();
    render(
      <GamdlUpgradeButton
        update={makeUpdate({ wrapper_note: NOTE })}
        loading={false}
        onUpgrade={onUpgrade}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /^upgrade$/i }));
    expect(onUpgrade).not.toHaveBeenCalled();
    expect(screen.getByText('This update needs a different Wrapper')).toBeTruthy();
    expect(screen.getByText(NOTE)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /upgrade anyway/i }));
    await waitFor(() => expect(onUpgrade).toHaveBeenCalledWith(null));
  });

  it('says "may need" when the wrapper version could not be read', () => {
    render(
      <GamdlUpgradeButton
        update={makeUpdate({ wrapper_note: NOTE, wrapper_note_uncertain: true })}
        loading={false}
        onUpgrade={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /^upgrade$/i }));
    expect(screen.getByText('This update may need a different Wrapper')).toBeTruthy();
  });

  it('does not upgrade when the person cancels', () => {
    const onUpgrade = vi.fn();
    render(
      <GamdlUpgradeButton
        update={makeUpdate({ wrapper_note: NOTE })}
        loading={false}
        onUpgrade={onUpgrade}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /^upgrade$/i }));
    fireEvent.click(screen.getByRole('button', { name: /cancel/i }));
    expect(onUpgrade).not.toHaveBeenCalled();
  });

  it('passes the exact version for an untested release', async () => {
    const onUpgrade = vi.fn();
    render(
      <GamdlUpgradeButton
        update={makeUpdate({ is_untested: true })}
        loading={false}
        onUpgrade={onUpgrade}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /upgrade/i }));
    expect(onUpgrade).toHaveBeenCalledWith('4.1.1');
  });
});
