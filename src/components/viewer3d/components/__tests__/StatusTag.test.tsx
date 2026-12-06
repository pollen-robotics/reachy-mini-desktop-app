import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import StatusTag, { type StatusTagProps } from '../StatusTag';

const standby: StatusTagProps = {
  isActive: true,
  isOn: false,
  isMoving: false,
  robotStatus: 'ready',
  busyReason: null,
};
const control = { action: 'wake', transition: null, error: null, toggle: () => {} } as const;
const render = (props: Partial<StatusTagProps>) =>
  renderToStaticMarkup(<StatusTag {...standby} {...props} />);

describe('sleep and wake in the robot viewport', () => {
  it('shows a sleeping head and offers wake beside the standby status', () => {
    const html = render({ powerControl: control });
    expect(html).toContain('>Standby<');
    expect(html).toMatch(/<button\b[^>]*aria-label="Wake up"/);
    expect(html).toContain('data-state="asleep"');
  });

  it('shows an awake head and offers sleep when telemetry reports enabled motors', () => {
    const html = render({ isOn: true, powerControl: { ...control, action: 'sleep' } });
    expect(html).toContain('>Ready<');
    expect(html).toMatch(/<button\b[^>]*aria-label="Put Reachy to sleep"/);
    expect(html).toContain('data-state="awake"');
  });

  it.each([
    ['wake', 'Waking up…'],
    ['sleep', 'Going to sleep…'],
  ] as const)('keeps the %s transition visible and prevents another click', (transition, label) => {
    const html = render({
      isOn: transition === 'wake',
      powerControl: { ...control, action: null, transition },
    });
    expect(html).toContain(label);
    expect(html).not.toContain('>Ready<');
    expect(html).toMatch(/<button\b[^>]*\bdisabled/);
  });

  it('offers to retry a failed wake even if the first attempt already enabled motors', () => {
    const html = render({ isOn: true, powerControl: { ...control, error: 'Connection lost' } });
    expect(html).toContain('Wake failed');
    expect(html).toMatch(/<button\b[^>]*aria-label="Retry wake up"/);
  });

  it('keeps the plain status when there is no motor reading', () => {
    const html = render({ isOn: null, powerControl: { ...control, action: null } });
    expect(html).toContain('>Connected<');
    expect(html).not.toContain('<button');
  });
});
