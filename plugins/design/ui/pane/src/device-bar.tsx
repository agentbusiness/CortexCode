/**
 * The device bar: Phone, Tablet and Desktop as three drawn marks, More sizes (every device the
 * browser knows, by group), Rotate, Fit (the frame follows the view; its edge is dragged to any
 * width) and, on Live, All sizes (the three side by side). No number anywhere.
 */

import { Menu, type BrowserDevice, type MenuItem } from '@cortex/sdk';
import { BAR, GROUP_LABEL, barDevice, classOf, type BarClass } from './devices';

/** A device drawn in rules, as the design's other marks are (no icon set). */
function DeviceMark({ cls }: { cls: BarClass }) {
  if (cls === 'phone') {
    return (
      <svg viewBox="0 0 12 16" width="10" height="14" aria-hidden>
        <rect x="2.5" y="0.5" width="7" height="15" fill="none" stroke="currentColor" strokeWidth="1.1" />
        <path d="M5 13.5h2" stroke="currentColor" strokeWidth="1.1" />
      </svg>
    );
  }
  if (cls === 'tablet') {
    return (
      <svg viewBox="0 0 14 16" width="12" height="14" aria-hidden>
        <rect x="0.5" y="0.5" width="13" height="15" fill="none" stroke="currentColor" strokeWidth="1.1" />
        <path d="M6 13.5h2" stroke="currentColor" strokeWidth="1.1" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 18 16" width="16" height="14" aria-hidden>
      <rect x="0.5" y="0.5" width="17" height="11" fill="none" stroke="currentColor" strokeWidth="1.1" />
      <path d="M6 15.5h6M9 11.5v4" stroke="currentColor" strokeWidth="1.1" />
    </svg>
  );
}

export function DeviceBar({ devices, device, landscape, allSizes, disabled, onDevice, onRotate, onAllSizes, onMenuOpen }: {
  devices: readonly BrowserDevice[];
  /** The device chosen (null: Fit). */
  device: string | null;
  landscape: boolean;
  /** All sizes is on (Live only; absent where it is not offered). */
  allSizes?: boolean;
  disabled?: boolean;
  onDevice: (key: string | null) => void;
  onRotate: () => void;
  onAllSizes?: () => void;
  onMenuOpen?: (open: boolean) => void;
}) {
  const chosen = devices.find((item) => item.key === device) ?? null;
  const chosenClass = chosen ? classOf(chosen) : null;
  const groups = ['phone', 'tablet', 'laptop', 'desktop'].filter((group) => devices.some((item) => item.group === group));
  const items: MenuItem[] = groups.flatMap((group) => [
    { key: `--${group}`, label: GROUP_LABEL[group] ?? group, onSelect: () => undefined },
    ...devices.filter((item) => item.group === group).map((item) => ({
      key: item.key,
      label: item.label,
      selected: item.key === device && !allSizes,
      onSelect: () => onDevice(item.key),
    })),
  ]);
  items.push({ key: 'fit', label: 'Fit to the view', note: 'drag the frame’s edge to any width', selected: device === null && !allSizes, onSelect: () => onDevice(null) });
  return (
    <div className="cx-design-devices" role="group" aria-label="Device size">
      {BAR.map((item) => {
        const stands = barDevice(devices, item.cls);
        const on = !allSizes && chosenClass === item.cls;
        return (
          <button key={item.cls} type="button" className="cx-design-device" data-device={item.cls} aria-pressed={on} disabled={disabled || !stands}
            title={stands ? `${item.title}: ${stands.label}${on && chosen && chosen.key !== stands.key ? ` (now ${chosen.label})` : ''}` : item.title}
            aria-label={item.label}
            onClick={() => stands && onDevice(on ? null : stands.key)}>
            <DeviceMark cls={item.cls} />
          </button>
        );
      })}
      <Menu label="More sizes" items={items} variant="detent" disabled={disabled || devices.length === 0} title="Every device size, by kind" className="cx-design-more" onOpenChange={onMenuOpen} />
      <button type="button" className="detent" data-action="rotate" aria-pressed={landscape} disabled={disabled || !chosen || allSizes}
        title={landscape ? 'Turn the device upright' : 'Turn the device on its side'} onClick={onRotate}>Rotate</button>
      <button type="button" className="detent" data-action="fit" aria-pressed={device === null && !allSizes} disabled={disabled}
        title="Fill the view; drag the frame’s edge to try any width" onClick={() => onDevice(null)}>Fit</button>
      {onAllSizes && (
        <button type="button" className="detent" data-action="all-sizes" aria-pressed={Boolean(allSizes)} disabled={disabled}
          title="Phone, tablet and desktop side by side, kept on the same page" onClick={onAllSizes}>All sizes</button>
      )}
    </div>
  );
}
