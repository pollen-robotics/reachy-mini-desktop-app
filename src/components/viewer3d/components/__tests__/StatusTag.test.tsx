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

describe('wake control in the robot viewport', () => {
  it('offers a button beside the standby status', () => {
    const html = renderToStaticMarkup(<StatusTag {...standby} onWakeUp={() => {}} />);
    expect(html).toContain('Standby');
    expect(html).toMatch(/<button\b[^>]*>.*?Wake up.*?<\/button>/s);
  });

  it('keeps showing the wake in progress when the motors first turn on', () => {
    const html = renderToStaticMarkup(<StatusTag {...standby} isOn isWakingUp />);
    expect(html).toContain('Waking up');
    expect(html).not.toContain('>Ready<');
    expect(html).not.toMatch(/<button\b/);
  });

  it('shows the recovery action after a failed wake with the motors already enabled', () => {
    const html = renderToStaticMarkup(
      <StatusTag {...standby} isOn onWakeUp={() => {}} wakeError="Connection lost" />
    );
    expect(html).toContain('Wake failed');
    expect(html).toMatch(/<button\b[^>]*>.*?Retry wake up.*?<\/button>/s);
  });
});
